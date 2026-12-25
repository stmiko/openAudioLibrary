//! MP3 and M4A for the player in the macOS build, decoded by `AudioToolbox` (`ExtAudioFile`) to
//! 32-bit float, the same format the conversion page reads back. Counterpart of
//! `playback/media_foundation.rs` on Windows.

use std::{io, path::Path};

use super::decode::Decoder;
use crate::macos::audio_toolbox::{
    float_format, ExtFile, StreamDescription, PROPERTY_CLIENT_DATA_FORMAT,
    PROPERTY_FILE_DATA_FORMAT, PROPERTY_FILE_LENGTH_FRAMES,
};
use crate::trf;

/// Frames per block handed to the player.
const BLOCK_FRAMES: usize = 4096;

/// Decoder for the files `AudioToolbox` reads.
pub struct AudioToolboxDecoder {
    file: ExtFile,
    rate: u32,
    channels: u16,
    frames: Option<u64>,
}

impl AudioToolboxDecoder {
    /// Opens `path` and asks for 32-bit float in the file's rate and channels.
    ///
    /// # Errors
    ///
    /// Unreadable file, no audio, more than two channels.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = ExtFile::open(path)?;
        let format = file.get(
            "ExtAudioFile file format",
            PROPERTY_FILE_DATA_FORMAT,
            StreamDescription::default(),
        )?;
        let channels = u16::try_from(format.channels_per_frame).unwrap_or(u16::MAX);
        // Core Audio states the rate as a float; files carry whole hertz.
        let rate = crate::numeric::saturating_u32(format.sample_rate.round());
        if !(1..=2).contains(&channels) || rate == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                trf!(
                    "Nur Mono und Stereo werden abgespielt, die Datei hat {channels} Kanäle",
                    "Only mono and stereo are played, the file has {channels} channels"
                ),
            ));
        }
        file.set(
            "ExtAudioFile client format",
            PROPERTY_CLIENT_DATA_FORMAT,
            &float_format(rate, channels),
        )?;
        // The length is given in frames of the file format, which has the same rate as the
        // client format set above.
        let frames = file
            .get("ExtAudioFile length", PROPERTY_FILE_LENGTH_FRAMES, 0i64)
            .ok()
            .and_then(|frames| u64::try_from(frames).ok());
        Ok(Self {
            file,
            rate,
            channels,
            frames,
        })
    }
}

impl Decoder for AudioToolboxDecoder {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn frames(&self) -> Option<u64> {
        self.frames
    }

    fn read(&mut self, out: &mut Vec<f32>) -> io::Result<()> {
        let width = usize::from(self.channels);
        out.clear();
        out.resize(BLOCK_FRAMES * width, 0.0);
        let frames = self.file.read(out, self.channels)?;
        out.truncate(frames as usize * width);
        Ok(())
    }

    fn seek(&mut self, frame: u64) -> io::Result<()> {
        // `ExtAudioFileSeek` lands on the requested frame itself (`ExtendedAudioFile.h`); a
        // frame past the end gives an empty block next.
        let frame = self.frames.map_or(frame, |length| frame.min(length));
        self.file.seek(frame)
    }
}

/// `AudioToolbox` needs no start on the test thread; counterpart of the Media Foundation start
/// on Windows.
#[cfg(test)]
pub fn start_for_tests() {}
