//! Encoders of the conversion page in the macOS build: MP3 through LAME (macOS has no MP3
//! encoder; AudioToolbox only decodes MP3, tested 23-12-2026) and AAC/M4A through the
//! AudioToolbox encoder (`ExtAudioFile`). Both outputs are read back through `ExtAudioFile`.
//! Constants and layouts follow the macOS SDK headers `ExtendedAudioFile.h`,
//! `AudioConverter.h`, `AudioFile.h` and `CoreAudioBaseTypes.h`.

#![allow(unsafe_code, reason = "AudioToolbox and Core Foundation calls")]

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use super::{invalid, Samples, Sink, SourceInfo};
use crate::macos::audio_toolbox::{
    check, float_format, AudioBuffer, AudioBufferList, CfUrlRef, ExtAudioFileRef, ExtFile,
    StreamDescription, Url, PROPERTY_CLIENT_DATA_FORMAT, PROPERTY_FILE_DATA_FORMAT,
};
use crate::macos::core_audio::{code, OsStatus};
use crate::{tr, trf};

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn ExtAudioFileCreateWithURL(
        url: CfUrlRef,
        file_type: u32,
        stream: *const StreamDescription,
        channel_layout: *const c_void,
        flags: u32,
        file: *mut ExtAudioFileRef,
    ) -> OsStatus;
    fn ExtAudioFileWrite(
        file: ExtAudioFileRef,
        frames: u32,
        data: *const AudioBufferList,
    ) -> OsStatus;
    fn AudioConverterSetProperty(
        converter: *mut c_void,
        property: u32,
        size: u32,
        data: *const c_void,
    ) -> OsStatus;
}

const FILE_TYPE_M4A: u32 = code(*b"m4af");
const FORMAT_AAC: u32 = code(*b"aac ");
const PROPERTY_AUDIO_CONVERTER: u32 = code(*b"acnv");
const PROPERTY_CONVERTER_CONFIG: u32 = code(*b"accf");
const CONVERTER_ENCODE_BIT_RATE: u32 = code(*b"brat");
/// `kAudioCodecPropertyBitRateControlMode` (`AudioCodec.h`); the converter passes it to the
/// encoder.
const CODEC_BIT_RATE_CONTROL_MODE: u32 = code(*b"acbf");
/// `kAudioCodecBitRateControlMode_Constant`.
const BIT_RATE_CONSTANT: u32 = 0;

/// Bit rate of the AAC output, constant as on Windows (192 kbit/s). Without the constant mode
/// the encoder distributes the bits variably and stayed at 148.5 kbit/s on a 2 s test signal
/// (23-12-2026).
const AAC_BIT_RATE: u32 = 192_000;
/// Frames per read block when reading back.
const READ_FRAMES: u32 = 4096;

/// AAC in an M4A file through the `AudioToolbox` encoder.
pub(super) struct AacSink {
    file: ExtFile,
    path: PathBuf,
    channels: u16,
    pcm: Vec<f32>,
}

impl AacSink {
    pub(super) fn new(path: &Path, info: &SourceInfo) -> io::Result<Self> {
        let url = Url::new(path)?;
        let file_format = StreamDescription {
            sample_rate: f64::from(info.rate),
            format_id: FORMAT_AAC,
            channels_per_frame: u32::from(info.channels),
            ..StreamDescription::default()
        };
        let mut file = std::ptr::null_mut();
        // SAFETY: All pointers are valid during the call; without `kAudioFileFlags_EraseFile`
        // an existing file is never replaced.
        let status = unsafe {
            ExtAudioFileCreateWithURL(
                url.0,
                FILE_TYPE_M4A,
                &raw const file_format,
                std::ptr::null(),
                0,
                &raw mut file,
            )
        };
        if status != 0 {
            return Err(io::Error::other(trf!(
                "Der AAC-Encoder von macOS nimmt {} Hz mit {} Kanälen nicht an (OSStatus {status})",
                "The macOS AAC encoder does not accept {} Hz with {} channels (OSStatus {status})",
                info.rate,
                info.channels
            )));
        }
        let file = ExtFile(file);
        file.set(
            "ExtAudioFile client format",
            PROPERTY_CLIENT_DATA_FORMAT,
            &float_format(info.rate, info.channels),
        )?;
        let converter: *mut c_void = file.get(
            "ExtAudioFile converter",
            PROPERTY_AUDIO_CONVERTER,
            std::ptr::null_mut(),
        )?;
        for (step, property, value) in [
            (
                "AAC bit rate mode",
                CODEC_BIT_RATE_CONTROL_MODE,
                BIT_RATE_CONSTANT,
            ),
            ("AAC bit rate", CONVERTER_ENCODE_BIT_RATE, AAC_BIT_RATE),
        ] {
            // SAFETY: The converter belongs to `file` and lives as long as it; both properties
            // take a `UInt32`.
            check(step, unsafe {
                AudioConverterSetProperty(converter, property, 4, (&raw const value).cast())
            })?;
        }
        // `ExtendedAudioFile.h`: after changing the converter, a NULL configuration makes the
        // file take over the converter's output format.
        let config: *const c_void = std::ptr::null();
        file.set(
            "ExtAudioFile converter config",
            PROPERTY_CONVERTER_CONFIG,
            &config,
        )?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
            channels: info.channels,
            pcm: Vec::new(),
        })
    }
}

impl Sink for AacSink {
    fn write(&mut self, samples: &Samples) -> io::Result<()> {
        samples.to_f32(&mut self.pcm);
        let frames = u32::try_from(self.pcm.len() / usize::from(self.channels))
            .map_err(|_| invalid(tr!("Block zu groß", "Block too large")))?;
        let bytes = u32::try_from(self.pcm.len() * 4)
            .map_err(|_| invalid(tr!("Block zu groß", "Block too large")))?;
        let list = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: u32::from(self.channels),
                data_byte_size: bytes,
                data: self.pcm.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: The buffer holds `frames` interleaved frames in the client format.
        check("ExtAudioFileWrite", unsafe {
            ExtAudioFileWrite(self.file.0, frames, &raw const list)
        })
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        self.file.close()?;
        move_moov_to_end(&self.path)
    }
}

fn unsupported_layout() -> io::Error {
    invalid(tr!(
        "Unerwarteter Aufbau der M4A-Datei von macOS",
        "Unexpected layout of the macOS M4A file"
    ))
}

/// The `AudioToolbox` encoder writes `ftyp`, `moov`, `free`, `mdat` (measured 23-12-2026). The
/// tags are added to `moov` as on Windows, where it is the last box (`audio_tags::
/// append_to_mp4`). So the media data moves in place right behind `ftyp`, `free` is dropped,
/// `moov` follows at the end, and the positions in `stco`/`co64` move with the data.
fn move_moov_to_end(path: &Path) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.seek(SeekFrom::End(0))?;
    let mut boxes: Vec<([u8; 4], u64, u64)> = Vec::new();
    let mut at = 0u64;
    while at < length {
        let mut head = [0u8; 8];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut head)?;
        let [a, b, c, d, kind @ ..] = head;
        let size = u64::from(u32::from_be_bytes([a, b, c, d]));
        if size < 8 || at + size > length {
            return Err(unsupported_layout());
        }
        boxes.push((kind, at, size));
        at += size;
    }
    let kinds: Vec<&[u8; 4]> = boxes.iter().map(|(kind, ..)| kind).collect();
    if kinds.last() == Some(&b"moov") {
        return Ok(());
    }
    let layout_ok = kinds.len() >= 3
        && kinds.first() == Some(&b"ftyp")
        && kinds.get(1) == Some(&b"moov")
        && kinds.last() == Some(&b"mdat")
        && kinds
            .get(2..kinds.len() - 1)
            .is_some_and(|middle| middle.iter().all(|kind| *kind == b"free"));
    let (
        Some(&(_, _, ftyp_size)),
        Some(&(_, moov_start, moov_size)),
        Some(&(_, mdat_start, mdat_size)),
    ) = (boxes.first(), boxes.get(1), boxes.last())
    else {
        return Err(unsupported_layout());
    };
    if !layout_ok {
        return Err(unsupported_layout());
    }
    let mut body = vec![0u8; usize::try_from(moov_size - 8).map_err(|_| unsupported_layout())?];
    file.seek(SeekFrom::Start(moov_start + 8))?;
    file.read_exact(&mut body)?;
    let delta = i64::try_from(ftyp_size).map_err(|_| unsupported_layout())?
        - i64::try_from(mdat_start).map_err(|_| unsupported_layout())?;
    let body = crate::tag_editor::mp4::shift_all_chunk_offsets(&body, delta)?;
    // The target lies before the source, so copying forward never overwrites unread data.
    let mut buffer = vec![0u8; 1 << 20];
    let (mut read_at, mut write_at) = (mdat_start, ftyp_size);
    let mut remaining = mdat_size;
    while remaining > 0 {
        let chunk = buffer
            .get_mut(..usize::try_from(remaining.min(1 << 20)).unwrap_or(1 << 20))
            .ok_or_else(unsupported_layout)?;
        file.seek(SeekFrom::Start(read_at))?;
        file.read_exact(chunk)?;
        file.seek(SeekFrom::Start(write_at))?;
        file.write_all(chunk)?;
        let moved = chunk.len() as u64;
        read_at += moved;
        write_at += moved;
        remaining -= moved;
    }
    let moov_len = u32::try_from(body.len() + 8).map_err(|_| unsupported_layout())?;
    file.seek(SeekFrom::Start(write_at))?;
    file.write_all(&moov_len.to_be_bytes())?;
    file.write_all(b"moov")?;
    file.write_all(&body)?;
    file.set_len(write_at + u64::from(moov_len))?;
    file.sync_all()
}

/// MP3 through LAME at 320 kbit/s CBR, with the LAME info frame for gapless decoders.
pub(super) struct Mp3Sink {
    encoder: mp3lame_encoder::Encoder,
    writer: BufWriter<File>,
    channels: u16,
    pcm: Vec<i16>,
    out: Vec<u8>,
}

fn lame_error(error: impl std::fmt::Display) -> io::Error {
    invalid(trf!("LAME: {error}", "LAME: {error}"))
}

impl Mp3Sink {
    pub(super) fn new(file: File, info: &SourceInfo) -> io::Result<Self> {
        use mp3lame_encoder::{Bitrate, Builder, Mode, Quality};
        // MPEG-1 Layer III, the only one with 320 kbit/s.
        if ![32_000, 44_100, 48_000].contains(&info.rate) {
            return Err(invalid(trf!(
                "MP3 braucht 32000, 44100 oder 48000 Hz; die Quelle hat {} Hz",
                "MP3 needs 32000, 44100 or 48000 Hz; the source has {} Hz",
                info.rate
            )));
        }
        let channels = u8::try_from(info.channels)
            .map_err(|_| invalid(tr!("Zu viele Kanäle", "Too many channels")))?;
        let mut builder = Builder::new()
            .ok_or_else(|| invalid(tr!("LAME nicht verfügbar", "LAME not available")))?;
        builder.set_num_channels(channels).map_err(lame_error)?;
        builder.set_sample_rate(info.rate).map_err(lame_error)?;
        builder
            .set_output_sample_rate(std::num::NonZeroU32::new(info.rate))
            .map_err(lame_error)?;
        builder.set_brate(Bitrate::Kbps320).map_err(lame_error)?;
        builder
            .set_mode(if channels == 1 {
                Mode::Mono
            } else {
                Mode::JointStereo
            })
            .map_err(lame_error)?;
        builder.set_quality(Quality::NearBest).map_err(lame_error)?;
        // Reserves the first frame for the info frame written in `finish`.
        builder.set_to_write_vbr_tag(true).map_err(lame_error)?;
        let encoder = builder.build().map_err(lame_error)?;
        Ok(Self {
            encoder,
            writer: BufWriter::new(file),
            channels: info.channels,
            pcm: Vec::new(),
            out: Vec::new(),
        })
    }
}

impl Sink for Mp3Sink {
    fn write(&mut self, samples: &Samples) -> io::Result<()> {
        use mp3lame_encoder::{InterleavedPcm, MonoPcm};
        samples.to_i16(&mut self.pcm);
        self.out.clear();
        self.out
            .reserve(mp3lame_encoder::max_required_buffer_size(self.pcm.len()));
        if self.channels == 1 {
            self.encoder
                .encode_to_vec(MonoPcm(self.pcm.as_slice()), &mut self.out)
        } else {
            self.encoder
                .encode_to_vec(InterleavedPcm(self.pcm.as_slice()), &mut self.out)
        }
        .map_err(lame_error)?;
        self.writer.write_all(&self.out)
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.out.clear();
        self.out.reserve(7200);
        self.encoder
            .flush_to_vec::<mp3lame_encoder::FlushGap>(&mut self.out)
            .map_err(lame_error)?;
        self.writer.write_all(&self.out)?;
        // The info frame (encoder delay, padding, length) replaces the frame reserved at the
        // start; the ID3 tag is put in front only afterwards.
        let mut tag = Vec::with_capacity(self.encoder.lame_tag_size());
        let mut file = self
            .writer
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        if let Some(written) = self.encoder.lame_tag_encode(tag.spare_capacity_mut()) {
            // SAFETY: LAME wrote `written` bytes into the spare capacity.
            unsafe { tag.set_len(written.get()) };
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&tag)?;
        } else {
            return Err(invalid(tr!(
                "LAME lieferte keinen Info-Frame",
                "LAME delivered no info frame"
            )));
        }
        file.flush()?;
        file.sync_all()
    }
}

/// Reads back an MP3 or M4A file and returns frame count and peak value.
pub(super) fn decode(path: &Path, info: &SourceInfo) -> io::Result<(u64, f32)> {
    let file = ExtFile::open(path)?;
    let format = file.get(
        "ExtAudioFile file format",
        PROPERTY_FILE_DATA_FORMAT,
        StreamDescription::default(),
    )?;
    // Core Audio states the rate as a float; a whole number is compared with half a hertz.
    if (format.sample_rate - f64::from(info.rate)).abs() > 0.5
        || format.channels_per_frame != u32::from(info.channels)
    {
        return Err(invalid(tr!(
            "Ausgabe hat ein anderes Format als die Quelle",
            "Output has a different format than the source"
        )));
    }
    file.set(
        "ExtAudioFile client format",
        PROPERTY_CLIENT_DATA_FORMAT,
        &float_format(info.rate, info.channels),
    )?;
    let channels = usize::from(info.channels);
    let mut pcm = vec![0f32; READ_FRAMES as usize * channels];
    let mut frames_total = 0u64;
    let mut peak = 0f32;
    loop {
        let frames = file.read(&mut pcm, info.channels)?;
        if frames == 0 {
            break;
        }
        let read = pcm.get(..frames as usize * channels).unwrap_or(&pcm);
        peak = read.iter().fold(peak, |peak, value| peak.max(value.abs()));
        frames_total += u64::from(frames);
    }
    file.close()?;
    Ok((frames_total, peak))
}
