//! Messung von Beginn und Ende des hoerbaren Signals in WAV-Dateien.
//!
//! Das Ergebnis beruht allein auf einer Pegelschwelle: Leise Intros, Fade-ins
//! und Ausklingen unter der Schwelle werden nicht erkannt, und ohne Stille
//! zwischen zwei Titeln gibt es keine Grenze. Es ist ein Messwert, keine
//! Schnittvorgabe; Dateien werden nur gelesen.

pub mod bounds;
pub mod text;
pub mod wav;
