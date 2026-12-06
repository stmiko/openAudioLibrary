//! Pegelmessung in Fenstern und Suche nach Beginn und Ende des Signals.
//!
//! Die Messung liest die Datei einmal und speichert je Fenster Effektivwert
//! und Spitze. Sie haengt nicht von der Schwelle ab; eine neue Schwelle
//! braucht deshalb nur die Suche und das Nachlesen von zwei Fenstern.

use std::io::{self, Read, Seek, SeekFrom};

use crate::wav::{self, WavInfo};

/// Einstellungen der Suche.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Schwelle in dBFS; Fenster und Samples ab diesem Pegel gelten als hoerbar.
    pub threshold_db: f64,
    /// Fensterlaenge in Millisekunden.
    pub window_ms: u32,
    /// So lange muss das Signal ohne Unterbrechung ueber der Schwelle liegen.
    pub min_ms: u32,
    /// Vorlauf vor dem ersten hoerbaren Sample.
    pub pre_ms: u32,
    /// Nachlauf nach dem letzten hoerbaren Sample.
    pub post_ms: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            threshold_db: -50.0,
            window_ms: 10,
            min_ms: 50,
            pre_ms: 5,
            post_ms: 5,
        }
    }
}

/// Messwerte eines Fensters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// Effektivwert ueber alle Samples des Fensters.
    pub rms: f64,
    /// Groesster Betrag eines Samples im Fenster.
    pub peak: f64,
}

/// Ergebnis eines Durchlaufs ueber die ganze Datei.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    /// Messwerte aller Fenster in zeitlicher Reihenfolge.
    pub windows: Vec<Window>,
    /// Frames pro Fenster (das letzte Fenster kann kuerzer sein).
    pub window_frames: u64,
    /// Anzahl gelesener Frames.
    pub frames: u64,
    /// Hoechster Betrag eines Samples.
    pub peak: f64,
}

/// Beginn (einschliesslich) und Ende (ausschliesslich) als Frame-Index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// Erster Frame des Signals samt Vorlauf.
    pub start: u64,
    /// Frame direkt hinter dem Signal samt Nachlauf.
    pub end: u64,
}

/// Wandelt dBFS in einen Betrag zwischen 0 und 1.
#[must_use]
pub fn linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Wandelt einen Betrag in dBFS; 0 ergibt minus unendlich.
#[must_use]
pub fn decibel(value: f64) -> f64 {
    20.0 * value.log10()
}

/// Anzahl Frames fuer eine Dauer (abgerundet).
#[must_use]
pub fn frames_for(ms: u32, rate: u32) -> u64 {
    u64::from(ms) * u64::from(rate) / 1000
}

/// Fensterlaenge in Frames, mindestens 1.
#[must_use]
pub fn window_frames(window_ms: u32, rate: u32) -> u64 {
    frames_for(window_ms, rate).max(1)
}

fn io_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Liest bis zu `frames` Frames und ruft `each` fuer jeden Frame mit dessen
/// groesstem Kanalbetrag und der Quadratsumme seiner Samples auf.
fn for_each_frame<R: Read>(
    reader: &mut R,
    info: &WavInfo,
    frames: u64,
    mut each: impl FnMut(f64, f64) -> bool,
) -> io::Result<()> {
    let block = usize::from(info.block_align);
    let sample = wav::sample_bytes(info.format);
    let mut buffer = vec![0u8; 4096 * block];
    let mut left = frames;
    while left > 0 {
        let count = usize::try_from(left.min(4096)).unwrap_or(4096);
        let chunk = buffer
            .get_mut(..count * block)
            .ok_or_else(|| io_error("buffer too small"))?;
        reader.read_exact(chunk)?;
        for raw in chunk.chunks_exact(block) {
            let mut loudest = 0.0f64;
            let mut squares = 0.0f64;
            for bytes in raw.chunks_exact(sample) {
                let value = wav::decode(info.format, bytes)
                    .ok_or_else(|| io_error("sample cannot be decoded"))?;
                squares += value * value;
                loudest = loudest.max(value.abs());
            }
            if !each(loudest, squares) {
                return Ok(());
            }
        }
        left -= count as u64;
    }
    Ok(())
}

/// Liest die Audiodaten einmal vollstaendig und misst jedes Fenster.
/// `reader` muss am Beginn der Audiodaten stehen. `progress` erhaelt den
/// Anteil gelesener Frames (0 bis 1).
///
/// # Errors
///
/// Lesefehler der Datei und Samples, die sich nicht umrechnen lassen.
// Die Zaehler bleiben bei realen Dateien weit unter 2^52, die Umrechnung
// nach f64 ist dort exakt.
#[allow(clippy::cast_precision_loss)]
pub fn scan<R: Read>(
    reader: &mut R,
    info: &WavInfo,
    window_ms: u32,
    mut progress: impl FnMut(f64),
) -> io::Result<Scan> {
    let window_frames = window_frames(window_ms, info.rate);
    let total = info.frames();
    let channels = f64::from(info.channels);
    let mut windows = Vec::with_capacity(usize::try_from(total / window_frames + 1).unwrap_or(0));
    let mut sum = 0.0f64;
    let mut in_window = 0u64;
    let mut window_peak = 0.0f64;
    let mut peak = 0.0f64;
    let mut done = 0u64;

    for_each_frame(reader, info, total, |loudest, squares| {
        sum += squares;
        window_peak = window_peak.max(loudest);
        in_window += 1;
        done += 1;
        if in_window == window_frames {
            windows.push(Window {
                rms: (sum / (in_window as f64 * channels)).sqrt(),
                peak: window_peak,
            });
            peak = peak.max(window_peak);
            sum = 0.0;
            window_peak = 0.0;
            in_window = 0;
            if windows.len() % 4096 == 0 {
                progress(done as f64 / total as f64);
            }
        }
        true
    })?;
    if in_window > 0 {
        windows.push(Window {
            rms: (sum / (in_window as f64 * channels)).sqrt(),
            peak: window_peak,
        });
        peak = peak.max(window_peak);
    }
    progress(1.0);
    Ok(Scan {
        windows,
        window_frames,
        frames: total,
        peak,
    })
}

/// Sucht das erste und das letzte Fenster der aeussersten Folgen, in denen
/// der Effektivwert ueber die geforderte Dauer ohne Unterbrechung ueber der
/// Schwelle liegt.
#[must_use]
pub fn find_windows(scan: &Scan, rate: u32, settings: &Settings) -> Option<(usize, usize)> {
    let threshold = linear(settings.threshold_db);
    let needed = usize::try_from(
        frames_for(settings.min_ms, rate)
            .div_ceil(scan.window_frames)
            .max(1),
    )
    .unwrap_or(usize::MAX);
    let loud = |window: &Window| window.rms >= threshold;
    let first = first_run(scan.windows.iter().enumerate(), needed, loud)?;
    let last = first_run(scan.windows.iter().enumerate().rev(), needed, loud)?;
    Some((first, last))
}

fn first_run<'a>(
    windows: impl Iterator<Item = (usize, &'a Window)>,
    needed: usize,
    loud: impl Fn(&Window) -> bool,
) -> Option<usize> {
    let mut run_start = None;
    let mut run = 0usize;
    for (index, window) in windows {
        if loud(window) {
            run_start.get_or_insert(index);
            run += 1;
            if run >= needed {
                return run_start;
            }
        } else {
            run_start = None;
            run = 0;
        }
    }
    None
}

/// Liest ein Fenster erneut und liefert den ersten (oder mit `last` den
/// letzten) Frame, in dem ein Kanal die Schwelle erreicht.
fn loud_frame_in<R: Read + Seek>(
    reader: &mut R,
    info: &WavInfo,
    scan: &Scan,
    index: usize,
    threshold: f64,
    last: bool,
) -> io::Result<Option<u64>> {
    let first_frame = index as u64 * scan.window_frames;
    let frames = scan
        .window_frames
        .min(scan.frames.saturating_sub(first_frame));
    reader.seek(SeekFrom::Start(
        info.data_offset + first_frame * u64::from(info.block_align),
    ))?;
    let mut found = None;
    let mut frame = first_frame;
    for_each_frame(reader, info, frames, |loudest, _| {
        if loudest >= threshold {
            found = Some(frame);
            if !last {
                return false;
            }
        }
        frame += 1;
        true
    })?;
    Ok(found)
}

/// Bestimmt Beginn und Ende samt Vor- und Nachlauf.
///
/// # Errors
///
/// Lese- und Sprungfehler beim Nachlesen der Grenzfenster.
pub fn locate<R: Read + Seek>(
    reader: &mut R,
    info: &WavInfo,
    scan: &Scan,
    settings: &Settings,
) -> io::Result<Option<Bounds>> {
    let Some((first, last)) = find_windows(scan, info.rate, settings) else {
        return Ok(None);
    };
    let threshold = linear(settings.threshold_db);
    // Ein Fenster mit Effektivwert ueber der Schwelle enthaelt immer ein
    // Sample ueber der Schwelle, weil der Effektivwert nie groesser ist als
    // der groesste Betrag. Fehlt es trotzdem, gilt die Fenstergrenze.
    let start = loud_frame_in(reader, info, scan, first, threshold, false)?
        .unwrap_or(first as u64 * scan.window_frames);
    let end = loud_frame_in(reader, info, scan, last, threshold, true)?
        .unwrap_or((last as u64 + 1) * scan.window_frames - 1);
    Ok(Some(Bounds {
        start: start.saturating_sub(frames_for(settings.pre_ms, info.rate)),
        end: (end + 1 + frames_for(settings.post_ms, info.rate)).min(scan.frames),
    }))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::cast_precision_loss,
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::cast_possible_truncation
    )]

    use super::*;
    use crate::wav::{read_header, tests::build};
    use std::io::Cursor;

    const RATE: u32 = 48_000;

    /// Stille, 1-kHz-Ton mit Amplitude 0.5 ab Phase 0, Stille; Stereo, 16 Bit.
    fn tone_file(lead: usize, tone: usize, tail: usize) -> Vec<u8> {
        let mut data = Vec::new();
        for frame in 0..lead + tone + tail {
            let value = if (lead..lead + tone).contains(&frame) {
                let t = (frame - lead) as f64 / f64::from(RATE);
                (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin() * 32_767.0).round() as i16
            } else {
                0
            };
            for _ in 0..2 {
                data.extend_from_slice(&value.to_le_bytes());
            }
        }
        build(1, 2, RATE, 16, None, &data)
    }

    fn run(file: Vec<u8>, settings: &Settings) -> (Scan, Option<Bounds>) {
        let mut cursor = Cursor::new(file);
        let info = read_header(&mut cursor).unwrap();
        cursor.seek(SeekFrom::Start(info.data_offset)).unwrap();
        let scan = scan(&mut cursor, &info, settings.window_ms, |_| {}).unwrap();
        let bounds = locate(&mut cursor, &info, &scan, settings).unwrap();
        (scan, bounds)
    }

    #[test]
    fn finds_tone_between_silence_to_the_sample() {
        let settings = Settings::default();
        let (scan, bounds) = run(tone_file(48_000, 96_000, 24_000), &settings);
        let bounds = bounds.unwrap();
        // Sample 0 des Tons ist sin(0) = 0; Sample 1 liegt deutlich ueber -50 dBFS.
        assert_eq!(bounds.start, 48_000 + 1 - 240);
        // Letztes Tonsample: Frame 143 999, sin(2*pi*95999/48) ist nicht 0.
        assert_eq!(bounds.end, 144_000 + 240);
        assert_eq!(scan.frames, 168_000);
        assert_eq!(scan.windows.len(), 350);
        assert!((scan.peak - 0.5).abs() < 0.001);
    }

    #[test]
    fn new_threshold_needs_no_new_scan() {
        let file = tone_file(4_800, 9_600, 4_800);
        let mut cursor = Cursor::new(file);
        let info = read_header(&mut cursor).unwrap();
        let scan = scan(&mut cursor, &info, 10, |_| {}).unwrap();
        let loud = Settings::default();
        let deaf = Settings {
            threshold_db: -3.0,
            ..Settings::default()
        };
        assert!(locate(&mut cursor, &info, &scan, &loud).unwrap().is_some());
        assert_eq!(locate(&mut cursor, &info, &scan, &deaf).unwrap(), None);
    }

    #[test]
    fn short_click_before_the_tone_is_ignored() {
        let mut file = tone_file(48_000, 48_000, 0);
        // Ein einzelner voller Ausschlag bei Frame 10 000
        let offset = 44 + 10_000 * 4;
        file[offset..offset + 2].copy_from_slice(&i16::MAX.to_le_bytes());
        let (scan, bounds) = run(file, &Settings::default());
        assert_eq!(bounds.unwrap().start, 48_000 + 1 - 240);
        assert!((scan.windows[20].peak - 1.0).abs() < 0.001);
    }

    #[test]
    fn silence_and_quiet_noise_give_no_bounds() {
        assert_eq!(run(tone_file(10_000, 0, 0), &Settings::default()).1, None);
        // Gleichmaessiger Pegel bei -60 dBFS
        let level = (linear(-60.0) * 32_768.0) as i16;
        let data: Vec<u8> = (0..48_000).flat_map(|_| level.to_le_bytes()).collect();
        assert_eq!(
            run(build(1, 1, RATE, 16, None, &data), &Settings::default()).1,
            None
        );
    }

    #[test]
    fn tone_shorter_than_minimum_is_ignored() {
        // 40 ms Ton bei 50 ms Mindestdauer
        assert_eq!(
            run(tone_file(4_800, 1_920, 4_800), &Settings::default()).1,
            None
        );
    }

    #[test]
    fn signal_from_first_to_last_frame_keeps_file_limits() {
        let (_, bounds) = run(tone_file(0, 9_600, 0), &Settings::default());
        // Frame 0 ist sin(0) = 0, der Vorlauf wird bei 0 abgeschnitten.
        assert_eq!(
            bounds.unwrap(),
            Bounds {
                start: 0,
                end: 9_600
            }
        );
    }

    #[test]
    fn zero_lead_in_and_tail_settings_are_exact() {
        let settings = Settings {
            pre_ms: 0,
            post_ms: 0,
            ..Settings::default()
        };
        let bounds = run(tone_file(4_800, 9_600, 4_800), &settings).1.unwrap();
        assert_eq!(
            bounds,
            Bounds {
                start: 4_801,
                end: 14_400
            }
        );
    }

    #[test]
    fn last_window_may_be_shorter() {
        // 100 Frames Ton hinter 4 800 Frames Stille: 10 volle Fenster und ein
        // Fenster mit 100 Frames.
        let (scan, _) = run(tone_file(4_800, 100, 0), &Settings::default());
        assert_eq!(scan.windows.len(), 11);
        assert!(scan.windows[10].rms > 0.3);
    }

    #[test]
    fn empty_data_gives_no_windows() {
        let (scan, bounds) = run(build(1, 2, RATE, 16, None, &[]), &Settings::default());
        assert_eq!(scan.windows.len(), 0);
        assert_eq!(bounds, None);
    }

    #[test]
    fn conversions_between_decibel_and_linear() {
        assert!((linear(-6.0) - 0.501).abs() < 0.001);
        assert!((decibel(0.5) + 6.02).abs() < 0.01);
        assert_eq!(decibel(0.0), f64::NEG_INFINITY);
        assert_eq!(frames_for(10, 48_000), 480);
        assert_eq!(frames_for(0, 48_000), 0);
        assert_eq!(window_frames(0, 48_000), 1);
    }
}
