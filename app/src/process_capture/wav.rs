//! 16-bit PCM-WAV into a temporary file; published without overwriting.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::levels::{LevelFeed, Meter};
use crate::{tr, trf};

/// Channels of each recording.
pub const CHANNELS: u16 = 2;
/// sampling rate of each recording in Hz.
pub const SAMPLE_RATE: u32 = 48_000;
const HEADER_BYTES: u32 = 44;
/// Largest data length that fits into the 32-bit fields of the RIFF header.
const MAX_DATA_BYTES: u64 = (u32::MAX - HEADER_BYTES) as u64;

/// 44-byte header of a 16-bit PCM WAV with `data_bytes` bytes of samples.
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

/// Emerging recording in a temporary file next to the target.
pub struct WavFile {
    sink: BufWriter<File>,
    temp: PathBuf,
    destination: PathBuf,
    data_bytes: u64,
    /// Measures the signal level of everything written for the display.
    meter: Option<Meter>,
}

impl WavFile {
    /// Create the temporary file.
    ///
    /// # Errors
    ///
    /// The destination already exists, the path does not have a filename or the file cannot
    /// be created.
    pub fn create(destination: &Path) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        if destination.symlink_metadata().is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        let mut name = destination
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
            .to_os_string();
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

    /// From now on, report the signal levels of everything written, including the silence
    /// for gaps, in blocks to `feed`.
    pub fn measure(&mut self, feed: LevelFeed) {
        self.meter = Some(Meter::new(feed));
    }

    /// Path of the temporary file.
    pub fn temp_path(&self) -> &Path {
        &self.temp
    }

    /// Previously written frames.
    pub fn frames(&self) -> u64 {
        self.data_bytes / u64::from(CHANNELS * 2)
    }

    /// Writes nested stereo samples.
    ///
    /// # Errors
    ///
    /// Odd number of samples, exceeding the 4-GiB limit, spelling error.
    pub fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        if !samples.len().is_multiple_of(usize::from(CHANNELS)) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        if self.data_bytes + bytes.len() as u64 > MAX_DATA_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                crate::tr!(
                    "WAV-Grenze von 4 GiB erreicht",
                    "WAV limit of 4 GiB reached"
                ),
            ));
        }
        self.sink.write_all(&bytes)?;
        self.data_bytes += bytes.len() as u64;
        if let Some(meter) = &mut self.meter {
            meter.add(samples);
        }
        Ok(())
    }

    /// Writes `frames` stereo zero frames in blocks.
    ///
    /// # Errors
    ///
    /// Like [`WavFile::write`].
    pub fn write_zeros(&mut self, frames: u64) -> io::Result<()> {
        const BLOCK_FRAMES: usize = 4096;
        let zeros = [0i16; BLOCK_FRAMES * CHANNELS as usize];
        let mut left = frames;
        while left > 0 {
            let now = usize::try_from(left).map_or(BLOCK_FRAMES, |left| left.min(BLOCK_FRAMES));
            let block = zeros.get(..now * usize::from(CHANNELS)).unwrap_or(&zeros);
            self.write(block)?;
            left -= now as u64;
        }
        Ok(())
    }

    /// Carries the lengths and backs up the temporary file.
    fn seal(&mut self) -> io::Result<()> {
        self.sink.flush()?;
        let file = self.sink.get_mut();
        file.seek(SeekFrom::Start(0))?;
        // `write` keeps `data_bytes` below `MAX_DATA_BYTES`, the value fits.
        let data_bytes = u32::try_from(self.data_bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::FileTooLarge,
                tr!("WAV-Grenze überschritten", "WAV limit exceeded"),
            )
        })?;
        file.write_all(&header(data_bytes))?;
        file.sync_all()
    }

    /// Completes the temporary file without publishing it. If it fails, it will be removed.
    ///
    /// # Errors
    ///
    /// Writing error on completion; an additional error on removal is in the same message.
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

    /// Closes and removes the temporary file.
    ///
    /// # Errors
    ///
    /// Error in removal.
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
            trf!(
                "{error}; Teildatei konnte nicht entfernt werden: {removal}",
                "{error}; partial file could not be removed: {removal}"
            ),
        ),
    }
}

/// Finished written, secured recording under their temporary name.
///
/// It gets its target name only over [`SealedWav::publish`]. If it is neither published nor
/// discarded, `Drop` removes the file; the aborted recording never falls below the target
/// name. After a crash, it remains recognizable as an `.part` file.
#[derive(Debug)]
pub struct SealedWav {
    temp: PathBuf,
    destination: PathBuf,
    frames: u64,
    settled: bool,
}

impl SealedWav {
    /// Takes over a fully written temporary WAV file to be published under `destination`.
    pub fn new(temp: PathBuf, destination: PathBuf, frames: u64) -> Self {
        SealedWav {
            temp,
            destination,
            frames,
            settled: false,
        }
    }

    /// Path of the temporary file. Cutting and tags work here, never on the target name.
    pub fn temp_path(&self) -> &Path {
        &self.temp
    }

    /// Target name after publication.
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// Changes the target name before publication. Even the new name does not replace an
    /// existing file when it is published.
    pub fn retarget(&mut self, destination: PathBuf) {
        self.destination = destination;
    }

    /// Length in frames when the recording is completed.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Gives the file its target name without replacing an existing file. If this fails, the
    /// temporary file is removed.
    ///
    /// # Errors
    ///
    /// The target already exists or the renaming fails; an additional error in the removal
    /// is in the same message.
    pub fn publish(mut self) -> io::Result<PathBuf> {
        self.settled = true;
        match crate::safe_fs::publish_no_replace(&self.temp, &self.destination) {
            Ok(()) => Ok(std::mem::take(&mut self.destination)),
            Err(error) => Err(with_removal(error, std::fs::remove_file(&self.temp))),
        }
    }

    /// Removes the temporary file.
    ///
    /// # Errors
    ///
    /// Error in removal.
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
                format!("Unpublished recording removed: {}", self.temp.display()),
            ),
            Err(error) => crate::app_log::info(
                crate::app_log::Area::Recording,
                format!(
                    "Unpublished recording could not be removed ({}): {error}",
                    self.temp.display()
                ),
            ),
        }
    }
}
