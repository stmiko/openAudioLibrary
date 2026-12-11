//! Stille vor dem ersten Signal einer Prozessaufnahme finden und entfernen.
//!
//! Gemessen: Der stille Vorlauf der Prozessaufnahme enthält nur Werte
//! zwischen −1 und +1 (Prüfung des stillen Vorlaufs in
//! `investigation.cany/investigation/handoff-archiv-bis-07-12-2026.md`). Als Signal gilt deshalb
//! der erste Abtastwert außerhalb dieses Bereichs; davor entfernt der
//! Zuschnitt nur diese Werte.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Lage der Abtastwerte in einer 16-Bit-PCM-WAV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    channels: u16,
    sample_rate: u32,
    /// Byteposition des ersten Abtastwerts.
    data_start: u64,
    /// Länge der Abtastwerte in Bytes.
    data_bytes: u64,
}

impl Layout {
    fn frame_bytes(self) -> u64 {
        u64::from(self.channels) * 2
    }

    fn frames(self) -> u64 {
        self.data_bytes / self.frame_bytes()
    }
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_owned())
}

fn layout(reader: &mut (impl Read + Seek)) -> io::Result<Layout> {
    let mut riff = [0_u8; 12];
    reader.read_exact(&mut riff)?;
    if riff.get(0..4) != Some(b"RIFF") || riff.get(8..12) != Some(b"WAVE") {
        return Err(invalid("keine WAV-Datei"));
    }
    let mut format = None;
    loop {
        let mut chunk = [0_u8; 8];
        reader.read_exact(&mut chunk)?;
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let start = reader.stream_position()?;
        if &chunk[0..4] == b"fmt " {
            let mut body = [0_u8; 16];
            if size < 16 {
                return Err(invalid("fmt-Block zu kurz"));
            }
            reader.read_exact(&mut body)?;
            let tag = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let align = u16::from_le_bytes([body[12], body[13]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if tag != 1
                || bits != 16
                || channels == 0
                || u32::from(align) != u32::from(channels) * 2
            {
                return Err(invalid("kein 16-Bit-PCM"));
            }
            format = Some((channels, sample_rate));
        } else if &chunk[0..4] == b"data" {
            let (channels, sample_rate) = format.ok_or_else(|| invalid("data vor fmt"))?;
            return Ok(Layout {
                channels,
                sample_rate,
                data_start: start,
                data_bytes: size,
            });
        }
        reader.seek(SeekFrom::Start(start + size + size % 2))?;
    }
}

/// Byteposition des ersten Abtastwerts einer 16-Bit-PCM-WAV.
///
/// # Errors
///
/// Lesefehler und Dateien, die kein 16-Bit-PCM-WAV sind.
pub fn data_start(reader: &mut (impl Read + Seek)) -> io::Result<u64> {
    reader.seek(SeekFrom::Start(0))?;
    Ok(layout(reader)?.data_start)
}

/// Erster Frame mit einem Abtastwert außerhalb von ±1; `None`, wenn es
/// keinen gibt. Gelesen wird nur bis zu diesem Frame.
///
/// # Errors
///
/// Lesefehler und Dateien, die kein 16-Bit-PCM-WAV sind.
pub fn first_signal_frame(path: &Path) -> io::Result<Option<u64>> {
    let mut reader = BufReader::new(File::open(path)?);
    let layout = layout(&mut reader)?;
    let channels = u64::from(layout.channels);
    let mut data = reader.take(layout.frames() * layout.frame_bytes());
    let mut sample = [0_u8; 2];
    let mut index = 0_u64;
    loop {
        match data.read_exact(&mut sample) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        if i16::from_le_bytes(sample).unsigned_abs() > 1 {
            return Ok(Some(index / channels));
        }
        index += 1;
    }
}

fn header(layout: Layout, data_bytes: u32) -> [u8; 44] {
    let align = layout.channels * 2;
    let mut h = [0_u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(data_bytes + 36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16_u32.to_le_bytes());
    h[20..22].copy_from_slice(&1_u16.to_le_bytes());
    h[22..24].copy_from_slice(&layout.channels.to_le_bytes());
    h[24..28].copy_from_slice(&layout.sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&(layout.sample_rate * u32::from(align)).to_le_bytes());
    h[32..34].copy_from_slice(&align.to_le_bytes());
    h[34..36].copy_from_slice(&16_u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

/// Entfernt die ersten `skip` Frames von `path` und liefert die verbleibende
/// Länge in Frames. Die gekürzte Fassung entsteht zuerst daneben und ersetzt
/// das Original erst, wenn sie vollständig geschrieben ist; bei einem Fehler
/// bleibt das Original unverändert. Aufgerufen wird das nur für eine noch
/// nicht veröffentlichte Aufnahme, nie für eine Ausgabe unter ihrem Zielnamen.
///
/// # Errors
///
/// Lese- und Schreibfehler, Dateien, die kein 16-Bit-PCM-WAV sind, und
/// `skip`, das alle Frames entfernen würde.
pub fn trim_leading(path: &Path, skip: u64) -> io::Result<u64> {
    let mut reader = BufReader::new(File::open(path)?);
    let layout = layout(&mut reader)?;
    let frames = layout.frames();
    if skip >= frames {
        return Err(invalid("der Zuschnitt würde alle Frames entfernen"));
    }
    let remaining = frames - skip;
    let data_bytes = u32::try_from(remaining * layout.frame_bytes())
        .map_err(|_| invalid("Datenlänge passt nicht in den WAV-Kopf"))?;
    reader.seek(SeekFrom::Start(
        layout.data_start + skip * layout.frame_bytes(),
    ))?;
    let mut temp_name = path
        .file_name()
        .ok_or_else(|| invalid("Pfad ohne Dateinamen"))?
        .to_os_string();
    temp_name.push(".zuschnitt.part");
    let temp: PathBuf = path.with_file_name(temp_name);
    // Eine schon vorhandene Teildatei gehört nicht zu diesem Aufruf und
    // bleibt unangetastet.
    let file = File::options().write(true).create_new(true).open(&temp)?;
    let written = (|| {
        let mut writer = BufWriter::new(file);
        writer.write_all(&header(layout, data_bytes))?;
        let copied = io::copy(&mut (&mut reader).take(u64::from(data_bytes)), &mut writer)?;
        if copied != u64::from(data_bytes) {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        writer
            .into_inner()
            .map_err(|error| error.into_error())?
            .sync_all()
    })();
    drop(reader);
    if let Err(error) = written {
        // Die Teildatei ist ohne Wert; das Original bleibt maßgeblich.
        return Err(with_removal(error, &temp));
    }
    // `std::fs::rename` ersetzt laut Dokumentation ein vorhandenes Ziel.
    if let Err(error) = std::fs::rename(&temp, path) {
        return Err(with_removal(error, &temp));
    }
    Ok(remaining)
}

/// Entfernt die Teildatei des Zuschnitts; scheitert auch das, nennt der
/// Fehler beides.
fn with_removal(error: io::Error, temp: &Path) -> io::Error {
    match std::fs::remove_file(temp) {
        Ok(()) => error,
        Err(removal) => io::Error::new(
            error.kind(),
            format!(
                "{error}; Teildatei {} konnte nicht entfernt werden: {removal}",
                temp.display()
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(samples: &[i16], extra_chunk: bool) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut fmt = Vec::new();
        for value in [1_u16, 2] {
            fmt.extend_from_slice(&value.to_le_bytes());
        }
        fmt.extend_from_slice(&48_000_u32.to_le_bytes());
        fmt.extend_from_slice(&(48_000_u32 * 4).to_le_bytes());
        for value in [4_u16, 16] {
            fmt.extend_from_slice(&value.to_le_bytes());
        }
        let mut body = Vec::new();
        body.extend_from_slice(b"WAVEfmt ");
        body.extend_from_slice(&16_u32.to_le_bytes());
        body.extend_from_slice(&fmt);
        if extra_chunk {
            body.extend_from_slice(b"LIST");
            body.extend_from_slice(&3_u32.to_le_bytes());
            body.extend_from_slice(&[1, 2, 3, 0]);
        }
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&data);
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&body);
        bytes
    }

    fn samples_of(path: &Path) -> Vec<i16> {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        assert_eq!(&bytes[36..40], b"data");
        let size = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
        assert_eq!(size, bytes.len() - 44);
        bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect()
    }

    #[test]
    fn first_signal_skips_values_of_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        // Frames 0–2 still (Werte −1 … 1), Frame 3 rechter Kanal mit 2.
        std::fs::write(&path, wav(&[0, 1, -1, 0, 1, 1, 0, 2, 500, 500], false)).unwrap();
        assert_eq!(first_signal_frame(&path).unwrap(), Some(3));
        std::fs::write(&path, wav(&[0, 1, -1, 0], true)).unwrap();
        assert_eq!(first_signal_frame(&path).unwrap(), None);
        std::fs::write(&path, wav(&[], false)).unwrap();
        assert_eq!(first_signal_frame(&path).unwrap(), None);
        std::fs::write(&path, wav(&[-2, 0], true)).unwrap();
        assert_eq!(first_signal_frame(&path).unwrap(), Some(0));
    }

    #[test]
    fn other_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        std::fs::write(&path, b"RIFF\0\0\0\0AVI ").unwrap();
        assert!(first_signal_frame(&path).is_err());
        let mut float = wav(&[0, 0], false);
        float[20] = 3;
        std::fs::write(&path, &float).unwrap();
        assert!(first_signal_frame(&path).is_err());
        assert!(trim_leading(&path, 0).is_err());
        assert!(first_signal_frame(&dir.path().join("fehlt.wav")).is_err());
    }

    #[test]
    fn trim_removes_leading_frames_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Titel.wav");
        std::fs::write(&path, wav(&[0, 1, -1, 0, 300, -300, 7, 8], true)).unwrap();
        assert_eq!(trim_leading(&path, 2).unwrap(), 2);
        assert_eq!(samples_of(&path), [300, -300, 7, 8]);
        assert_eq!(first_signal_frame(&path).unwrap(), Some(0));
        // Nichts bleibt neben der Datei liegen.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn trim_of_zero_frames_rewrites_the_same_samples() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Titel.wav");
        std::fs::write(&path, wav(&[5, 6, 7, 8], false)).unwrap();
        assert_eq!(trim_leading(&path, 0).unwrap(), 2);
        assert_eq!(samples_of(&path), [5, 6, 7, 8]);
    }

    #[test]
    fn failed_trim_keeps_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Titel.wav");
        let original = wav(&[0, 0, 9, 9], false);
        std::fs::write(&path, &original).unwrap();
        assert!(trim_leading(&path, 2).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        // Eine vorhandene Teildatei wird weder überschrieben noch gelöscht;
        // der Zuschnitt unterbleibt dann.
        let blocker = dir.path().join("Titel.wav.zuschnitt.part");
        std::fs::write(&blocker, b"alt").unwrap();
        assert!(trim_leading(&path, 1).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read(&blocker).unwrap(), b"alt");
    }
}
