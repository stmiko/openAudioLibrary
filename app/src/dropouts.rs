//! Look for abrupt silence in the music in a finished recording.
//!
//! Process capture detects gaps in packet timestamps. Inspecting the samples also reveals
//! dropouts present in the incoming packets.
//!
//! Measured on 11-12-2026 on 100 recordings with a total of 7.37 hours: The rule below meets
//! exactly the three known gaps (1440, 960 and 960 frames) and nothing else. A track can
//! still contain such silence intentionally; it is then in the same place in each recording
//! (see [`same_place`]).

#![forbid(unsafe_code)]

use std::io;
use std::path::Path;

use crate::pcm_file::{self, Frame};
use crate::process_capture::levels::{LevelFeed, Meter, BLOCK_FRAMES};
use crate::process_capture::{Gap, Level};

/// So many silent frames are at the earliest considered dropouts.
const MIN_FRAMES: u64 = 24;
/// Silence here is a value up to ±1: The format conversion of Windows rushes even without
/// sound by one level.
const QUIET: u16 = 1;
/// So close to the silence must be loud music. As a result, sounds and pauses fall out,
/// which begin and end quietly.
const NEAR: u64 = 48;
/// From this peak value, the music next to it is considered loud.
const LOUD: u16 = 300;

/// Largest difference in the location of the same spot in two recordings and the length of
/// their silence, in frames.
const SAME_PLACE: u64 = crate::gap_repair::MAX_SHIFT;
const SAME_LENGTH: u64 = crate::gap_repair::LEFTOVER;

/// Records the frames of a recording in turn.
#[derive(Default)]
struct Detector {
    index: u64,
    /// First frame with signal; in front of it lies the silent lead.
    first_signal: Option<u64>,
    /// The beginning of the ongoing silence.
    quiet_since: Option<u64>,
    last_loud: Option<u64>,
    /// Silence, which can be followed by loud music.
    open: Vec<Gap>,
    found: Vec<Gap>,
}

impl Detector {
    fn add(&mut self, frame: Frame) {
        let peak = frame[0].unsigned_abs().max(frame[1].unsigned_abs());
        let index = self.index;
        self.index += 1;
        if peak <= QUIET {
            self.quiet_since.get_or_insert(index);
            return;
        }
        let first = *self.first_signal.get_or_insert(index);
        if let Some(start) = self.quiet_since.take() {
            let gap = Gap {
                start,
                frames: index - start,
            };
            if gap.frames >= MIN_FRAMES && start > first + NEAR {
                let loud_before = self.last_loud.is_some_and(|loud| loud + NEAR >= start);
                if loud_before {
                    self.found.push(gap);
                } else {
                    self.open.push(gap);
                }
            }
        }
        if peak > LOUD {
            self.last_loud = Some(index);
            let near = self
                .open
                .drain(..)
                .filter(|gap| index < gap.start + gap.frames + NEAR);
            self.found.extend(near);
        }
    }

    /// Silence immediately before the end of the file is part of the ending.
    fn finish(mut self) -> Vec<Gap> {
        let total = self.index;
        self.found
            .retain(|gap| gap.start + gap.frames + NEAR < total);
        self.found.sort_unstable_by_key(|gap| gap.start);
        self.found
    }
}

/// Positions with abrupt silence in a FLAC or WAV of the app, ascending.
///
/// # Errors
///
/// Reading errors and files in another format.
pub fn find(path: &Path) -> io::Result<Vec<Gap>> {
    let mut detector = Detector::default();
    pcm_file::visit(path, |frame| {
        detector.add(frame);
        true
    })?;
    Ok(detector.finish())
}

/// True if both passages show the same silence in two recordings of the same track. It's
/// part of the track.
pub fn same_place(a: &Gap, b: &Gap) -> bool {
    a.start.abs_diff(b.start) <= SAME_PLACE && a.frames.abs_diff(b.frames) <= SAME_LENGTH
}

/// What the signal level indicator needs for a stored recording.
#[derive(Debug)]
pub struct Overview {
    /// signal level per 50 ms.
    pub levels: Vec<Level>,
    /// See [`find`].
    pub silences: Vec<Gap>,
    /// Length of file.
    pub frames: u64,
}

/// Read a stored recording for the display.
///
/// # Errors
///
/// Like [`find`].
pub fn overview(path: &Path) -> io::Result<Overview> {
    let feed = LevelFeed::default();
    let mut meter = Meter::new(feed.clone());
    let mut detector = Detector::default();
    let mut levels = Vec::new();
    let mut frames = 0_u64;
    pcm_file::visit(path, |frame| {
        detector.add(frame);
        meter.add(&frame);
        frames += 1;
        if frames.is_multiple_of(u64::from(BLOCK_FRAMES)) {
            levels.append(
                &mut feed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
        true
    })?;
    Ok(Overview {
        levels,
        silences: detector.finish(),
        frames,
    })
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Testsignale und Messwerte mit im Test festgelegten Wertebereichen; Hilfsfunktionen stehen bei ihrer Verwendung"
)]
mod tests {
    use super::*;

    fn gap(start: u64, frames: u64) -> Gap {
        Gap { start, frames }
    }

    /// Loud tone with silence (values ±1) in the mentioned places.
    fn tone(frames: u64, holes: &[Gap]) -> Vec<Frame> {
        (0..frames)
            .map(|index| {
                let quiet = holes
                    .iter()
                    .any(|hole| (hole.start..hole.start + hole.frames).contains(&index));
                if quiet {
                    [(index % 3) as i16 - 1, 0]
                } else {
                    [1000, -1000]
                }
            })
            .collect()
    }

    fn scan(frames: impl IntoIterator<Item = Frame>) -> Vec<Gap> {
        let mut detector = Detector::default();
        frames.into_iter().for_each(|frame| detector.add(frame));
        detector.finish()
    }

    #[test]
    fn abrupt_silence_in_loud_music_is_found() {
        let holes = [gap(1_000, 480), gap(3_000, MIN_FRAMES)];
        assert_eq!(scan(tone(5_000, &holes)), holes);
        // Shorter silence also occurs in normal music.
        assert_eq!(
            scan(tone(5_000, &[gap(1_000, MIN_FRAMES - 1)])),
            Vec::<Gap>::new()
        );
    }

    #[test]
    fn one_loud_side_is_enough_but_fades_are_not_reported() {
        let quiet_music = |from: u64, to: u64| {
            move |(index, frame): (usize, Frame)| {
                if (from..to).contains(&(index as u64)) && frame[0] == 1000 {
                    [100, -100]
                } else {
                    frame
                }
            }
        };
        let hole = [gap(1_000, 480)];
        let music = || tone(5_000, &hole).into_iter().enumerate();
        // Only after or only before loud.
        assert_eq!(scan(music().map(quiet_music(0, 1_000))), hole);
        assert_eq!(scan(music().map(quiet_music(1_480, 5_000))), hole);
        // On both sides quietly: pause in the track.
        assert_eq!(
            scan(music().map(quiet_music(1_000 - NEAR, 1_480 + NEAR))),
            Vec::<Gap>::new()
        );
    }

    #[test]
    fn silence_before_and_after_the_title_is_no_dropout() {
        let edges = [gap(0, 2_000), gap(4_000, 1_000)];
        assert_eq!(scan(tone(5_000, &edges)), Vec::<Gap>::new());
        // The first frames after the lead are still track start.
        assert_eq!(
            scan(tone(5_000, &[gap(0, 2_000), gap(2_040, 100)])),
            Vec::<Gap>::new()
        );
        assert_eq!(scan(Vec::new()), Vec::<Gap>::new());
        assert_eq!(scan(vec![[0, 0]; 500]), Vec::<Gap>::new());
    }

    #[test]
    fn same_place_tolerates_the_offset_between_two_takes() {
        assert!(same_place(&gap(100_000, 480), &gap(100_942, 481)));
        assert!(!same_place(&gap(100_000, 480), &gap(100_000, 960)));
        assert!(!same_place(&gap(100_000, 480), &gap(120_000, 480)));
    }

    #[test]
    fn overview_reads_levels_silence_and_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let data: Vec<u8> = tone(12_000, &[gap(6_000, 480)])
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let mut bytes =
            crate::process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
        bytes.extend(data);
        std::fs::write(&path, &bytes).unwrap();
        let overview = overview(&path).unwrap();
        assert_eq!(overview.frames, 12_000);
        assert_eq!(overview.silences, [gap(6_000, 480)]);
        assert_eq!(overview.levels.len(), 5);
        assert_eq!(overview.levels[1].start, 2_400);
        assert!((overview.levels[1].peak[0] - 1000.0 / 32_768.0).abs() < 1e-6);
        assert_eq!(find(&path).unwrap(), overview.silences);

        std::fs::write(&path, b"keine WAV").unwrap();
        assert!(find(&path).is_err());
        assert!(super::overview(&dir.path().join("fehlt.flac")).is_err());
    }

    /// Real recording under `DROPOUTS_DIR`; the files are only read.
    #[test]
    #[ignore = "braucht echte Aufnahmen in DROPOUTS_DIR"]
    fn real_recordings_are_scanned() {
        let mut folders = vec![std::path::PathBuf::from(
            std::env::var_os("DROPOUTS_DIR").unwrap(),
        )];
        let (mut files, mut frames) = (0, 0);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "flac") {
                    let started = std::time::Instant::now();
                    let overview = overview(&path).unwrap();
                    files += 1;
                    frames += overview.frames;
                    for silence in overview.silences {
                        println!(
                            "{}: Frame {}, {} Frames (gelesen in {} ms)",
                            path.file_name().unwrap().to_string_lossy(),
                            silence.start,
                            silence.frames,
                            started.elapsed().as_millis()
                        );
                    }
                }
            }
        }
        println!(
            "{files} Dateien, {:.2} h",
            frames as f64 / 48_000.0 / 3600.0
        );
    }
}
