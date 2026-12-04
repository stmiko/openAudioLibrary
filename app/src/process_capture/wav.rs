//! 16-Bit-PCM-WAV in eine temporäre Datei; veröffentlicht ohne zu überschreiben.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const CHANNELS: u16 = 2;
pub const SAMPLE_RATE: u32 = 48_000;
const HEADER_BYTES: u32 = 44;
/// Größte Datenlänge, die in die 32-Bit-Felder des RIFF-Kopfs passt.
const MAX_DATA_BYTES: u64 = (u32::MAX - HEADER_BYTES) as u64;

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

pub struct WavFile {
    sink: BufWriter<File>,
    temp: PathBuf,
    destination: PathBuf,
    data_bytes: u64,
}

impl WavFile {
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
        };
        if let Err(e) = wav.sink.write_all(&header(0)) {
            wav.discard()?;
            return Err(e);
        }
        Ok(wav)
    }

    pub fn temp_path(&self) -> &Path {
        &self.temp
    }

    pub fn frames(&self) -> u64 {
        self.data_bytes / u64::from(CHANNELS * 2)
    }

    /// Schreibt verschachtelte Stereo-Samples.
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
        Ok(())
    }

    /// Schreibt `frames` Stereo-Nullframes in Blöcken.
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
    pub fn seal(&mut self) -> io::Result<()> {
        self.sink.flush()?;
        let file = self.sink.get_mut();
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header(self.data_bytes as u32))?;
        file.sync_all()
    }

    /// Schließt ab und gibt der Datei den Zielnamen. Ein harter Link schlägt
    /// fehl, wenn das Ziel existiert. Bei Fehlern bleibt die `.part`-Datei.
    pub fn publish(mut self) -> io::Result<u64> {
        self.seal()?;
        let frames = self.frames();
        drop(self.sink);
        std::fs::hard_link(&self.temp, &self.destination)?;
        std::fs::remove_file(&self.temp)?;
        Ok(frames)
    }

    pub fn discard(self) -> io::Result<()> {
        let (file, _unwritten) = self.sink.into_parts();
        drop(file);
        std::fs::remove_file(&self.temp)
    }
}
