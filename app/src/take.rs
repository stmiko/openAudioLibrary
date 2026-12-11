//! Der Titel, den die Pegelanzeige zeigt: die laufende Aufnahme oder die
//! zuletzt beendete. Nach dem Start der App wird er aus der jüngsten
//! gespeicherten Datei gelesen.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::{Instant, UNIX_EPOCH};

use crate::audio_tags;
use crate::dropouts;
use crate::level_view::{Levels, Timebase};
use crate::process_capture::SAMPLE_RATE;

/// Wie weit die Aufnahme ist oder wie sie endete.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum End {
    /// Die Aufnahme läuft.
    #[default]
    Recording,
    /// Die Aufnahme ist beendet und wird ausgegeben.
    Saving,
    /// Die Datei ist veröffentlicht.
    Saved,
    /// Vom Benutzer abgebrochen.
    Cancelled,
    /// Mit diesem Fehler geendet.
    Failed(String),
}

/// Angaben, Pegel und Fehlerstellen eines aufgenommenen Titels.
#[derive(Debug, Default)]
pub struct Take {
    /// Titel-ID des automatischen Laufs; fehlt bei Diagnoseaufnahmen.
    pub track_id: Option<String>,
    pub title: String,
    /// Künstler, Album und Jahr.
    pub about: Option<String>,
    /// Coverbild (JPEG) aus der Datei, wenn die Aufnahme von dort stammt.
    pub cover: Option<Vec<u8>>,
    pub base: Option<Timebase>,
    /// Letzte Position und Länge des Titels in Sekunden.
    pub position: f64,
    pub duration: f64,
    pub levels: Levels,
    /// Stelle im Titel, an der die Aufnahme abbrach.
    pub broken_at: Option<f64>,
    pub end: End,
}

impl Take {
    /// Die Aufnahme scheitert, während sie läuft. Die Stelle ist die letzte
    /// Position im Titel; ein schon gemeldeter Grund bleibt stehen.
    pub fn break_off(&mut self, reason: &str) {
        if self.end != End::Recording {
            return;
        }
        self.end = End::Failed(reason.to_owned());
        // Nach dem gemeldeten Titelende liegt der Fehler nicht im Titel.
        self.broken_at = self
            .base
            .filter(|base| base.end_frame.is_none())
            .map(|_| self.position);
    }

    /// Zahl der Lücken, die im Titel liegen.
    pub fn gaps(&self) -> usize {
        self.base
            .as_ref()
            .map_or(0, |base| self.levels.gap_marks(base).len())
    }
}

/// Gespeicherte Datei, die als letzte Aufnahme infrage kommt.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub path: PathBuf,
    pub track_id: Option<String>,
    pub title: Option<String>,
    pub about: Option<String>,
    /// Abschluss der Aufnahme in Sekunden seit 1970; ohne Angabe zählt die
    /// Änderungszeit der Datei.
    pub completed: Option<u64>,
}

/// Liest die jüngste noch vorhandene Datei. `None`, wenn es keine gibt.
///
/// # Errors
///
/// Die jüngste Datei ist nicht lesbar; eine ältere wird dann nicht als
/// zuletzt aufgenommen ausgegeben.
pub fn load_newest(candidates: Vec<Candidate>) -> Result<Option<Take>, String> {
    let newest = candidates
        .into_iter()
        .filter_map(|candidate| {
            let file = std::fs::metadata(&candidate.path)
                .ok()
                .filter(std::fs::Metadata::is_file)?;
            let modified = || {
                let time = file.modified().ok()?;
                Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs())
            };
            Some((candidate.completed.or_else(modified)?, candidate))
        })
        .max_by_key(|(completed, _)| *completed);
    let Some((_, candidate)) = newest else {
        return Ok(None);
    };
    let overview = dropouts::overview(&candidate.path)
        .map_err(|error| format!("{}: {error}", candidate.path.display()))?;
    let mut levels = Levels::default();
    levels.add(overview.levels, Instant::now());
    for silence in overview.silences {
        levels.add_gap(silence);
    }
    let duration = overview.frames as f64 / f64::from(SAMPLE_RATE);
    let title = candidate.title.unwrap_or_else(|| {
        candidate
            .path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    // Ohne lesbare Tags fehlt nur das Bild.
    let cover = audio_tags::read(&candidate.path)
        .ok()
        .and_then(|tags| tags.cover);
    Ok(Some(Take {
        track_id: candidate.track_id,
        cover,
        title,
        about: candidate.about,
        base: Some(Timebase {
            start_frame: 0,
            start_seconds: 0.0,
            end_frame: None,
        }),
        position: duration,
        duration,
        levels,
        broken_at: None,
        end: End::Saved,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(end_frame: Option<u64>) -> Take {
        Take {
            base: Some(Timebase {
                start_frame: 10,
                start_seconds: 0.0,
                end_frame,
            }),
            position: 65.0,
            duration: 200.0,
            ..Take::default()
        }
    }

    #[test]
    fn breaking_off_marks_the_last_position_once() {
        let mut take = started(None);
        take.break_off("Wiedergabe unterbrochen");
        assert_eq!(take.broken_at, Some(65.0));
        take.position = 70.0;
        take.break_off("späterer Grund");
        assert_eq!(take.broken_at, Some(65.0));
        assert_eq!(take.end, End::Failed("Wiedergabe unterbrochen".into()));

        // Vor dem Titelstart und nach dem Titelende gibt es keine Stelle.
        let mut take = Take::default();
        take.break_off("kein Titelstart");
        assert_eq!(take.broken_at, None);
        let mut take = started(Some(500));
        take.break_off("nach dem Ende");
        assert_eq!(take.broken_at, None);
        assert!(matches!(take.end, End::Failed(_)));
    }

    #[test]
    fn newest_existing_file_is_shown_with_its_faults() {
        let dir = tempfile::tempdir().unwrap();
        let save = |name: &str, hole: bool| {
            let mut samples = vec![1000_i16; 96_000 * 2];
            if hole {
                samples[96_000..96_960].fill(0);
            }
            let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            let mut bytes =
                crate::process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
            bytes.extend(data);
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let candidate = |path: PathBuf, completed| Candidate {
            path,
            track_id: None,
            title: None,
            about: None,
            completed,
        };
        let old = candidate(save("alt.wav", false), Some(100));
        let new = candidate(save("neu.wav", true), Some(200));
        let gone = candidate(dir.path().join("fehlt.wav"), Some(300));
        let take = load_newest(vec![old.clone(), new, gone.clone()])
            .unwrap()
            .unwrap();
        assert_eq!(take.title, "neu");
        assert_eq!(take.duration, 2.0);
        assert_eq!(take.gaps(), 1);
        assert_eq!(take.end, End::Saved);
        assert!(load_newest(vec![gone]).unwrap().is_none());

        // Ohne Abschlusszeit zählt die Änderungszeit, hier also von eben.
        let broken = dir.path().join("defekt.wav");
        std::fs::write(&broken, b"keine WAV").unwrap();
        let error = load_newest(vec![old, candidate(broken, None)]).unwrap_err();
        assert!(error.contains("defekt.wav"), "{error}");
    }
}
