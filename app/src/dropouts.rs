//! Sucht in einer fertigen Aufnahme nach abrupter Stille in der Musik.
//!
//! Die Prozessaufnahme meldet nur Lücken, die an den Zeitstempeln der Pakete
//! erkennbar sind. Dieser Blick auf den Inhalt findet auch Aussetzer, die
//! schon in den gelieferten Paketen stecken.
//!
//! Gemessen am 11-12-2026 an 100 Aufnahmen mit zusammen 7,37 Stunden: Die
//! Regel unten trifft genau die drei bekannten Lücken (1440, 960 und 960
//! Frames) und sonst nichts. Ein Titel kann solche Stille trotzdem absichtlich
//! enthalten; sie liegt dann in jeder Aufnahme an derselben Stelle (siehe
//! [`same_place`]).

#![forbid(unsafe_code)]

use std::io;
use std::path::Path;

use crate::pcm_file::{self, Frame};
use crate::process_capture::levels::{LevelFeed, Meter, BLOCK_FRAMES};
use crate::process_capture::{Gap, Level};

/// So viele stille Frames gelten frühestens als Aussetzer.
const MIN_FRAMES: u64 = 24;
/// Stille ist hier ein Wert bis ±1: Die Formatumwandlung von Windows rauscht
/// auch ohne Ton um eine Stufe.
const QUIET: u16 = 1;
/// So nah an der Stille muss laute Musik liegen. Dadurch fallen Ausklänge und
/// Pausen heraus, die leise beginnen und enden.
const NEAR: u64 = 48;
/// Ab diesem Spitzenwert gilt die Musik daneben als laut.
const LOUD: u16 = 300;

/// Größter Unterschied der Lage derselben Stelle in zwei Aufnahmen und der
/// Länge ihrer Stille, in Frames.
const SAME_PLACE: u64 = crate::gap_repair::MAX_SHIFT;
const SAME_LENGTH: u64 = crate::gap_repair::LEFTOVER;

/// Nimmt die Frames einer Aufnahme der Reihe nach auf.
#[derive(Default)]
struct Detector {
    index: u64,
    /// Erster Frame mit Signal; davor liegt der stille Vorlauf.
    first_signal: Option<u64>,
    /// Beginn der laufenden Stille.
    quiet_since: Option<u64>,
    last_loud: Option<u64>,
    /// Stille, auf die noch laute Musik folgen kann.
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

    /// Stille unmittelbar vor dem Dateiende gehört zum Ausklang.
    fn finish(mut self) -> Vec<Gap> {
        let total = self.index;
        self.found
            .retain(|gap| gap.start + gap.frames + NEAR < total);
        self.found.sort_unstable_by_key(|gap| gap.start);
        self.found
    }
}

/// Stellen mit abrupter Stille in einer FLAC oder WAV der App, aufsteigend.
///
/// # Errors
///
/// Lesefehler und Dateien in einem anderen Format.
pub fn find(path: &Path) -> io::Result<Vec<Gap>> {
    let mut detector = Detector::default();
    pcm_file::visit(path, |frame| {
        detector.add(frame);
        true
    })?;
    Ok(detector.finish())
}

/// Wahr, wenn beide Stellen in zwei Aufnahmen desselben Titels dieselbe
/// Stille zeigen. Sie gehört dann zum Titel.
pub fn same_place(a: &Gap, b: &Gap) -> bool {
    a.start.abs_diff(b.start) <= SAME_PLACE && a.frames.abs_diff(b.frames) <= SAME_LENGTH
}

/// Was die Pegelanzeige für eine gespeicherte Aufnahme braucht.
#[derive(Debug)]
pub struct Overview {
    /// Pegel je 50 ms.
    pub levels: Vec<Level>,
    /// Siehe [`find`].
    pub silences: Vec<Gap>,
    /// Länge der Datei.
    pub frames: u64,
}

/// Liest eine gespeicherte Aufnahme für die Anzeige.
///
/// # Errors
///
/// Wie [`find`].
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
            levels.append(&mut feed.lock().unwrap_or_else(|e| e.into_inner()));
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
mod tests {
    use super::*;

    fn gap(start: u64, frames: u64) -> Gap {
        Gap { start, frames }
    }

    /// Lauter Ton mit Stille (Werte ±1) an den genannten Stellen.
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
        // Kürzere Stille kommt auch in normaler Musik vor.
        assert!(scan(tone(5_000, &[gap(1_000, MIN_FRAMES - 1)])).is_empty());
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
        // Nur danach oder nur davor laut.
        assert_eq!(scan(music().map(quiet_music(0, 1_000))), hole);
        assert_eq!(scan(music().map(quiet_music(1_480, 5_000))), hole);
        // Auf beiden Seiten leise: Pause im Titel.
        assert!(scan(music().map(quiet_music(1_000 - NEAR, 1_480 + NEAR))).is_empty());
    }

    #[test]
    fn silence_before_and_after_the_title_is_no_dropout() {
        let edges = [gap(0, 2_000), gap(4_000, 1_000)];
        assert!(scan(tone(5_000, &edges)).is_empty());
        // Die ersten Frames nach dem Vorlauf sind noch Titelanfang.
        assert!(scan(tone(5_000, &[gap(0, 2_000), gap(2_040, 100)])).is_empty());
        assert!(scan(Vec::new()).is_empty());
        assert!(scan(vec![[0, 0]; 500]).is_empty());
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

    /// Echte Aufnahmen unter `DROPOUTS_DIR`; die Dateien werden nur gelesen.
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
