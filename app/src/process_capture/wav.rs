//! 16-Bit-PCM-WAV in eine temporäre Datei; veröffentlicht ohne zu überschreiben.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::levels::{LevelFeed, Meter};

/// Kanäle jeder Aufnahme.
pub const CHANNELS: u16 = 2;
/// Abtastrate jeder Aufnahme in Hz.
pub const SAMPLE_RATE: u32 = 48_000;
const HEADER_BYTES: u32 = 44;
/// Größte Datenlänge, die in die 32-Bit-Felder des RIFF-Kopfs passt.
const MAX_DATA_BYTES: u64 = (u32::MAX - HEADER_BYTES) as u64;

/// 44-Byte-Kopf einer 16-Bit-PCM-WAV mit `data_bytes` Bytes Abtastwerten.
pub fn header(data_bytes: u32) -> [u8; HEADER_BYTES as usize] {
    let align = CHANNELS * 2;
    let mut h = [0u8; HEADER_BYTES as usize];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(data_bytes + HEADER_BYTES - 8).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&CHANNELS.to_le_bytes());
    h[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(SAMPLE_RATE * u32::from(align)).to_le_bytes());
    h[32..34].copy_from_slice(&align.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

/// Entstehende Aufnahme in einer temporären Datei neben dem Ziel.
pub struct WavFile {
    sink: BufWriter<File>,
    temp: PathBuf,
    destination: PathBuf,
    data_bytes: u64,
    /// Misst die Pegel alles Geschriebenen für die Anzeige.
    meter: Option<Meter>,
}

impl WavFile {
    /// Legt die temporäre Datei an.
    ///
    /// # Errors
    ///
    /// Das Ziel existiert schon, der Pfad hat keinen Dateinamen oder die
    /// Datei lässt sich nicht anlegen.
    pub fn create(destination: &Path) -> io::Result<Self> {
        if destination.symlink_metadata().is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        let mut name = destination
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
            .to_os_string();
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        name.push(format!(
            ".{}-{}.part",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = destination.with_file_name(name);
        let file = File::options().write(true).create_new(true).open(&temp)?;
        let mut wav = WavFile {
            sink: BufWriter::new(file),
            temp,
            destination: destination.to_path_buf(),
            data_bytes: 0,
            meter: None,
        };
        if let Err(e) = wav.sink.write_all(&header(0)) {
            wav.discard()?;
            return Err(e);
        }
        Ok(wav)
    }

    /// Meldet ab jetzt die Pegel alles Geschriebenen, auch der Stille für
    /// Lücken, in Blöcken an `feed`.
    pub fn measure(&mut self, feed: LevelFeed) {
        self.meter = Some(Meter::new(feed));
    }

    /// Pfad der temporären Datei.
    pub fn temp_path(&self) -> &Path {
        &self.temp
    }

    /// Bisher geschriebene Frames.
    pub fn frames(&self) -> u64 {
        self.data_bytes / u64::from(CHANNELS * 2)
    }

    /// Schreibt verschachtelte Stereo-Samples.
    ///
    /// # Errors
    ///
    /// Ungerade Anzahl Samples, Überschreiten der 4-GiB-Grenze, Schreibfehler.
    pub fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        if !samples.len().is_multiple_of(usize::from(CHANNELS)) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        if self.data_bytes + bytes.len() as u64 > MAX_DATA_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "WAV-Grenze von 4 GiB erreicht",
            ));
        }
        self.sink.write_all(&bytes)?;
        self.data_bytes += bytes.len() as u64;
        if let Some(meter) = &mut self.meter {
            meter.add(samples);
        }
        Ok(())
    }

    /// Schreibt `frames` Stereo-Nullframes in Blöcken.
    ///
    /// # Errors
    ///
    /// Wie [`WavFile::write`].
    pub fn write_zeros(&mut self, frames: u64) -> io::Result<()> {
        const BLOCK: u64 = 4096;
        let zeros = [0i16; BLOCK as usize * CHANNELS as usize];
        let mut left = frames;
        while left > 0 {
            let now = left.min(BLOCK);
            self.write(&zeros[..now as usize * usize::from(CHANNELS)])?;
            left -= now;
        }
        Ok(())
    }

    /// Trägt die Längen ein und sichert die temporäre Datei.
    fn seal(&mut self) -> io::Result<()> {
        self.sink.flush()?;
        let file = self.sink.get_mut();
        file.seek(SeekFrom::Start(0))?;
        // `write` hält `data_bytes` unter `MAX_DATA_BYTES`, der Wert passt.
        let data_bytes = u32::try_from(self.data_bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::FileTooLarge, "WAV-Grenze überschritten"))?;
        file.write_all(&header(data_bytes))?;
        file.sync_all()
    }

    /// Schließt die temporäre Datei ab, ohne sie zu veröffentlichen. Scheitert
    /// das, wird sie entfernt.
    ///
    /// # Errors
    ///
    /// Schreibfehler beim Abschluss; ein zusätzlicher Fehler beim Entfernen
    /// steht in derselben Meldung.
    pub fn finish(mut self) -> io::Result<SealedWav> {
        if let Err(error) = self.seal() {
            return Err(with_removal(error, self.discard()));
        }
        let frames = self.frames();
        let WavFile {
            sink,
            temp,
            destination,
            ..
        } = self;
        let (file, _unwritten) = sink.into_parts();
        drop(file);
        Ok(SealedWav::new(temp, destination, frames))
    }

    /// Schließt und entfernt die temporäre Datei.
    ///
    /// # Errors
    ///
    /// Fehler beim Entfernen.
    pub fn discard(self) -> io::Result<()> {
        let (file, _unwritten) = self.sink.into_parts();
        drop(file);
        std::fs::remove_file(&self.temp)
    }
}

fn with_removal(error: io::Error, removal: io::Result<()>) -> io::Error {
    match removal {
        Ok(()) => error,
        Err(removal) => io::Error::new(
            error.kind(),
            format!("{error}; Teildatei konnte nicht entfernt werden: {removal}"),
        ),
    }
}

/// Fertig geschriebene, gesicherte Aufnahme unter ihrem temporären Namen.
///
/// Sie bekommt ihren Zielnamen nur über [`SealedWav::publish`]. Wird sie
/// weder veröffentlicht noch verworfen, entfernt `Drop` die Datei; so bleibt
/// eine abgebrochene Aufnahme nie unter dem Zielnamen liegen. Nach einem
/// Absturz bleibt sie als `.part`-Datei erkennbar.
#[derive(Debug)]
pub struct SealedWav {
    temp: PathBuf,
    destination: PathBuf,
    frames: u64,
    settled: bool,
}

impl SealedWav {
    /// Übernimmt eine vollständig geschriebene temporäre WAV-Datei, die unter
    /// `destination` veröffentlicht werden soll.
    pub fn new(temp: PathBuf, destination: PathBuf, frames: u64) -> Self {
        SealedWav {
            temp,
            destination,
            frames,
            settled: false,
        }
    }

    /// Pfad der temporären Datei. Zuschnitt und Tags arbeiten hier, nie am
    /// Zielnamen.
    pub fn temp_path(&self) -> &Path {
        &self.temp
    }

    /// Zielname nach der Veröffentlichung.
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// Ändert den Zielnamen vor der Veröffentlichung. Auch der neue Name
    /// ersetzt beim Veröffentlichen keine vorhandene Datei.
    pub fn retarget(&mut self, destination: PathBuf) {
        self.destination = destination;
    }

    /// Länge in Frames beim Abschluss der Aufnahme.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Gibt der Datei ihren Zielnamen, ohne eine vorhandene Datei zu
    /// ersetzen. Scheitert das, wird die temporäre Datei entfernt.
    ///
    /// # Errors
    ///
    /// Das Ziel existiert schon oder das Umbenennen scheitert; ein
    /// zusätzlicher Fehler beim Entfernen steht in derselben Meldung.
    pub fn publish(mut self) -> io::Result<PathBuf> {
        self.settled = true;
        match crate::safe_fs::publish_no_replace(&self.temp, &self.destination) {
            Ok(()) => Ok(std::mem::take(&mut self.destination)),
            Err(error) => Err(with_removal(error, std::fs::remove_file(&self.temp))),
        }
    }

    /// Entfernt die temporäre Datei.
    ///
    /// # Errors
    ///
    /// Fehler beim Entfernen.
    pub fn discard(mut self) -> io::Result<()> {
        self.settled = true;
        std::fs::remove_file(&self.temp)
    }
}

impl Drop for SealedWav {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        match std::fs::remove_file(&self.temp) {
            Ok(()) => crate::app_log::debug(
                crate::app_log::Area::Recording,
                format!(
                    "Nicht veröffentlichte Aufnahme entfernt: {}",
                    self.temp.display()
                ),
            ),
            Err(error) => crate::app_log::info(
                crate::app_log::Area::Recording,
                format!(
                    "Nicht veröffentlichte Aufnahme konnte nicht entfernt werden ({}): {error}",
                    self.temp.display()
                ),
            ),
        }
    }
}
