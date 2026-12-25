//! Decoders for the player: every format the tag editor can open, as
//! interleaved `f32` samples in -1..1.

#![forbid(unsafe_code)]

use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
use super::audio_toolbox::AudioToolboxDecoder as SystemDecoder;
#[cfg(target_os = "windows")]
use super::media_foundation::MediaFoundationDecoder as SystemDecoder;
use crate::numeric;
use crate::{tr, trf};

/// Source of samples for the output.
pub trait Decoder {
    /// Sample rate in Hz.
    fn rate(&self) -> u32;
    /// Number of interleaved channels, 1 or 2.
    fn channels(&self) -> u16;
    /// Length in frames, `None` when the file does not tell.
    fn frames(&self) -> Option<u64>;
    /// Replaces `out` with the next block of interleaved samples; an empty
    /// block means the end of the file.
    ///
    /// # Errors
    ///
    /// Read or decoding errors.
    fn read(&mut self, out: &mut Vec<f32>) -> io::Result<()>;
    /// Continues at `frame`; a frame past the end gives an empty block next.
    ///
    /// # Errors
    ///
    /// Read or decoding errors.
    fn seek(&mut self, frame: u64) -> io::Result<()>;
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn check_channels(channels: u16) -> io::Result<u16> {
    if (1..=2).contains(&channels) {
        Ok(channels)
    } else {
        Err(invalid(trf!(
            "Nur Mono und Stereo werden abgespielt, die Datei hat {channels} Kanäle",
            "Only mono and stereo are played, the file has {channels} channels"
        )))
    }
}

/// Opens `path` with the decoder for its extension. MP3 and M4A go through
/// Media Foundation on Windows, which needs COM and `MFStartup` on the calling
/// thread, and through `AudioToolbox` on macOS.
///
/// # Errors
///
/// Unknown extension, unreadable file or a format the player does not
/// handle (more than two channels).
pub fn open(path: &Path) -> io::Result<Box<dyn Decoder>> {
    match extension(path).as_str() {
        "wav" => Ok(Box::new(WavDecoder::open(path)?)),
        "flac" => Ok(Box::new(FlacDecoder::open(path, 0)?)),
        "mp3" | "m4a" => Ok(Box::new(SystemDecoder::open(path)?)),
        "ogg" => Ok(Box::new(VorbisDecoder::open(path, 0)?)),
        "opus" => Ok(Box::new(OpusDecoder::open(path, 0)?)),
        other => Err(invalid(trf!(
            "Dateityp „{other}“ wird nicht abgespielt",
            "File type “{other}” is not played"
        ))),
    }
}

/// Drops whole frames from the front of `block` while `skip` is not zero.
fn discard(block: &mut Vec<f32>, channels: u16, skip: &mut u64) {
    if *skip == 0 {
        return;
    }
    let width = usize::from(channels);
    let frames = block.len() / width;
    let dropped = usize::try_from(*skip).unwrap_or(usize::MAX).min(frames);
    block.drain(..dropped * width);
    *skip -= dropped as u64;
}

/// Scale from signed integers of `bits` to -1..1.
fn int_scale(bits: u16) -> f32 {
    let full = 1u64 << (bits.clamp(1, 32) - 1);
    1.0 / numeric::f32_from_f64(numeric::f64_from_u64(full))
}

// ------------------------------------------------------------------- WAV

struct WavDecoder {
    reader: hound::WavReader<BufReader<File>>,
    spec: hound::WavSpec,
    frames: u64,
}

/// Frames per block for formats that do not come in blocks of their own.
const BLOCK_FRAMES: usize = 4096;

impl WavDecoder {
    fn open(path: &Path) -> io::Result<Self> {
        let reader = hound::WavReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let spec = reader.spec();
        check_channels(spec.channels)?;
        Ok(Self {
            frames: u64::from(reader.duration()),
            reader,
            spec,
        })
    }
}

impl Decoder for WavDecoder {
    fn rate(&self) -> u32 {
        self.spec.sample_rate
    }

    fn channels(&self) -> u16 {
        self.spec.channels
    }

    fn frames(&self) -> Option<u64> {
        Some(self.frames)
    }

    fn read(&mut self, out: &mut Vec<f32>) -> io::Result<()> {
        out.clear();
        let wanted = BLOCK_FRAMES * usize::from(self.spec.channels);
        if self.spec.sample_format == hound::SampleFormat::Float {
            for sample in self.reader.samples::<f32>().take(wanted) {
                out.push(sample.map_err(|error| invalid(error.to_string()))?);
            }
        } else {
            let scale = int_scale(self.spec.bits_per_sample);
            for sample in self.reader.samples::<i32>().take(wanted) {
                let value = sample.map_err(|error| invalid(error.to_string()))?;
                out.push(numeric::f32_from_i32(value) * scale);
            }
        }
        Ok(())
    }

    fn seek(&mut self, frame: u64) -> io::Result<()> {
        // `WavReader::seek` takes frames and stays inside the data chunk
        // when given at most `duration()` (hound 3.5.1, `read.rs`).
        let frame = u32::try_from(frame.min(self.frames)).unwrap_or(u32::MAX);
        self.reader.seek(frame)
    }
}

// ------------------------------------------------------------------ FLAC

struct FlacDecoder {
    path: PathBuf,
    reader: claxon::FlacReader<File>,
    info: claxon::metadata::StreamInfo,
    buffer: Vec<i32>,
    skip: u64,
}

impl FlacDecoder {
    /// Opens the file and drops the first `skip` frames; claxon cannot seek.
    fn open(path: &Path, skip: u64) -> io::Result<Self> {
        let reader = claxon::FlacReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let info = reader.streaminfo();
        check_channels(u16::try_from(info.channels).unwrap_or(u16::MAX))?;
        Ok(Self {
            path: path.to_owned(),
            reader,
            info,
            buffer: Vec::new(),
            skip,
        })
    }
}

impl Decoder for FlacDecoder {
    fn rate(&self) -> u32 {
        self.info.sample_rate
    }

    fn channels(&self) -> u16 {
        u16::try_from(self.info.channels).unwrap_or(2)
    }

    fn frames(&self) -> Option<u64> {
        self.info.samples
    }

    fn read(&mut self, out: &mut Vec<f32>) -> io::Result<()> {
        let scale = int_scale(u16::try_from(self.info.bits_per_sample).unwrap_or(16));
        let channels = self.channels();
        loop {
            out.clear();
            let buffer = std::mem::take(&mut self.buffer);
            // A fresh `FrameReader` per block is fine: it only wraps the
            // reader's buffered input (claxon 0.4.3, `lib.rs`).
            let Some(block) = self
                .reader
                .blocks()
                .read_next_or_eof(buffer)
                .map_err(|error| invalid(error.to_string()))?
            else {
                return Ok(());
            };
            for index in 0..block.duration() {
                for channel in 0..block.channels() {
                    out.push(numeric::f32_from_i32(block.sample(channel, index)) * scale);
                }
            }
            self.buffer = block.into_buffer();
            discard(out, channels, &mut self.skip);
            if !out.is_empty() {
                return Ok(());
            }
        }
    }

    fn seek(&mut self, frame: u64) -> io::Result<()> {
        *self = Self::open(&self.path, frame)?;
        Ok(())
    }
}

// ---------------------------------------------------------------- Ogg

/// Granule position of the last page in an Ogg file (RFC 3533, section 6):
/// the header starts with `OggS`, version 0, and the page found must end
/// exactly at the end of the file.
fn last_granule(path: &Path) -> io::Result<Option<u64>> {
    // A page is at most 27 + 255 + 255 × 255 bytes long.
    const MAX_PAGE: u64 = 27 + 255 + 255 * 255;
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(MAX_PAGE);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    let mut at = tail.len();
    while let Some(found) = tail
        .get(..at)
        .and_then(|head| head.windows(4).rposition(|bytes| bytes == b"OggS"))
    {
        at = found;
        let page = tail.get(found..).unwrap_or_default();
        let (Some(&0), Some(&count)) = (page.get(4), page.get(26)) else {
            continue;
        };
        let segments = page.get(27..27 + usize::from(count));
        let body: usize = segments.map_or(0, |lacing| lacing.iter().map(|&v| usize::from(v)).sum());
        if segments.is_some() && 27 + usize::from(count) + body == page.len() {
            let granule = page
                .get(6..14)
                .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
                .map(u64::from_le_bytes);
            return Ok(granule);
        }
    }
    Ok(None)
}

struct VorbisDecoder {
    path: PathBuf,
    decoder: vorbis_rs::VorbisDecoder<BufReader<File>>,
    frames: Option<u64>,
    skip: u64,
}

impl VorbisDecoder {
    /// Opens the file and drops the first `skip` frames. For Vorbis the
    /// granule position counts PCM frames (Vorbis I specification, A.2).
    fn open(path: &Path, skip: u64) -> io::Result<Self> {
        let decoder = vorbis_rs::VorbisDecoder::new(BufReader::new(File::open(path)?))
            .map_err(|error| invalid(error.to_string()))?;
        check_channels(u16::from(decoder.channels().get()))?;
        Ok(Self {
            path: path.to_owned(),
            decoder,
            frames: last_granule(path)?,
            skip,
        })
    }
}

impl Decoder for VorbisDecoder {
    fn rate(&self) -> u32 {
        self.decoder.sampling_frequency().get()
    }

    fn channels(&self) -> u16 {
        u16::from(self.decoder.channels().get())
    }

    fn frames(&self) -> Option<u64> {
        self.frames
    }

    fn read(&mut self, out: &mut Vec<f32>) -> io::Result<()> {
        let channels = self.channels();
        loop {
            out.clear();
            let Some(block) = self
                .decoder
                .decode_audio_block()
                .map_err(|error| invalid(error.to_string()))?
            else {
                return Ok(());
            };
            let planes = block.samples();
            let length = planes.first().map_or(0, |plane| plane.len());
            for index in 0..length {
                for plane in planes {
                    out.push(plane.get(index).copied().unwrap_or_default());
                }
            }
            discard(out, channels, &mut self.skip);
            if !out.is_empty() {
                return Ok(());
            }
        }
    }

    fn seek(&mut self, frame: u64) -> io::Result<()> {
        *self = Self::open(&self.path, frame)?;
        Ok(())
    }
}

/// Opus always decodes at 48 kHz (RFC 7845, section 4).
const OPUS_RATE: u32 = 48_000;

/// Longest Opus packet: 120 ms at 48 kHz (RFC 6716, section 3.2.5).
const OPUS_MAX_FRAMES: usize = 5760;

struct OpusDecoder {
    path: PathBuf,
    packets: ogg::PacketReader<BufReader<File>>,
    decoder: opus::Decoder,
    channels: u16,
    frames: Option<u64>,
    buffer: Vec<f32>,
    skip: u64,
    /// Frames passed on so far, counted from the start of the file.
    emitted: u64,
}

impl OpusDecoder {
    /// Opens the file and drops the pre-skip plus the first `skip` frames.
    fn open(path: &Path, skip: u64) -> io::Result<Self> {
        let mut packets = ogg::PacketReader::new(BufReader::new(File::open(path)?));
        let read = |packets: &mut ogg::PacketReader<BufReader<File>>| {
            packets
                .read_packet()
                .map_err(|error| invalid(error.to_string()))?
                .ok_or_else(|| invalid(crate::tr!("Opus-Kopf fehlt", "Opus header missing")))
        };
        // Identification header (RFC 7845, section 5.1): magic, version,
        // channel count at 9, pre-skip at 10..12, mapping family at 18.
        let head = read(&mut packets)?;
        let Some([b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', _, count, low, high, ..]) =
            head.data.get(..19)
        else {
            return Err(invalid(crate::tr!(
                "Opus-Kopf fehlt",
                "Opus header missing"
            )));
        };
        let channels = check_channels(u16::from(*count))?;
        if head.data.get(18) != Some(&0) {
            return Err(invalid(tr!(
                "Opus mit Kanalzuordnung wird nicht abgespielt",
                "Opus with channel mapping is not played"
            )));
        }
        let pre_skip = u64::from(u16::from_le_bytes([*low, *high]));
        // Comment header.
        read(&mut packets)?;
        let decoder = opus::Decoder::new(
            OPUS_RATE,
            if channels == 1 {
                opus::Channels::Mono
            } else {
                opus::Channels::Stereo
            },
        )
        .map_err(|error| invalid(error.to_string()))?;
        Ok(Self {
            path: path.to_owned(),
            packets,
            decoder,
            channels,
            frames: last_granule(path)?.map(|granule| granule.saturating_sub(pre_skip)),
            buffer: vec![0.0; OPUS_MAX_FRAMES * usize::from(channels)],
            skip: pre_skip + skip,
            emitted: skip,
        })
    }
}

impl Decoder for OpusDecoder {
    fn rate(&self) -> u32 {
        OPUS_RATE
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn frames(&self) -> Option<u64> {
        self.frames
    }

    fn read(&mut self, out: &mut Vec<f32>) -> io::Result<()> {
        loop {
            out.clear();
            let Some(packet) = self
                .packets
                .read_packet()
                .map_err(|error| invalid(error.to_string()))?
            else {
                return Ok(());
            };
            let frames = self
                .decoder
                .decode_float(&packet.data, &mut self.buffer, false)
                .map_err(|error| invalid(error.to_string()))?;
            let samples = frames * usize::from(self.channels);
            out.extend_from_slice(self.buffer.get(..samples).unwrap_or(&self.buffer));
            discard(out, self.channels, &mut self.skip);
            // The last granule position marks the end; decoded samples
            // beyond it are dropped (RFC 7845, section 4.4).
            if let Some(length) = self.frames {
                let left = length.saturating_sub(self.emitted);
                let keep = usize::try_from(left).unwrap_or(usize::MAX);
                out.truncate(keep.saturating_mul(usize::from(self.channels)));
                if left == 0 {
                    out.clear();
                    return Ok(());
                }
            }
            self.emitted += (out.len() / usize::from(self.channels)) as u64;
            if !out.is_empty() {
                return Ok(());
            }
        }
    }

    fn seek(&mut self, frame: u64) -> io::Result<()> {
        *self = Self::open(&self.path, frame)?;
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Test signals and measurements with value ranges fixed in the tests"
)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use crate::playback::audio_toolbox::start_for_tests;
    #[cfg(target_os = "windows")]
    use crate::playback::media_foundation::start_for_tests;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/tag_editor")
            .join(name)
    }

    fn decode_all(decoder: &mut dyn Decoder) -> Vec<f32> {
        let mut all = Vec::new();
        let mut block = Vec::new();
        loop {
            decoder.read(&mut block).unwrap();
            if block.is_empty() {
                return all;
            }
            all.extend_from_slice(&block);
        }
    }

    /// Amplitude at 440 Hz in the left channel, by projection on sine and
    /// cosine over whole periods. Only frames 6000 to 18000 count, away from
    /// the padding lossy encoders add at both ends.
    fn amplitude_440(samples: &[f32], rate: u32) -> f64 {
        let left: Vec<f64> = samples
            .iter()
            .step_by(2)
            .skip(6000)
            .take(12_000)
            .map(|&v| f64::from(v))
            .collect();
        let omega = std::f64::consts::TAU * 440.0 / f64::from(rate);
        let periods = (left.len() as f64 * 440.0 / f64::from(rate)).floor();
        let length = (periods * f64::from(rate) / 440.0) as usize;
        let (mut s, mut c) = (0.0, 0.0);
        for (index, value) in left.iter().take(length).enumerate() {
            let (sin, cos) = (omega * index as f64).sin_cos();
            s += value * sin;
            c += value * cos;
        }
        2.0 * (s * s + c * c).sqrt() / length as f64
    }

    /// Level at 440 Hz in frames 6000 to 18000 of each fixture, measured on
    /// 12-12-2026 from ffmpeg 9.1's decoding of the same files (`-f f32le`).
    const LEVELS: [(&str, f64); 6] = [
        ("sine.wav", 0.0884),
        ("sine.flac", 0.0884),
        ("sine.mp3", 0.0840),
        ("sine.m4a", 0.0883),
        ("sine.ogg", 0.0890),
        ("sine.opus", 0.0884),
    ];

    // The fixtures are 0.5 s of a 440 Hz sine at 48 kHz stereo (README
    // there).
    #[test]
    fn every_format_decodes_the_test_sine() {
        start_for_tests();
        let reference = decode_all(open(&fixture("sine.wav")).unwrap().as_mut());
        assert_eq!(reference.len(), 2 * 24_000);
        for (name, level) in LEVELS {
            let mut decoder = open(&fixture(name)).unwrap();
            assert_eq!(decoder.rate(), 48_000, "{name}");
            assert_eq!(decoder.channels(), 2, "{name}");
            let samples = decode_all(decoder.as_mut());
            let frames = samples.len() as u64 / 2;
            let amplitude = amplitude_440(&samples, 48_000);
            println!(
                "{name}: {frames} frames, length according to the file {:?}, Amplitude {amplitude:.4} (ffmpeg {level:.4})",
                decoder.frames()
            );
            assert!((amplitude - level).abs() < 0.0006, "{name}: {amplitude}");
            // Lossy encoders pad the start; the length may differ by up to
            // two encoder frames from the 24 000 of the source.
            assert!(frames.abs_diff(24_000) <= 2 * 2048, "{name}: {frames}");
            if let Some(length) = decoder.frames() {
                assert!(length.abs_diff(frames) <= 2 * 2048, "{name}: {length}");
            }
        }
        let opus = decode_all(open(&fixture("sine.opus")).unwrap().as_mut());
        assert_eq!(
            opus.len(),
            2 * 24_000,
            "Opus ends at the last granule position"
        );
        let flac = decode_all(open(&fixture("sine.flac")).unwrap().as_mut());
        assert_eq!(flac, reference, "FLAC is lossless");
    }

    #[test]
    fn seeking_continues_at_the_same_sample() {
        start_for_tests();
        for name in ["sine.wav", "sine.flac", "sine.ogg", "sine.opus"] {
            let all = decode_all(open(&fixture(name)).unwrap().as_mut());
            let mut decoder = open(&fixture(name)).unwrap();
            decoder.seek(10_000).unwrap();
            let rest = decode_all(decoder.as_mut());
            assert_eq!(rest.as_slice(), &all[20_000..], "{name}");
            decoder.seek(1_000_000).unwrap();
            assert!(decode_all(decoder.as_mut()).is_empty(), "{name}");
            decoder.seek(0).unwrap();
            assert_eq!(decode_all(decoder.as_mut()), all, "{name}");
        }
    }

    #[test]
    fn system_decoder_seeks_to_the_requested_frame() {
        start_for_tests();
        for name in ["sine.mp3", "sine.m4a"] {
            let all = decode_all(open(&fixture(name)).unwrap().as_mut());
            let mut decoder = open(&fixture(name)).unwrap();
            decoder.seek(10_000).unwrap();
            let rest = decode_all(decoder.as_mut());
            // Media Foundation seeks to a packet before the target and the decoder drops
            // samples up to the requested frame; AudioToolbox seeks to the frame itself.
            let expected = all.len() - 20_000;
            println!(
                "{name}: {} instead of {expected} samples after the seek",
                rest.len()
            );
            assert!(rest.len().abs_diff(expected) <= 2 * 2 * 2048, "{name}");
            decoder.seek(0).unwrap();
            assert_eq!(decode_all(decoder.as_mut()).len(), all.len(), "{name}");
        }
    }

    #[test]
    fn unknown_and_broken_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("a.txt");
        std::fs::write(&text, b"x").unwrap();
        assert!(open(&text).is_err());
        for name in ["a.wav", "a.flac", "a.ogg", "a.opus"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"not audio").unwrap();
            assert!(open(&path).is_err(), "{name}");
        }
        assert!(open(&dir.path().join("missing.wav")).is_err());
    }

    #[test]
    fn discard_drops_whole_frames_only() {
        let mut block = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let mut skip = 2;
        discard(&mut block, 2, &mut skip);
        assert_eq!(block, [5.0, 6.0]);
        assert_eq!(skip, 0);
        let mut block = vec![1.0, 2.0];
        let mut skip = 5;
        discard(&mut block, 2, &mut skip);
        assert_eq!(block, [0.0f32; 0]);
        assert_eq!(skip, 4);
    }
}
