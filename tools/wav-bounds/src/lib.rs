//! Measurement of the beginning and end of the audible signal in WAV files.
//!
//! The result is based solely on a signal level threshold: quiet intros, fade-ins and decays
//! below the threshold are not detected, and without silence between two tracks there is no
//! limit. It is a metric, not a cut specification; files are only read.

pub mod bounds;
pub mod text;
pub mod wav;
