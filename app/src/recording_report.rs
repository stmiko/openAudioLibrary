//! Text log per web player recording.
//!
//! Holds what the web player has reported at the start and end of the track and where these
//! messages are in the recording (frames from the start of the recording, i.e. before a
//! cut). This allows a recording to be checked afterwards, such as how much silence was in
//! front of the track or whether a supplemented gap falls in the track beginning.
//!
//! New reports are written in English. Reports from earlier versions use German labels;
//! [`track_for_output`] reads both.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// sampling rate of the process input in Hz.
pub const SAMPLE_RATE: u32 = 48_000;

/// Value of a line whose content the web player did not report.
const NOT_REPORTED: &str = "not reported";

/// Folder of the reports in the app data folder.
pub const FOLDER: &str = "Recording reports";

/// Folder of the reports of earlier versions; only read.
pub const LEGACY_FOLDER: &str = "Aufnahmeprotokolle";

/// The value “not reported” in reports of earlier versions; only read.
const LEGACY_NOT_REPORTED: &str = "nicht gemeldet";

/// Labels of reports of earlier versions; only read.
const LEGACY_FILE: &str = "Datei: ";
const LEGACY_TRACK_ID: &str = "Titel-ID: ";
const LEGACY_TITLE: &str = "Titel: ";

/// Reported track limit: Media position in seconds and WAV frame at which the message
/// arrived in the app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub position: f64,
    pub received_frame: Option<u64>,
}

/// Back calculation “reception time minus media position” over all position messages of a
/// track, in WAV frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaOriginFrames {
    pub earliest: u64,
    pub latest: u64,
    pub samples: u64,
}

/// Content of a report. Missing values appear as “not reported”.
#[derive(Debug, Default)]
pub struct Report {
    /// Time of writing, already formatted (UTC).
    pub written_utc: String,
    pub track_id: Option<String>,
    pub title: Option<String>,
    pub output: Option<PathBuf>,
    /// Result in one sentence, e.g. “Stored” or the error.
    pub outcome: String,
    /// Recording warnings, including gaps with their location.
    pub warning: Option<String>,
    pub frames: Option<u64>,
    /// Track length according to web player in seconds.
    pub duration: Option<f64>,
    pub start: Option<Mark>,
    pub end: Option<Mark>,
    pub media_origin: Option<MediaOriginFrames>,
    pub interruption: Option<String>,
    /// First frame with a sample value outside ±1 (`wav_trim::first_signal_frame`).
    pub first_signal_frame: Option<u64>,
    /// Initially removed frames; `None` if not cut.
    pub trimmed_frames: Option<u64>,
}

fn seconds(frames: u64) -> String {
    format!(
        "{:.3} s",
        crate::numeric::f64_from_u64(frames) / f64::from(SAMPLE_RATE)
    )
}

fn frame_text(frame: Option<u64>) -> String {
    frame.map_or_else(
        || "not known".to_owned(),
        |frame| format!("frame {frame} ({})", seconds(frame)),
    )
}

fn mark_text(mark: Option<Mark>) -> String {
    mark.map_or_else(
        || NOT_REPORTED.to_owned(),
        |mark| {
            format!(
                "position {:.3} s, received at {}",
                mark.position,
                frame_text(mark.received_frame)
            )
        },
    )
}

impl Report {
    /// Minutes as text, one indication per line.
    #[must_use]
    pub fn text(&self) -> String {
        let missing = NOT_REPORTED;
        let mut text = String::from("Recording report openAudioLibrary\n");
        let mut line = |label: &str, value: String| {
            // Writing in a string does not fail.
            let _ = writeln!(text, "{label}: {value}");
        };
        line("Written", self.written_utc.clone());
        line(
            "Track ID",
            self.track_id.clone().unwrap_or_else(|| missing.into()),
        );
        line(
            "Title",
            self.title.clone().unwrap_or_else(|| missing.into()),
        );
        line(
            "File",
            self.output
                .as_ref()
                .map_or_else(|| "none".to_owned(), |path| path.display().to_string()),
        );
        line("Outcome", self.outcome.clone());
        line(
            "Warning",
            self.warning.clone().unwrap_or_else(|| "none".into()),
        );
        line("Sample rate", format!("{SAMPLE_RATE} Hz"));
        line(
            "Length of the recording",
            self.frames.map_or_else(
                || "not known".to_owned(),
                |frames| format!("{frames} frames ({})", seconds(frames)),
            ),
        );
        line(
            "Track length according to the web player",
            self.duration
                .map_or_else(|| missing.to_owned(), |value| format!("{value:.3} s")),
        );
        line("Track start", mark_text(self.start));
        line(
            "Media time 0 by back-calculation",
            self.media_origin.map_or_else(
                || missing.to_owned(),
                |origin| {
                    format!(
                        "frame {} to {} ({} to {}, {} values)",
                        origin.earliest,
                        origin.latest,
                        seconds(origin.earliest),
                        seconds(origin.latest),
                        origin.samples
                    )
                },
            ),
        );
        line(
            "First signal in the recording",
            frame_text(self.first_signal_frame),
        );
        line(
            "Removed at the start",
            self.trimmed_frames.map_or_else(
                || "nothing".to_owned(),
                |frames| format!("{frames} frames ({})", seconds(frames)),
            ),
        );
        line("Track end", mark_text(self.end));
        line(
            "Interruption",
            self.interruption.clone().unwrap_or_else(|| "none".into()),
        );
        text
    }
}

/// Track ID and track from the logs in `folder`, whose line “file” exactly mentions
/// `output`. Older history entries do not have a track ID; they have the log of the same
/// recording. If several logs for this file name different IDs, the assignment is not unique
/// and there is no result.
#[must_use]
pub fn track_for_output(folder: &Path, output: &Path) -> Option<(String, Option<String>)> {
    let wanted = output.display().to_string();
    let mut found: Option<(String, Option<String>)> = None;
    for item in fs::read_dir(folder).ok()?.flatten() {
        let path = item.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("txt") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        // The English label of new reports or the German one of earlier versions.
        let value = |labels: [&str; 2]| {
            text.lines()
                .find_map(|line| labels.iter().find_map(|label| line.strip_prefix(label)))
                .filter(|value| *value != NOT_REPORTED && *value != LEGACY_NOT_REPORTED)
                .map(str::to_owned)
        };
        if value(["File: ", LEGACY_FILE]).as_deref() != Some(wanted.as_str()) {
            continue;
        }
        let Some(id) = value(["Track ID: ", LEGACY_TRACK_ID]) else {
            continue;
        };
        let title = value(["Title: ", LEGACY_TITLE]);
        match &found {
            Some((known, _)) if *known != id => return None,
            Some(_) => {}
            None => found = Some((id, title)),
        }
    }
    found
}

/// Writes the log as `<name>.txt` in `folder` without overwriting an existing file; if it
/// has the same name, “(2)”, “(3)” ... will be attached.
///
/// # Errors
///
/// The folder cannot be created or the file cannot be written.
pub fn save(folder: &Path, name: &str, report: &Report) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_end_matches('.');
    let base = if clean.is_empty() { "Recording" } else { clean };
    let text = report.text();
    for number in 1..=999_u32 {
        let file = if number == 1 {
            format!("{base}.txt")
        } else {
            format!("{base} ({number}).txt")
        };
        let path = folder.join(file);
        match File::options().write(true).create_new(true).open(&path) {
            Ok(mut handle) => {
                io::Write::write_all(&mut handle, text.as_bytes())?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free file name for the report",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_lists_marks_in_frames_and_seconds() {
        let report = Report {
            written_utc: "06-12-2026 18:30:00 UTC".into(),
            track_id: Some("B0TEST".into()),
            title: Some("Test track".into()),
            output: Some(PathBuf::from(r"C:\Music\Test track.wav")),
            outcome: "Saved".into(),
            frames: Some(480_000),
            duration: Some(262.1),
            start: Some(Mark {
                position: 0.012,
                received_frame: Some(240_000),
            }),
            media_origin: Some(MediaOriginFrames {
                earliest: 239_424,
                latest: 239_472,
                samples: 573,
            }),
            first_signal_frame: Some(239_500),
            trimmed_frames: Some(239_500),
            ..Report::default()
        };
        let text = report.text();
        for expected in [
            "Track ID: B0TEST",
            "Length of the recording: 480000 frames (10.000 s)",
            "Track start: position 0.012 s, received at frame 240000 (5.000 s)",
            "Media time 0 by back-calculation: frame 239424 to 239472 (4.988 s to 4.989 s, 573 values)",
            "First signal in the recording: frame 239500 (4.990 s)",
            "Removed at the start: 239500 frames (4.990 s)",
            "Track end: not reported",
            "Warning: none",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }
    }

    #[test]
    fn save_never_overwrites_and_cleans_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let report = Report::default();
        let first = save(dir, "AC/DC: Live?", &report).unwrap();
        let second = save(dir, "AC/DC: Live?", &report).unwrap();
        assert_eq!(first.file_name().unwrap(), "AC_DC_ Live_.txt");
        assert_eq!(second.file_name().unwrap(), "AC_DC_ Live_ (2).txt");
        assert_eq!(
            save(dir, " .. ", &report).unwrap().file_name().unwrap(),
            "Recording.txt"
        );
    }

    #[test]
    fn older_history_entries_find_their_track_id_in_the_report() {
        let folder = std::env::temp_dir().join(format!(
            "report-lookup-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&folder);
        let output = PathBuf::from(r"C:\Music\Walking In The Air.wav");
        let report = Report {
            track_id: Some("B0TEST".into()),
            title: Some("Walking In The Air".into()),
            output: Some(output.clone()),
            ..Report::default()
        };
        save(&folder, "Walking In The Air", &report).unwrap();
        let without = Report {
            track_id: Some("B0OTHER".into()),
            ..Report::default()
        };
        save(&folder, "Without file", &without).unwrap();
        assert_eq!(
            track_for_output(&folder, &output),
            Some(("B0TEST".into(), Some("Walking In The Air".into())))
        );
        assert_eq!(
            track_for_output(&folder, Path::new(r"C:\Music\Other.wav")),
            None
        );
        let other = Report {
            track_id: Some("B0TWO".into()),
            output: Some(output.clone()),
            ..Report::default()
        };
        save(&folder, "Walking In The Air", &other).unwrap();
        assert_eq!(track_for_output(&folder, &output), None);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reports_of_earlier_versions_with_german_labels_are_still_found() {
        let folder = tempfile::tempdir().unwrap();
        let output = PathBuf::from(r"C:\Music\Old.wav");
        fs::write(
            folder.path().join("Old.txt"),
            format!(
                "Aufnahmeprotokoll openAudioLibrary\nTitel-ID: B0OLD\nTitel: nicht gemeldet\nDatei: {}\n",
                output.display()
            ),
        )
        .unwrap();
        assert_eq!(
            track_for_output(folder.path(), &output),
            Some(("B0OLD".into(), None))
        );
        fs::write(
            folder.path().join("Without ID.txt"),
            format!("Titel-ID: nicht gemeldet\nDatei: {}\n", output.display()),
        )
        .unwrap();
        assert_eq!(
            track_for_output(folder.path(), &output),
            Some(("B0OLD".into(), None))
        );
    }
}
