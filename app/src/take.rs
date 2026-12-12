//! The track shown by the signal level indicator: the current recording or the last one
//! finished. After launching the app, it will be read from the most recent saved file.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::{Instant, UNIX_EPOCH};

use crate::audio_tags;
use crate::dropouts;
use crate::level_view::{Levels, Timebase};
use crate::process_capture::SAMPLE_RATE;

/// How far the recording is or how it ended.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum End {
    /// The recording is ongoing.
    #[default]
    Recording,
    /// The recording is finished and is output.
    Saving,
    /// The file is published.
    Saved,
    /// Canceled by the user.
    Cancelled,
    /// Ended with this mistake.
    Failed(String),
}

/// Information, signal level and fault points of a recorded track.
#[derive(Debug, Default)]
pub struct Take {
    /// Track ID of the automatic run; missing in diagnostic images.
    pub track_id: Option<String>,
    pub title: String,
    /// Artist, album and year.
    pub about: Option<String>,
    /// Cover image (JPEG) from the file if the recording is from there.
    pub cover: Option<Vec<u8>>,
    pub base: Option<Timebase>,
    /// Last position and length of the track in seconds.
    pub position: f64,
    pub duration: f64,
    pub levels: Levels,
    /// Place in the track where the audio stopped.
    pub broken_at: Option<f64>,
    pub end: End,
}

impl Take {
    /// The recording fails while it is running. The position is the last position in the
    /// track; an already reported reason remains.
    pub fn break_off(&mut self, reason: &str) {
        if self.end != End::Recording {
            return;
        }
        self.end = End::Failed(reason.to_owned());
        // After the reported end of the track, the error is not in the track.
        self.broken_at = self
            .base
            .filter(|base| base.end_frame.is_none())
            .map(|_| self.position);
    }

    /// Number of gaps in the track.
    pub fn gaps(&self) -> usize {
        self.base
            .as_ref()
            .map_or(0, |base| self.levels.gap_marks(base).len())
    }
}

/// Saved file that comes into question as the last recording.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub path: PathBuf,
    pub track_id: Option<String>,
    pub title: Option<String>,
    pub about: Option<String>,
    /// Completion of recording in seconds since 1970; without specifying, the change time of
    /// the file counts.
    pub completed: Option<u64>,
}

/// Read the most recent file that still exists. `None`, if there is none.
///
/// # Errors
///
/// The most recent file is not readable; an older one is then not returned as last recorded.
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
    let duration = crate::numeric::f64_from_u64(overview.frames) / f64::from(SAMPLE_RATE);
    let title = candidate.title.unwrap_or_else(|| {
        candidate
            .path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    // Without readable tags, only the picture is missing.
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

        // Before the start of the track and after the end of the track, there is no
        // position.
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

        // Without a closing time, the change time counts, i.e. from even here.
        let broken = dir.path().join("defekt.wav");
        std::fs::write(&broken, b"keine WAV").unwrap();
        let error = load_newest(vec![old, candidate(broken, None)]).unwrap_err();
        assert!(error.contains("defekt.wav"), "{error}");
    }
}
