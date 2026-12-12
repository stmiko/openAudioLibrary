//! MP3 and M4A for the player, decoded by Media Foundation to 16-bit PCM,
//! the same output type the conversion page reads back.

use std::{io, path::Path};

use windows::{
    core::{GUID, PROPVARIANT},
    Win32::Media::MediaFoundation::{
        IMFSourceReader, MFAudioFormat_PCM, MFCreateMediaType, MFCreateSourceReaderFromURL,
        MFMediaType_Audio, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
        MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
        MF_SOURCE_READER_MEDIASOURCE,
    },
};

use super::decode::Decoder;
use crate::trf;

/// Media Foundation times are in 100-ns units.
const TICKS_PER_SECOND: u64 = 10_000_000;

fn stream() -> u32 {
    MF_SOURCE_READER_FIRST_AUDIO_STREAM.0.cast_unsigned()
}

/// Decoder for the files Media Foundation reads; COM and `MFStartup` must be
/// running on the calling thread.
pub struct MediaFoundationDecoder {
    reader: IMFSourceReader,
    rate: u32,
    channels: u16,
    frames: Option<u64>,
    /// Frame the next sample must reach before it is passed on; set by
    /// [`Decoder::seek`] because Media Foundation lands before the target.
    target: Option<u64>,
    ended: bool,
}

impl MediaFoundationDecoder {
    /// Opens `path` and asks for 16-bit PCM in the file's rate and channels.
    ///
    /// # Errors
    ///
    /// Path too long for Media Foundation, no audio stream, more than two
    /// channels.
    pub fn open(path: &Path) -> io::Result<Self> {
        let url = crate::convert::media_foundation_url(path)?;
        // SAFETY: Media Foundation objects created and used on this thread;
        // all pointers passed are to locals that outlive the calls.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&url, None).map_err(io::Error::other)?;
            let wanted = MFCreateMediaType().map_err(io::Error::other)?;
            wanted
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(io::Error::other)?;
            wanted
                .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                .map_err(io::Error::other)?;
            wanted
                .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                .map_err(io::Error::other)?;
            reader
                .SetCurrentMediaType(stream(), None, &wanted)
                .map_err(io::Error::other)?;
            let current = reader
                .GetCurrentMediaType(stream())
                .map_err(io::Error::other)?;
            let rate = current
                .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                .map_err(io::Error::other)?;
            let channels = current
                .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                .map_err(io::Error::other)?;
            let channels = u16::try_from(channels).unwrap_or(u16::MAX);
            if !(1..=2).contains(&channels) || rate == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    trf!(
                        "Nur Mono und Stereo werden abgespielt, die Datei hat {channels} Kanäle",
                        "Only mono and stereo are played, the file has {channels} channels"
                    ),
                ));
            }
            // MF_PD_DURATION is a UINT64 in 100-ns units (Media Foundation
            // documentation, "MF_PD_DURATION attribute").
            let duration = reader
                .GetPresentationAttribute(
                    MF_SOURCE_READER_MEDIASOURCE.0.cast_unsigned(),
                    &MF_PD_DURATION,
                )
                .ok()
                .and_then(|value| u64::try_from(&value).ok());
            Ok(Self {
                reader,
                rate,
                channels,
                frames: duration.map(|ticks| ticks_to_frames(ticks, rate)),
                target: None,
                ended: false,
            })
        }
    }
}

fn ticks_to_frames(ticks: u64, rate: u32) -> u64 {
    u64::try_from(u128::from(ticks) * u128::from(rate) / u128::from(TICKS_PER_SECOND))
        .unwrap_or(u64::MAX)
}

impl Decoder for MediaFoundationDecoder {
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
        loop {
            out.clear();
            if self.ended {
                return Ok(());
            }
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            let mut sample = None;
            // SAFETY: The reader belongs to this thread; the buffer is only
            // read between Lock and Unlock and in the length it reports.
            unsafe {
                self.reader
                    .ReadSample(
                        stream(),
                        0,
                        None,
                        Some(&raw mut flags),
                        Some(&raw mut timestamp),
                        Some(&raw mut sample),
                    )
                    .map_err(io::Error::other)?;
                if let Some(sample) = sample {
                    let buffer = sample
                        .ConvertToContiguousBuffer()
                        .map_err(io::Error::other)?;
                    let mut data = std::ptr::null_mut();
                    let mut length = 0u32;
                    buffer
                        .Lock(&raw mut data, None, Some(&raw mut length))
                        .map_err(io::Error::other)?;
                    // Read byte by byte: Media Foundation does not promise
                    // two-byte alignment for the buffer.
                    let bytes = std::slice::from_raw_parts(data, length as usize);
                    let (values, _) = bytes.as_chunks::<2>();
                    out.extend(
                        values
                            .iter()
                            .map(|&value| f32::from(i16::from_le_bytes(value)) / 32768.0),
                    );
                    buffer.Unlock().map_err(io::Error::other)?;
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0.cast_unsigned() != 0 {
                self.ended = true;
            }
            if let Some(target) = self.target {
                let start = ticks_to_frames(u64::try_from(timestamp).unwrap_or(0), self.rate);
                let frames = (out.len() / width) as u64;
                if start + frames <= target {
                    out.clear();
                } else {
                    let drop = usize::try_from(target.saturating_sub(start)).unwrap_or(0);
                    out.drain(..drop * width);
                    self.target = None;
                }
            }
            if !out.is_empty() || self.ended {
                return Ok(());
            }
        }
    }

    fn seek(&mut self, frame: u64) -> io::Result<()> {
        let ticks = u128::from(frame) * u128::from(TICKS_PER_SECOND) / u128::from(self.rate);
        let ticks = i64::try_from(ticks).unwrap_or(i64::MAX);
        // GUID_NULL selects 100-ns units, the position is a VT_I8
        // (IMFSourceReader::SetCurrentPosition documentation).
        let position = PROPVARIANT::from(ticks);
        // SAFETY: Both arguments are locals that outlive the call.
        unsafe {
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &raw const position)
                .map_err(io::Error::other)?;
        }
        self.target = Some(frame);
        self.ended = false;
        Ok(())
    }
}

/// Starts COM and Media Foundation for the test thread.
#[cfg(test)]
pub fn start_for_tests() {
    use windows::Win32::{
        Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION},
        System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
    };
    // SAFETY: Starting COM and Media Foundation has no preconditions; a
    // second start on the same thread only raises a reference count.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
    }
}
