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
    /// Titel der Aufgabe, aus der die Aufnahme stammt; ältere Einträge und
    /// manuelle Aufnahmen haben keinen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Beginn des Aufnahmeauftrags in Sekunden seit 1970 (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix_seconds: Option<u64>,
    /// Titel-ID der Aufgabe; damit lässt sich der Eintrag wieder vormerken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
    /// Künstler und Album aus der Seitenanalyse, sofern bekannt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// Erscheinungsjahr aus der Seitenanalyse, sofern bekannt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    /// Hinweis zur Aufnahme, etwa ungeprüfte Titelgrenzen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Datei des Eintrags im Verlaufsordner; wird beim Laden gesetzt.
    #[serde(skip)]
    pub file: PathBuf,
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
            title: None,
            started_unix_seconds: None,
            track_id: None,
            artist: None,
            album: None,
            year: None,
            note: None,
            file: PathBuf::new(),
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
        let mut entry: Entry = serde_json::from_slice(&fs::read(&path)?)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        entry.validate()?;
        entry.file = path;
        history.push(entry);
    }
    history.sort_by_key(|entry| std::cmp::Reverse(entry.completed_unix_seconds));
    Ok(history)
}

/// Entfernt einen Verlaufseintrag. Die Audiodatei bleibt erhalten.
pub fn remove(entry: &Entry) -> io::Result<()> {
    remove_from(&output_folder::app_data_dir()?.join("history"), entry)
}

fn remove_from(dir: &Path, entry: &Entry) -> io::Result<()> {
    let file = &entry.file;
    let in_history =
        file.parent() == Some(dir) && file.extension().and_then(|ext| ext.to_str()) == Some("json");
    if !in_history {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Verlaufseintrag gehört nicht zum Verlaufsordner",
        ));
    }
    fs::remove_file(file)
}

/// Löscht eine Aufnahme. Nur absolute Pfade auf WAV- oder FLAC-Dateien
/// werden angenommen. `Ok(false)` heißt, die Datei war schon nicht mehr da.
pub fn remove_audio_file(path: &Path) -> io::Result<bool> {
    let audio = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("flac"));
    if !path.is_absolute() || !audio {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Nur WAV- oder FLAC-Aufnahmen können gelöscht werden",
        ));
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            fs::remove_file(path)?;
            Ok(true)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Der Pfad der Aufnahme ist keine Datei",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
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
    fn removes_only_entries_inside_the_history_folder() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("Aufnahme.wav");
        fs::write(&audio, [0; 46]).unwrap();
        let summary = RecordingSummary {
            info: RecordingInfo {
                path: audio.clone(),
                sample_rate: 48_000,
                channels: 2,
            },
            frames: 1,
        };
        let history = dir.path().join("history");
        let entry = Entry::from_summary(&summary).unwrap();
        save_to(&history, &entry).unwrap();
        save_to(&history, &entry).unwrap();
        let loaded = load_from(&history).unwrap();
        assert_eq!(loaded.len(), 2);

        assert!(remove_from(&history, &entry).is_err());
        let mut foreign = loaded[0].clone();
        foreign.file = audio.clone();
        assert!(remove_from(&history, &foreign).is_err());

        remove_from(&history, &loaded[0]).unwrap();
        let rest = load_from(&history).unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].file, loaded[1].file);
        remove_from(&history, &rest[0]).unwrap();
        assert!(load_from(&history).unwrap().is_empty());
        assert!(audio.is_file());
    }

    #[test]
    fn removes_only_existing_wav_or_flac_files() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("Aufnahme.WAV");
        let flac = dir.path().join("Aufnahme.flac");
        let other = dir.path().join("Notiz.txt");
        for path in [&wav, &flac, &other] {
            fs::write(path, b"x").unwrap();
        }
        assert!(remove_audio_file(&wav).unwrap());
        assert!(remove_audio_file(&flac).unwrap());
        assert!(!remove_audio_file(&wav).unwrap());
        assert!(remove_audio_file(&other).is_err());
        assert!(other.is_file());
        assert!(remove_audio_file(Path::new("relativ.wav")).is_err());
        let folder = dir.path().join("Ordner.wav");
        fs::create_dir(&folder).unwrap();
        assert!(remove_audio_file(&folder).is_err());
        assert!(folder.is_dir());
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
