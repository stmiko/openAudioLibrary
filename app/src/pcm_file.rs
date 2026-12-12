//! Read recordings of the app (48 kHz, stereo, 16 bit) from FLAC or WAV frame for frame.
//! Other formats are rejected, not converted.

#![forbid(unsafe_code)]

use std::io;
use std::path::Path;

use crate::process_capture::{CHANNELS, SAMPLE_RATE};
use crate::tr;

/// left and right samples.
pub type Frame = [i16; 2];

/// Error for files whose content does not fit the expectation.
pub fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

/// Calls `take` for each frame until the file ends or `take` cancels with `false`.
/// Everything except `.flac` is read as WAV, even the temporary files of the recording.
///
/// # Errors
///
/// Reading errors and files in another format.
pub fn visit(path: &Path, take: impl FnMut(Frame) -> bool) -> io::Result<()> {
    let flac = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("flac"));
    if flac {
        let mut reader =
            claxon::FlacReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let info = reader.streaminfo();
        check_format(info.sample_rate, info.channels, info.bits_per_sample)?;
        each_frame(
            reader.samples().map(|sample| {
                let value = sample.map_err(|error| invalid(error.to_string()))?;
                i16::try_from(value).map_err(|_| {
                    invalid(tr!("Sample außerhalb von 16 Bit", "sample outside 16 bit"))
                })
            }),
            take,
        )
    } else {
        let reader = hound::WavReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let spec = reader.spec();
        check_format(
            spec.sample_rate,
            u32::from(spec.channels),
            u32::from(spec.bits_per_sample),
        )?;
        each_frame(
            reader
                .into_samples::<i16>()
                .map(|sample| sample.map_err(|error| invalid(error.to_string()))),
            take,
        )
    }
}

fn check_format(rate: u32, channels: u32, bits: u32) -> io::Result<()> {
    if rate == SAMPLE_RATE && channels == u32::from(CHANNELS) && bits == 16 {
        Ok(())
    } else {
        Err(invalid(tr!(
            "nicht im Format der Prozessaufnahme",
            "not in the format of the process recording"
        )))
    }
}

fn each_frame(
    mut samples: impl Iterator<Item = io::Result<i16>>,
    mut take: impl FnMut(Frame) -> bool,
) -> io::Result<()> {
    while let Some(left) = samples.next() {
        let right = samples.next().ok_or_else(|| {
            invalid(tr!(
                "unvollständiger letzter Frame",
                "incomplete last frame"
            ))
        })?;
        if !take([left?, right?]) {
            break;
        }
    }
    Ok(())
}
