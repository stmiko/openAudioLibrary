//! Signal level measurement in windows and search for the start and end of the signal.
//!
//! One pass records the RMS and peak for each window. Changing the threshold requires only a
//! new search and rereading two windows.

use std::io::{self, Read, Seek, SeekFrom};

use crate::wav::{self, WavInfo};

/// Search settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// threshold in dBFS; windows and samples above this signal level are considered
    /// audible.
    pub threshold_db: f64,
    /// Window length in milliseconds.
    pub window_ms: u32,
    /// The signal shall remain above the threshold without interruption for such time.
    pub min_ms: u32,
    /// Before the first audible sample.
    pub pre_ms: u32,
    /// After the last audible sample.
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

/// Measurements of a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// Rms value over all samples of the window.
    pub rms: f64,
    /// Largest amount of a sample in the window.
    pub peak: f64,
}

/// Result of a run over the entire file.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    /// Measured values of all windows in chronological order.
    pub windows: Vec<Window>,
    /// Frames per window. The last window may be shorter.
    pub window_frames: u64,
    /// Number of frames read.
    pub frames: u64,
    /// Maximum amount of a sample.
    pub peak: f64,
}

/// Start (included) and end (exclusively) as a frame index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// First frame of the signal and the lead.
    pub start: u64,
    /// Frame directly behind the signal and follow-up.
    pub end: u64,
}

/// Converts dBFS into an amount between 0 and 1.
#[must_use]
pub fn linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Converts an amount into dBFS; 0 is minus infinity.
#[must_use]
pub fn decibel(value: f64) -> f64 {
    20.0 * value.log10()
}

/// Number of frames for one duration (rounded).
#[must_use]
pub fn frames_for(ms: u32, rate: u32) -> u64 {
    u64::from(ms) * u64::from(rate) / 1000
}

/// Window length in frames, at least 1.
#[must_use]
pub fn window_frames(window_ms: u32, rate: u32) -> u64 {
    frames_for(window_ms, rate).max(1)
}

fn io_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Read up to `frames` frames and call `each` for each frame with its largest channel amount
/// and the square sum of its samples.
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

/// Read the audio data once and measure each window. `reader` must be at the beginning of
/// the audio data. `progress` receives the proportion of read frames (0 to 1).
///
/// # Errors
///
/// Read errors of the file and samples that cannot be converted.
// The counters remain far below 2^52 for real files, the conversion to f64 is exact there.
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

/// Seek out the first and last windows of the outermost sequences where the root-mean-square
/// value is above the threshold over the required uninterrupted duration.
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

/// Read a window again and deliver the first (or with `last` the last) frame in which a
/// channel reaches the threshold.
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

/// Determines the beginning and end together with the pre- and post-run.
///
/// # Errors
///
/// Reading and jump errors when reading the border windows.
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
    // A window with an RMS level above the threshold always contains a sample above the
    // threshold because the RMS level is never greater than the largest amount. If it is
    // missing, the window boundary applies.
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

    /// Silence, 1 kHz sound with amplitude 0.5 from phase 0, stillness; stereo, 16 bits.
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
        // Sample 0 of the tone is sin(0) = 0; Sample 1 is clearly above -50 dBFS.
        assert_eq!(bounds.start, 48_000 + 1 - 240);
        // Last sound sample: Frame 143 999, sin(2*pi*95999/48) is not 0.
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
        // A single full rash at Frame 10,000
        let offset = 44 + 10_000 * 4;
        file[offset..offset + 2].copy_from_slice(&i16::MAX.to_le_bytes());
        let (scan, bounds) = run(file, &Settings::default());
        assert_eq!(bounds.unwrap().start, 48_000 + 1 - 240);
        assert!((scan.windows[20].peak - 1.0).abs() < 0.001);
    }

    #[test]
    fn silence_and_quiet_noise_give_no_bounds() {
        assert_eq!(run(tone_file(10_000, 0, 0), &Settings::default()).1, None);
        // Uniform signal level at -60 dBFS
        let level = (linear(-60.0) * 32_768.0) as i16;
        let data: Vec<u8> = (0..48_000).flat_map(|_| level.to_le_bytes()).collect();
        assert_eq!(
            run(build(1, 1, RATE, 16, None, &data), &Settings::default()).1,
            None
        );
    }

    #[test]
    fn tone_shorter_than_minimum_is_ignored() {
        // 40 ms Tone at minimum duration of 50 ms
        assert_eq!(
            run(tone_file(4_800, 1_920, 4_800), &Settings::default()).1,
            None
        );
    }

    #[test]
    fn signal_from_first_to_last_frame_keeps_file_limits() {
        let (_, bounds) = run(tone_file(0, 9_600, 0), &Settings::default());
        // Frame 0 is sin(0) = 0, the lead is cut off at 0.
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
        // 100 Frames Tone behind 4 800 Frames Silence: 10 full windows and one window with
        // 100 frames.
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
