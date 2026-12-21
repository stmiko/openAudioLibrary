//! Levels of written samples in 50 ms blocks for display during recording. These
//! measurements leave the file unchanged.

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};

use super::wav::SAMPLE_RATE;

/// Frames per block: 50 ms.
pub const BLOCK_FRAMES: u32 = SAMPLE_RATE / 20;
/// So many blocks (60 s) holds the handover until collection; more are omitted for display.
pub const FEED_LIMIT: usize = 1200;

/// Signal level of a block, per channel left and right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// First frame of the block in the WAV.
    pub start: u64,
    /// peak value, 0 to 1 (full control).
    pub peak: [f32; 2],
    /// root-mean-square value 0 to 1.
    pub rms: [f32; 2],
}

/// Blocks that the write thread reports and another thread picks up.
pub type LevelFeed = Arc<Mutex<Vec<Level>>>;

/// Collects nested stereo samples into blocks.
pub struct Meter {
    feed: LevelFeed,
    start: u64,
    frames: u32,
    peak: [u16; 2],
    squares: [u64; 2],
}

impl Meter {
    /// New counter that passes full blocks to `feed`.
    pub fn new(feed: LevelFeed) -> Self {
        Self {
            feed,
            start: 0,
            frames: 0,
            peak: [0; 2],
            squares: [0; 2],
        }
    }

    /// Record nested stereo samples; each full block goes into handover.
    pub fn add(&mut self, samples: &[i16]) {
        for frame in samples.as_chunks::<2>().0 {
            for ((peak, squares), &sample) in self.peak.iter_mut().zip(&mut self.squares).zip(frame)
            {
                *peak = (*peak).max(sample.unsigned_abs());
                let value = u64::from(sample.unsigned_abs());
                *squares += value * value;
            }
            self.frames += 1;
            if self.frames == BLOCK_FRAMES {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        let full = f32::from(i16::MAX) + 1.0;
        let frames = f64::from(self.frames);
        let level = Level {
            start: self.start,
            peak: self.peak.map(|peak| f32::from(peak) / full),
            rms: self.squares.map(|squares| {
                crate::numeric::f32_from_f64(
                    (crate::numeric::f64_from_u64(squares) / frames).sqrt(),
                ) / full
            }),
        };
        {
            // A poisoned mutex only means that a reader has crashed; the list itself remains
            // valid.
            let mut feed = self
                .feed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if feed.len() < FEED_LIMIT {
                feed.push(level);
            }
        }
        self.start += u64::from(self.frames);
        self.frames = 0;
        self.peak = [0; 2];
        self.squares = [0; 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(feed: &LevelFeed) -> Vec<Level> {
        std::mem::take(&mut *feed.lock().unwrap())
    }

    #[test]
    fn full_blocks_report_peak_and_rms_per_channel() {
        let feed = LevelFeed::default();
        let mut meter = Meter::new(feed.clone());
        // On the left rectangle with half control, on the right silence.
        let mut samples = Vec::new();
        for frame in 0..BLOCK_FRAMES {
            let left = if frame % 2 == 0 { 16_384 } else { -16_384 };
            samples.extend([left, 0]);
        }
        meter.add(&samples);
        let levels = taken(&feed);
        assert_eq!(levels.len(), 1);
        assert_eq!(levels[0].start, 0);
        assert_eq!(levels[0].peak, [0.5, 0.0]);
        assert_eq!(levels[0].rms, [0.5, 0.0]);
    }

    #[test]
    fn blocks_follow_the_frames_across_calls_and_keep_partial_ones() {
        let feed = LevelFeed::default();
        let mut meter = Meter::new(feed.clone());
        let half = vec![i16::MIN; BLOCK_FRAMES as usize];
        meter.add(&half);
        assert_eq!(taken(&feed), Vec::<Level>::new());
        meter.add(&half);
        meter.add(&[0; 4]);
        meter.add(&vec![0; BLOCK_FRAMES as usize * 2]);
        let levels = taken(&feed);
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].peak, [1.0, 1.0]);
        assert_eq!(levels[1].start, u64::from(BLOCK_FRAMES));
        assert_eq!(levels[1].peak, [0.0, 0.0]);
    }

    #[test]
    fn wav_reports_the_levels_of_samples_and_of_silence_for_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let mut wav = super::super::wav::WavFile::create(&dir.path().join("a.wav")).unwrap();
        let feed = LevelFeed::default();
        wav.measure(feed.clone());
        wav.write(&vec![i16::MAX; BLOCK_FRAMES as usize * 2])
            .unwrap();
        wav.write_zeros(u64::from(BLOCK_FRAMES)).unwrap();
        let levels = taken(&feed);
        assert_eq!(levels.len(), 2);
        assert!(levels[0].peak[0] > 0.999);
        assert_eq!(levels[1].start, u64::from(BLOCK_FRAMES));
        assert_eq!(levels[1].peak, [0.0, 0.0]);
        wav.discard().unwrap();
    }

    #[test]
    fn feed_keeps_at_most_the_limit_until_taken() {
        let feed = LevelFeed::default();
        let mut meter = Meter::new(feed.clone());
        let block = vec![1; BLOCK_FRAMES as usize * 2];
        for _ in 0..FEED_LIMIT + 5 {
            meter.add(&block);
        }
        assert_eq!(taken(&feed).len(), FEED_LIMIT);
        meter.add(&block);
        let levels = taken(&feed);
        assert_eq!(levels.len(), 1);
        // The position also counts the untransferred blocks.
        assert_eq!(
            levels[0].start,
            (FEED_LIMIT as u64 + 5) * u64::from(BLOCK_FRAMES)
        );
    }
}
