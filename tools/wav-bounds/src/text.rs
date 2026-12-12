//! Display of times and signal levels.

use crate::bounds;

/// Time of a frame as `m:ss.mmm`.
#[allow(clippy::cast_precision_loss)] // Frame counts stay well below 2^52.
#[must_use]
pub fn clock(frames: u64, rate: u32) -> String {
    let seconds = frames as f64 / f64::from(rate);
    let minutes = (seconds / 60.0).floor();
    format!("{minutes:.0}:{:06.3}", seconds - minutes * 60.0)
}

/// Amount as dBFS with a decimal place.
#[must_use]
pub fn level(value: f64) -> String {
    let db = bounds::decibel(value);
    if db.is_finite() {
        format!("{db:.1} dBFS")
    } else {
        "-inf dBFS (digital silence)".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_shows_minutes_and_milliseconds() {
        assert_eq!(clock(0, 48_000), "0:00.000");
        assert_eq!(clock(48_000 * 75, 48_000), "1:15.000");
        assert_eq!(clock(48_000 * 75 + 240, 48_000), "1:15.005");
    }

    #[test]
    fn level_marks_digital_silence() {
        assert_eq!(level(0.5), "-6.0 dBFS");
        assert_eq!(level(0.0), "-inf dBFS (digital silence)");
    }
}
