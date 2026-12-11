//! Liest Aufnahmen der App (48 kHz, Stereo, 16 Bit) aus FLAC oder WAV Frame
//! für Frame. Andere Formate werden abgelehnt, nicht umgerechnet.

#![forbid(unsafe_code)]

use std::io;
use std::path::Path;

use crate::process_capture::{CHANNELS, SAMPLE_RATE};

/// Linker und rechter Abtastwert.
pub type Frame = [i16; 2];

/// Fehler für Dateien, deren Inhalt nicht zur Erwartung passt.
pub fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

/// Ruft `take` für jeden Frame auf, bis die Datei endet oder `take` mit
/// `false` abbricht. Alles außer `.flac` wird als WAV gelesen, auch die
/// temporären Dateien der Aufnahme.
///
/// # Errors
///
/// Lesefehler und Dateien in einem anderen Format.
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
                i16::try_from(value).map_err(|_| invalid("Sample außerhalb von 16 Bit"))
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
        Err(invalid("nicht im Format der Prozessaufnahme"))
    }
}

fn each_frame(
    mut samples: impl Iterator<Item = io::Result<i16>>,
    mut take: impl FnMut(Frame) -> bool,
) -> io::Result<()> {
    while let Some(left) = samples.next() {
        let right = samples
            .next()
            .ok_or_else(|| invalid("unvollständiger letzter Frame"))?;
        if !take([left?, right?]) {
            break;
        }
    }
    Ok(())
}
