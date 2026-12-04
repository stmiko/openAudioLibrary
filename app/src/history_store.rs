use crate::{loopback::RecordingSummary, output_folder};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    core::PCWSTR,
    Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH},
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Entry {
    pub path: PathBuf,
    pub completed_unix_seconds: u64,
    pub frames: u64,
    pub sample_rate: u32,
    pub channels: u16,
}

impl Entry {
    fn validate(&self) -> io::Result<()> {
        if !self.path.is_absolute()
            || self.frames == 0
            || self.sample_rate == 0
            || !(1..=2).contains(&self.channels)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Ungültiger Verlaufseintrag",
            ));
        }
        Ok(())
    }

    pub fn from_summary(summary: &RecordingSummary) -> io::Result<Self> {
        let metadata = fs::metadata(&summary.info.path)?;
        let is_wav = summary
            .info
            .path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"));
        if !metadata.is_file() || metadata.len() == 0 || (is_wav && metadata.len() <= 44) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Die gespeicherte Audiodatei enthält keine Audiodaten",
            ));
        }
        let completed_unix_seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
            .as_secs();
        let entry = Self {
            path: summary.info.path.clone(),
            completed_unix_seconds,
            frames: summary.frames,
            sample_rate: summary.info.sample_rate,
            channels: summary.info.channels,
        };
        entry.validate()?;
        Ok(entry)
    }
}

pub fn load() -> io::Result<Vec<Entry>> {
    load_from(&output_folder::app_data_dir()?.join("history"))
}

fn load_from(dir: &Path) -> io::Result<Vec<Entry>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut history = Vec::new();
    for item in entries {
        let path = item?.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let entry: Entry = serde_json::from_slice(&fs::read(path)?)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        entry.validate()?;
        history.push(entry);
    }
    history.sort_by_key(|entry| std::cmp::Reverse(entry.completed_unix_seconds));
    Ok(history)
}

pub fn save(entry: &Entry) -> io::Result<()> {
    save_to(&output_folder::app_data_dir()?.join("history"), entry)
}

fn save_to(dir: &Path, entry: &Entry) -> io::Result<()> {
    entry.validate()?;
    let bytes = serde_json::to_vec(entry)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::create_dir_all(dir)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        .as_nanos();
    let name = format!(
        "{}-{}-{}",
        now,
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    );
    let temp = dir.join(format!("{name}.tmp"));
    let target = dir.join(format!("{name}.json"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        let from: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )
            .map_err(io::Error::other)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        if let Err(cleanup) = fs::remove_file(&temp) {
            return Err(io::Error::other(format!(
                "{error}; temporäre Datei konnte nicht entfernt werden: {cleanup}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loopback::RecordingInfo;

    #[test]
    fn persists_independent_entries_and_reports_corrupt_history() {
        let dir = std::env::temp_dir().join(format!(
            "audio-history-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let audio = dir.join("test.wav");
        fs::write(&audio, [0; 46]).unwrap();
        let summary = RecordingSummary {
            info: RecordingInfo {
                path: audio.clone(),
                sample_rate: 48_000,
                channels: 1,
            },
            frames: 1,
        };
        let entry = Entry::from_summary(&summary).unwrap();
        save_to(&dir, &entry).unwrap();
        save_to(&dir, &entry).unwrap();
        let loaded = load_from(&dir).unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded.iter().all(|saved| saved.path == audio));
        let invalid = dir.join("invalid.json");
        fs::write(&invalid, b"invalid").unwrap();
        assert_eq!(
            load_from(&dir).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_file(invalid).unwrap();
        for item in fs::read_dir(&dir).unwrap() {
            fs::remove_file(item.unwrap().path()).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn empty_recording_cannot_be_a_successful_history_entry() {
        let path = std::env::temp_dir().join(format!(
            "audio-history-empty-{}-{}.wav",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(&[0; 44]).unwrap();
        drop(file);
        let summary = RecordingSummary {
            info: RecordingInfo {
                path: path.clone(),
                sample_rate: 48_000,
                channels: 2,
            },
            frames: 0,
        };
        assert!(Entry::from_summary(&summary).is_err());
        fs::remove_file(path).unwrap();
    }
}
