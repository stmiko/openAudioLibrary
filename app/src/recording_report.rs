//! Textprotokoll je Webplayer-Aufnahme.
//!
//! Hält fest, was der Webplayer zu Titelanfang und -ende gemeldet hat und wo
//! diese Meldungen in der Aufnahme liegen (Frames ab Aufnahmebeginn, also vor
//! einem Zuschnitt). Damit lässt sich eine Aufnahme nachträglich prüfen, etwa
//! wie viel Stille vor dem Titel lag oder ob eine ergänzte Lücke in den
//! Titelanfang fällt.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Abtastrate der Prozessaufnahme in Hz.
pub const SAMPLE_RATE: u32 = 48_000;

/// Gemeldete Titelgrenze: Medienposition in Sekunden und WAV-Frame, an dem
/// die Meldung in der App eintraf.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub position: f64,
    pub received_frame: Option<u64>,
}

/// Rückrechnung „Empfangszeit minus Medienposition“ über alle
/// Positionsmeldungen eines Titels, in WAV-Frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaOriginFrames {
    pub earliest: u64,
    pub latest: u64,
    pub samples: u64,
}

/// Inhalt eines Protokolls. Fehlende Werte erscheinen als „nicht gemeldet“.
#[derive(Debug, Default)]
pub struct Report {
    /// Zeitpunkt des Schreibens, bereits formatiert (UTC).
    pub written_utc: String,
    pub track_id: Option<String>,
    pub title: Option<String>,
    pub output: Option<PathBuf>,
    /// Ergebnis in einem Satz, z. B. „Gespeichert“ oder der Fehler.
    pub outcome: String,
    /// Warnungen der Aufnahme, darunter ergänzte Lücken mit ihrer Lage.
    pub warning: Option<String>,
    pub frames: Option<u64>,
    /// Titellänge laut Webplayer in Sekunden.
    pub duration: Option<f64>,
    pub start: Option<Mark>,
    pub end: Option<Mark>,
    pub media_origin: Option<MediaOriginFrames>,
    pub interruption: Option<String>,
    /// Erster Frame mit einem Abtastwert außerhalb von ±1
    /// (`wav_trim::first_signal_frame`).
    pub first_signal_frame: Option<u64>,
    /// Am Anfang entfernte Frames; `None`, wenn nicht zugeschnitten wurde.
    pub trimmed_frames: Option<u64>,
}

fn seconds(frames: u64) -> String {
    format!("{:.3} s", frames as f64 / f64::from(SAMPLE_RATE))
}

fn frame_text(frame: Option<u64>) -> String {
    frame.map_or_else(
        || "nicht bekannt".to_owned(),
        |frame| format!("Frame {frame} ({})", seconds(frame)),
    )
}

fn mark_text(mark: Option<Mark>) -> String {
    mark.map_or_else(
        || "nicht gemeldet".to_owned(),
        |mark| {
            format!(
                "Position {:.3} s, empfangen bei {}",
                mark.position,
                frame_text(mark.received_frame)
            )
        },
    )
}

impl Report {
    /// Protokoll als Text, eine Angabe je Zeile.
    #[must_use]
    pub fn text(&self) -> String {
        let missing = "nicht gemeldet";
        let mut text = String::from("Aufnahmeprotokoll openAudioLibrary\n");
        let mut line = |label: &str, value: String| {
            // In einen String zu schreiben, schlägt nicht fehl.
            let _ = writeln!(text, "{label}: {value}");
        };
        line("Geschrieben", self.written_utc.clone());
        line(
            "Titel-ID",
            self.track_id.clone().unwrap_or_else(|| missing.into()),
        );
        line(
            "Titel",
            self.title.clone().unwrap_or_else(|| missing.into()),
        );
        line(
            "Datei",
            self.output
                .as_ref()
                .map_or_else(|| "keine".to_owned(), |path| path.display().to_string()),
        );
        line("Ergebnis", self.outcome.clone());
        line(
            "Warnung",
            self.warning.clone().unwrap_or_else(|| "keine".into()),
        );
        line("Abtastrate", format!("{SAMPLE_RATE} Hz"));
        line(
            "Länge der Aufnahme",
            self.frames.map_or_else(
                || "nicht bekannt".to_owned(),
                |frames| format!("{frames} Frames ({})", seconds(frames)),
            ),
        );
        line(
            "Titellänge laut Webplayer",
            self.duration
                .map_or_else(|| missing.to_owned(), |value| format!("{value:.3} s")),
        );
        line("Titelstart", mark_text(self.start));
        line(
            "Medienzeit 0 laut Rückrechnung",
            self.media_origin.map_or_else(
                || missing.to_owned(),
                |origin| {
                    format!(
                        "Frame {} bis {} ({} bis {}, {} Werte)",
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
            "Erstes Signal in der Aufnahme",
            frame_text(self.first_signal_frame),
        );
        line(
            "Am Anfang entfernt",
            self.trimmed_frames.map_or_else(
                || "nichts".to_owned(),
                |frames| format!("{frames} Frames ({})", seconds(frames)),
            ),
        );
        line("Titelende", mark_text(self.end));
        line(
            "Unterbrechung",
            self.interruption.clone().unwrap_or_else(|| "keine".into()),
        );
        text
    }
}

/// Titel-ID und Titel aus den Protokollen in `folder`, deren Zeile „Datei“
/// genau `output` nennt. Ältere Verlaufseinträge haben keine Titel-ID; das
/// Protokoll derselben Aufnahme hat sie. Nennen mehrere Protokolle für diese
/// Datei verschiedene IDs, ist die Zuordnung nicht eindeutig und es gibt
/// kein Ergebnis.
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
        let value = |label: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(label))
                .map(str::to_owned)
        };
        if value("Datei: ").as_deref() != Some(wanted.as_str()) {
            continue;
        }
        let Some(id) = value("Titel-ID: ").filter(|id| id != "nicht gemeldet") else {
            continue;
        };
        let title = value("Titel: ").filter(|title| title != "nicht gemeldet");
        match &found {
            Some((known, _)) if *known != id => return None,
            Some(_) => {}
            None => found = Some((id, title)),
        }
    }
    found
}

/// Schreibt das Protokoll als `<name>.txt` in `folder`, ohne eine vorhandene
/// Datei zu überschreiben; bei Namensgleichheit wird „ (2)“, „ (3)“ …
/// angehängt.
///
/// # Errors
///
/// Der Ordner lässt sich nicht anlegen oder die Datei nicht schreiben.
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
    let base = if clean.is_empty() { "Aufnahme" } else { clean };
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
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "kein freier Dateiname für das Protokoll",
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
            title: Some("Testtitel".into()),
            output: Some(PathBuf::from(r"C:\Musik\Testtitel.wav")),
            outcome: "Gespeichert".into(),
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
            "Titel-ID: B0TEST",
            "Länge der Aufnahme: 480000 Frames (10.000 s)",
            "Titelstart: Position 0.012 s, empfangen bei Frame 240000 (5.000 s)",
            "Medienzeit 0 laut Rückrechnung: Frame 239424 bis 239472 (4.988 s bis 4.989 s, 573 Werte)",
            "Erstes Signal in der Aufnahme: Frame 239500 (4.990 s)",
            "Am Anfang entfernt: 239500 Frames (4.990 s)",
            "Titelende: nicht gemeldet",
            "Warnung: keine",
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
            "Aufnahme.txt"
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
        let output = PathBuf::from(r"C:\Musik\Walking In The Air.wav");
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
        save(&folder, "Ohne Datei", &without).unwrap();
        assert_eq!(
            track_for_output(&folder, &output),
            Some(("B0TEST".into(), Some("Walking In The Air".into())))
        );
        assert_eq!(
            track_for_output(&folder, Path::new(r"C:\Musik\Andere.wav")),
            None
        );
        let other = Report {
            track_id: Some("B0ZWEI".into()),
            output: Some(output.clone()),
            ..Report::default()
        };
        save(&folder, "Walking In The Air", &other).unwrap();
        assert_eq!(track_for_output(&folder, &output), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
