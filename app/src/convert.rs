//! Conversion of existing WAV and FLAC recordings into other formats.
//!
//! Each file is first written under an intermediate name in the same folder, then read back
//! and checked, and only then published under its final name. Existing files are never
//! overwritten. The original is preserved until the user explicitly deletes it after the
//! conversion.

#![cfg_attr(
    target_os = "windows",
    allow(unsafe_code, reason = "Media Foundation calls for MP3 and AAC")
)]

use crate::{app_log, audio_tags, flac, history_store, numeric};
use crate::{tr, trf};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    num::{NonZeroU32, NonZeroU8},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
};
#[cfg(target_os = "windows")]
use windows::{
    core::HSTRING,
    Win32::{
        Media::MediaFoundation::{
            IMFMediaType, IMFSinkWriter, MFAudioFormat_AAC, MFAudioFormat_MP3, MFAudioFormat_PCM,
            MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
            MFCreateSourceReaderFromURL, MFMediaType_Audio, MFShutdown, MFStartup, MFSTARTUP_FULL,
            MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
            MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
            MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_ENDOFSTREAM,
            MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_VERSION,
        },
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
    },
};

/// MP3 through LAME and AAC through AudioToolbox; the macOS build has no Media Foundation.
#[cfg(target_os = "macos")]
#[path = "macos/convert_encoders.rs"]
mod mac_encoders;

/// Frames per read and write block.
const CHUNK_FRAMES: usize = 4800;
/// Prefix of the intermediate files; they do not appear in the file list.
const TEMP_PREFIX: &str = "~converting-";
/// Prefix that earlier versions gave the intermediate files; left-over files stay hidden.
const LEGACY_TEMP_PREFIX: &str = "~konvertierung-";
static NEXT_TEMP: AtomicU32 = AtomicU32::new(0);

/// Target format of a conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Mp3,
    M4a,
    Opus,
    Vorbis,
    Flac,
    Wav,
}

impl Target {
    /// All target formats in the order of the selection list.
    pub const ALL: [Self; 6] = [
        Self::Mp3,
        Self::M4a,
        Self::Opus,
        Self::Vorbis,
        Self::Flac,
        Self::Wav,
    ];

    /// Display name with bitrate or quality level.
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3 (320 kbit/s)",
            Self::M4a => "AAC/M4A (192 kbit/s)",
            Self::Opus => "Opus (160 kbit/s)",
            Self::Vorbis => tr!("Ogg Vorbis (Qualität 6)", "Ogg Vorbis (quality 6)"),
            Self::Flac => tr!("FLAC (verlustfrei)", "FLAC (lossless)"),
            Self::Wav => tr!("WAV (unkomprimiert)", "WAV (uncompressed)"),
        }
    }

    /// File extension without point.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Opus => "opus",
            Self::Vorbis => "ogg",
            Self::Flac => "flac",
            Self::Wav => "wav",
        }
    }

    /// The container in which the output bears its particulars.
    fn container(self) -> audio_tags::Container {
        match self {
            Self::Mp3 => audio_tags::Container::Mp3,
            Self::M4a => audio_tags::Container::Mp4,
            Self::Opus | Self::Vorbis => audio_tags::Container::Ogg,
            Self::Flac => audio_tags::Container::Flac,
            Self::Wav => audio_tags::Container::Wav,
        }
    }
}

/// A block of nested samples from the source.
enum Samples<'a> {
    Int { data: &'a [i32], bits: u16 },
    Float(&'a [f32]),
}

impl Samples<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Int { data, .. } => data.len(),
            Self::Float(data) => data.len(),
        }
    }

    fn to_f32(&self, out: &mut Vec<f32>) {
        out.clear();
        match self {
            Self::Int { data, bits } => {
                let scale = 1.0 / numeric::f32_from_f64(numeric::f64_from_u64(1u64 << (bits - 1)));
                out.extend(
                    data.iter()
                        .map(|value| numeric::f32_from_i32(*value) * scale),
                );
            }
            Self::Float(data) => out.extend_from_slice(data),
        }
    }

    fn to_i16(&self, out: &mut Vec<i16>) {
        out.clear();
        match self {
            // 16-bit data is in the value range of i16; `saturating_i16` therefore does not
            // change it.
            Self::Int { data, bits: 16 } => out.extend(
                data.iter()
                    .map(|value| numeric::saturating_i16(f64::from(*value))),
            ),
            Self::Int { data, bits } => {
                let scale = 32767.0 / numeric::f64_from_u64(1u64 << (bits - 1));
                out.extend(
                    data.iter()
                        .map(|value| numeric::saturating_i16((f64::from(*value) * scale).round())),
                );
            }
            Self::Float(data) => out.extend(data.iter().map(|value| {
                numeric::saturating_i16(f64::from((value.clamp(-1.0, 1.0) * 32767.0).round()))
            })),
        }
    }

    fn peak(&self) -> f32 {
        let mut values = Vec::new();
        self.to_f32(&mut values);
        values.iter().fold(0.0, |peak, value| peak.max(value.abs()))
    }
}

#[derive(Clone, Copy, Debug)]
struct SourceInfo {
    rate: u32,
    channels: u16,
    frames: u64,
    bits: u16,
    float: bool,
    flac: bool,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn is_flac(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
}

fn source_info(path: &Path) -> io::Result<SourceInfo> {
    let info = if is_flac(path) {
        let reader = claxon::FlacReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let stream = reader.streaminfo();
        SourceInfo {
            rate: stream.sample_rate,
            channels: u16::try_from(stream.channels).map_err(|_| {
                invalid(tr!(
                    "FLAC-Datei mit zu vielen Kanälen",
                    "FLAC file with too many channels"
                ))
            })?,
            frames: stream.samples.ok_or_else(|| {
                invalid(tr!(
                    "FLAC-Datei ohne Längenangabe",
                    "FLAC file without length"
                ))
            })?,
            bits: u16::try_from(stream.bits_per_sample).map_err(|_| {
                invalid(tr!(
                    "FLAC-Datei mit ungültiger Bittiefe",
                    "FLAC file with invalid bit depth"
                ))
            })?,
            float: false,
            flac: true,
        }
    } else {
        let reader = hound::WavReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let spec = reader.spec();
        SourceInfo {
            rate: spec.sample_rate,
            channels: spec.channels,
            frames: u64::from(reader.duration()),
            bits: spec.bits_per_sample,
            float: spec.sample_format == hound::SampleFormat::Float,
            flac: false,
        }
    };
    if info.rate == 0 || info.frames == 0 || !(1..=2).contains(&info.channels) {
        return Err(invalid(tr!(
            "Nur nichtleere Mono- oder Stereoaufnahmen werden umgewandelt",
            "Only non-empty mono or stereo recordings are converted"
        )));
    }
    if !info.float && !(8..=32).contains(&info.bits) {
        return Err(invalid(tr!(
            "Nicht unterstützte Bittiefe",
            "Unsupported bit depth"
        )));
    }
    Ok(info)
}

/// Read the source block by block and pass each block to `block`.
fn read_source(
    path: &Path,
    info: &SourceInfo,
    mut block: impl FnMut(Samples) -> io::Result<()>,
) -> io::Result<()> {
    let channels = usize::from(info.channels);
    if info.flac {
        let mut reader =
            claxon::FlacReader::open(path).map_err(|error| invalid(error.to_string()))?;
        let mut frames = reader.blocks();
        let mut buffer = Vec::new();
        let mut interleaved = Vec::new();
        while let Some(frame) = frames
            .read_next_or_eof(buffer)
            .map_err(|error| invalid(error.to_string()))?
        {
            interleaved.clear();
            for index in 0..frame.duration() {
                for channel in 0..frame.channels() {
                    interleaved.push(frame.sample(channel, index));
                }
            }
            buffer = frame.into_buffer();
            block(Samples::Int {
                data: &interleaved,
                bits: info.bits,
            })?;
        }
        return Ok(());
    }
    let mut reader = hound::WavReader::open(path).map_err(|error| invalid(error.to_string()))?;
    let wanted = CHUNK_FRAMES * channels;
    if info.float {
        let mut data = Vec::with_capacity(wanted);
        loop {
            data.clear();
            for sample in reader.samples::<f32>().take(wanted) {
                data.push(sample.map_err(|error| invalid(error.to_string()))?);
            }
            if data.is_empty() {
                return Ok(());
            }
            block(Samples::Float(&data))?;
        }
    }
    let mut data = Vec::with_capacity(wanted);
    loop {
        data.clear();
        for sample in reader.samples::<i32>().take(wanted) {
            data.push(sample.map_err(|error| invalid(error.to_string()))?);
        }
        if data.is_empty() {
            return Ok(());
        }
        block(Samples::Int {
            data: &data,
            bits: info.bits,
        })?;
    }
}

// Output

trait Sink {
    fn write(&mut self, samples: &Samples) -> io::Result<()>;
    fn finish(self: Box<Self>) -> io::Result<()>;
}

struct WavSink(hound::WavWriter<BufWriter<File>>);

impl Sink for WavSink {
    fn write(&mut self, samples: &Samples) -> io::Result<()> {
        let Samples::Int { data, .. } = samples else {
            return Err(invalid(tr!(
                "WAV-Ausgabe nur aus Ganzzahl-Quellen",
                "WAV output only from integer sources"
            )));
        };
        for value in *data {
            self.0
                .write_sample(*value)
                .map_err(|error| invalid(error.to_string()))?;
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        self.0
            .finalize()
            .map_err(|error| invalid(error.to_string()))
    }
}

#[cfg(target_os = "windows")]
/// MP3 and AAC via the encoders included in Windows.
struct MediaFoundationSink {
    writer: IMFSinkWriter,
    stream: u32,
    rate: u32,
    channels: usize,
    written: u64,
    pcm: Vec<i16>,
}

#[cfg(target_os = "windows")]
impl MediaFoundationSink {
    fn new(path: &Path, target: Target, info: &SourceInfo) -> io::Result<Self> {
        let (subtype, bytes_per_second) = match target {
            Target::Mp3 => (MFAudioFormat_MP3, 40_000),
            Target::M4a => (MFAudioFormat_AAC, 24_000),
            _ => return Err(invalid(tr!("Kein Windows-Format", "Not a Windows format"))),
        };
        // SAFETY: All calls go to Media Foundation objects generated here; the thread is
        // initialized for COM.
        let url = media_foundation_url(path)?;
        unsafe {
            let writer = MFCreateSinkWriterFromURL(&url, None, None).map_err(io::Error::other)?;
            let output = MFCreateMediaType().map_err(io::Error::other)?;
            output
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(io::Error::other)?;
            output
                .SetGUID(&MF_MT_SUBTYPE, &raw const subtype)
                .map_err(io::Error::other)?;
            output
                .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, info.rate)
                .map_err(io::Error::other)?;
            output
                .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(info.channels))
                .map_err(io::Error::other)?;
            output
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)
                .map_err(io::Error::other)?;
            if target == Target::M4a {
                output
                    .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                    .map_err(io::Error::other)?;
                output
                    .SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
                    .map_err(io::Error::other)?;
            }
            let stream = writer.AddStream(&output).map_err(|error| {
                io::Error::other(trf!(
                    "Der Windows-Encoder nimmt {} Hz mit {} Kanälen nicht an: {error}",
                    "The Windows encoder does not accept {} Hz with {} channels: {error}",
                    info.rate,
                    info.channels
                ))
            })?;
            let input = pcm_type(info.rate, info.channels).map_err(io::Error::other)?;
            writer
                .SetInputMediaType(stream, &input, None)
                .map_err(|error| {
                    io::Error::other(trf!(
                        "Der Windows-Encoder nimmt {} Hz mit {} Kanälen nicht an: {error}",
                        "The Windows encoder does not accept {} Hz with {} channels: {error}",
                        info.rate,
                        info.channels
                    ))
                })?;
            writer.BeginWriting().map_err(io::Error::other)?;
            Ok(Self {
                writer,
                stream,
                rate: info.rate,
                channels: usize::from(info.channels),
                written: 0,
                pcm: Vec::new(),
            })
        }
    }
}

#[cfg(target_os = "windows")]
/// 16-bit PCM as the input of the Windows encoders.
///
/// # Safety
///
/// Media Foundation must be started on the calling thread.
unsafe fn pcm_type(rate: u32, channels: u16) -> windows::core::Result<IMFMediaType> {
    let align = u32::from(channels) * 2;
    // SAFETY: The caller must initialize Media Foundation. This call owns the media type
    // exclusively.
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        media.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(channels))?;
        media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        media.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, align)?;
        media.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, align * rate)?;
        Ok(media)
    }
}

#[cfg(target_os = "windows")]
impl Sink for MediaFoundationSink {
    fn write(&mut self, samples: &Samples) -> io::Result<()> {
        samples.to_i16(&mut self.pcm);
        let frames = (self.pcm.len() / self.channels) as u64;
        let bytes = u32::try_from(self.pcm.len() * 2)
            .map_err(|_| invalid(tr!("Block zu groß", "Block too large")))?;
        // SAFETY: The buffer holds exactly `bytes` bytes. Writes occur only between Lock and
        // Unlock.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes).map_err(io::Error::other)?;
            let mut data = std::ptr::null_mut();
            buffer
                .Lock(&raw mut data, None, None)
                .map_err(io::Error::other)?;
            std::ptr::copy_nonoverlapping(self.pcm.as_ptr().cast::<u8>(), data, bytes as usize);
            buffer.Unlock().map_err(io::Error::other)?;
            buffer.SetCurrentLength(bytes).map_err(io::Error::other)?;
            let sample = MFCreateSample().map_err(io::Error::other)?;
            sample.AddBuffer(&buffer).map_err(io::Error::other)?;
            let time = |frames: u64| {
                i64::try_from(frames * 10_000_000 / u64::from(self.rate)).unwrap_or(i64::MAX)
            };
            sample
                .SetSampleTime(time(self.written))
                .map_err(io::Error::other)?;
            sample
                .SetSampleDuration(time(self.written + frames) - time(self.written))
                .map_err(io::Error::other)?;
            self.writer
                .WriteSample(self.stream, &sample)
                .map_err(io::Error::other)?;
        }
        self.written += frames;
        Ok(())
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        // SAFETY: Finalize the writer created here.
        unsafe { self.writer.Finalize().map_err(io::Error::other) }
    }
}

struct VorbisSink {
    encoder: vorbis_rs::VorbisEncoder<BufWriter<File>>,
    channels: usize,
    interleaved: Vec<f32>,
    planar: Vec<Vec<f32>>,
}

impl VorbisSink {
    fn new(
        file: File,
        info: &SourceInfo,
        serial: i32,
        tags: &audio_tags::Tags,
    ) -> io::Result<Self> {
        let rate = NonZeroU32::new(info.rate)
            .ok_or_else(|| invalid(tr!("Abtastrate 0", "Sample rate 0")))?;
        let channels = u8::try_from(info.channels)
            .ok()
            .and_then(NonZeroU8::new)
            .ok_or_else(|| invalid(tr!("Keine oder zu viele Kanäle", "No or too many channels")))?;
        let mut builder = vorbis_rs::VorbisEncoderBuilder::new_with_serial(
            rate,
            channels,
            BufWriter::new(file),
            serial,
        );
        builder.bitrate_management_strategy(
            vorbis_rs::VorbisBitrateManagementStrategy::QualityVbr {
                target_quality: 0.6,
            },
        );
        builder
            .comment_tags(audio_tags::vorbis_comments(tags, true)?)
            .map_err(|error| invalid(error.to_string()))?;
        let encoder = builder
            .build()
            .map_err(|error| invalid(error.to_string()))?;
        Ok(Self {
            encoder,
            channels: usize::from(info.channels),
            interleaved: Vec::new(),
            planar: vec![Vec::new(); usize::from(info.channels)],
        })
    }
}

impl Sink for VorbisSink {
    fn write(&mut self, samples: &Samples) -> io::Result<()> {
        samples.to_f32(&mut self.interleaved);
        for (channel, plane) in self.planar.iter_mut().enumerate() {
            plane.clear();
            plane.extend(self.interleaved.iter().skip(channel).step_by(self.channels));
        }
        self.encoder
            .encode_audio_block(&self.planar)
            .map_err(|error| invalid(error.to_string()))
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        let mut writer = self
            .encoder
            .finish()
            .map_err(|error| invalid(error.to_string()))?;
        writer.flush()
    }
}

/// Ogg Opus according to RFC 7845. Opus works here only with 48 kHz.
struct OpusSink {
    encoder: opus::Encoder,
    writer: ogg::PacketWriter<'static, BufWriter<File>>,
    serial: u32,
    channels: usize,
    pre_skip: u64,
    /// Frames handed over to the encoder, including lead.
    encoded: u64,
    pending: Vec<f32>,
    /// Last encoded packet; it is not written until it is determined whether it is the last.
    held: Option<Vec<u8>>,
    packet: Vec<u8>,
    interleaved: Vec<f32>,
    total: u64,
}

const OPUS_FRAME: usize = 960;

impl OpusSink {
    fn new(
        file: File,
        info: &SourceInfo,
        serial: u32,
        tags: &audio_tags::Tags,
    ) -> io::Result<Self> {
        if info.rate != 48_000 {
            return Err(invalid(trf!(
                "Opus braucht 48000 Hz; die Quelle hat {} Hz",
                "Opus needs 48000 Hz; the source has {} Hz",
                info.rate
            )));
        }
        let channels = match info.channels {
            1 => opus::Channels::Mono,
            _ => opus::Channels::Stereo,
        };
        let opus_error = |error: opus::Error| invalid(error.to_string());
        let mut encoder =
            opus::Encoder::new(48_000, channels, opus::Application::Audio).map_err(opus_error)?;
        encoder
            .set_bitrate(opus::Bitrate::Bits(160_000))
            .map_err(opus_error)?;
        let pre_skip = u16::try_from(encoder.get_lookahead().map_err(opus_error)?)
            .map_err(|_| invalid(tr!("Unerwarteter Opus-Vorlauf", "Unexpected Opus pre-skip")))?;
        let mut writer = ogg::PacketWriter::new(BufWriter::new(file));
        let mut head = b"OpusHead".to_vec();
        head.push(1);
        head.push(u8::try_from(info.channels).map_err(|_| {
            invalid(tr!(
                "Zu viele Kanäle für Opus",
                "Too many channels for Opus"
            ))
        })?);
        head.extend(pre_skip.to_le_bytes());
        head.extend(48_000u32.to_le_bytes());
        head.extend(0i16.to_le_bytes());
        head.push(0);
        writer.write_packet(head, serial, ogg::PacketWriteEndInfo::EndPage, 0)?;
        let tags = audio_tags::opus_tags_packet(tags)?;
        writer.write_packet(tags, serial, ogg::PacketWriteEndInfo::EndPage, 0)?;
        Ok(Self {
            encoder,
            writer,
            serial,
            channels: usize::from(info.channels),
            pre_skip: u64::from(pre_skip),
            encoded: 0,
            pending: Vec::new(),
            held: None,
            packet: vec![0; 4000],
            interleaved: Vec::new(),
            total: 0,
        })
    }

    fn encode_frame(&mut self) -> io::Result<()> {
        let samples = OPUS_FRAME * self.channels;
        let frame = self
            .pending
            .get(..samples)
            .ok_or_else(|| invalid(tr!("Opus-Frame unvollständig", "Opus frame incomplete")))?;
        let length = self
            .encoder
            .encode_float(frame, &mut self.packet)
            .map_err(|error| invalid(error.to_string()))?;
        let packet = self
            .packet
            .get(..length)
            .ok_or_else(|| {
                invalid(tr!(
                    "Opus-Paket länger als der Puffer",
                    "Opus packet longer than the buffer"
                ))
            })?
            .to_vec();
        self.pending.drain(..samples);
        if let Some(previous) = self.held.take() {
            self.writer.write_packet(
                previous,
                self.serial,
                ogg::PacketWriteEndInfo::NormalPacket,
                self.encoded,
            )?;
        }
        self.encoded += OPUS_FRAME as u64;
        self.held = Some(packet);
        Ok(())
    }
}

impl Sink for OpusSink {
    fn write(&mut self, samples: &Samples) -> io::Result<()> {
        samples.to_f32(&mut self.interleaved);
        self.total += (self.interleaved.len() / self.channels) as u64;
        self.pending.extend_from_slice(&self.interleaved);
        while self.pending.len() >= OPUS_FRAME * self.channels {
            self.encode_frame()?;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        // Fill with silence until the lead is also output.
        let end = self.total + self.pre_skip;
        let frame = OPUS_FRAME * self.channels;
        while self.encoded < end || !self.pending.is_empty() {
            if self.pending.len() < frame {
                self.pending.resize(frame, 0.0);
            }
            self.encode_frame()?;
        }
        if let Some(last) = self.held.take() {
            // The granules on the last side shorten the filling again.
            self.writer
                .write_packet(last, self.serial, ogg::PacketWriteEndInfo::EndStream, end)?;
        }
        self.writer.inner_mut().flush()
    }
}

// ------------------------------------------------------------------------------------------------------------------

/// Read back a generated lossy file and deliver frame number and peak value.
fn decode_lossy(path: &Path, target: Target, info: &SourceInfo) -> io::Result<(u64, f32)> {
    match target {
        #[cfg(target_os = "windows")]
        Target::Mp3 | Target::M4a => decode_media_foundation(path, info),
        #[cfg(target_os = "macos")]
        Target::Mp3 | Target::M4a => mac_encoders::decode(path, info),
        Target::Vorbis => {
            let mut decoder = vorbis_rs::VorbisDecoder::new(BufReader::new(File::open(path)?))
                .map_err(|error| invalid(error.to_string()))?;
            if decoder.sampling_frequency().get() != info.rate
                || u16::from(decoder.channels().get()) != info.channels
            {
                return Err(invalid(tr!(
                    "Ogg-Datei hat ein anderes Format als die Quelle",
                    "Ogg file has a different format than the source"
                )));
            }
            let mut frames = 0u64;
            let mut peak = 0f32;
            while let Some(block) = decoder
                .decode_audio_block()
                .map_err(|error| invalid(error.to_string()))?
            {
                let samples = block.samples();
                frames += samples.first().map_or(0, |plane| plane.len()) as u64;
                for plane in samples {
                    peak = plane.iter().fold(peak, |peak, value| peak.max(value.abs()));
                }
            }
            Ok((frames, peak))
        }
        Target::Opus => decode_opus(path, info),
        Target::Flac | Target::Wav => Err(invalid(tr!(
            "Kein verlustbehaftetes Format",
            "Not a lossy format"
        ))),
    }
}

/// The longest path that Media Foundation opens. Measured on 11-12-2026: up to 259
/// characters succeed writing and reading, from 260 both fail with "path not found", also as
/// `\\?\` path (then "network path not found").
#[cfg(target_os = "windows")]
const MEDIA_FOUNDATION_MAX_PATH: usize = 259;

#[cfg(target_os = "windows")]
/// Path for Media Foundation; too long a path is rejected in advance with a clear message.
pub(crate) fn media_foundation_url(path: &Path) -> io::Result<HSTRING> {
    let url = HSTRING::from(path.as_os_str());
    if url.len() > MEDIA_FOUNDATION_MAX_PATH {
        return Err(invalid(crate::trf!(
            "Pfad mit {} Zeichen ist für MP3 und M4A zu lang (höchstens {MEDIA_FOUNDATION_MAX_PATH}); \
             bitte einen kürzeren Ordner oder Dateinamen wählen",
            "Path with {} characters is too long for MP3 and M4A (at most {MEDIA_FOUNDATION_MAX_PATH}); \
             please choose a shorter folder or file name",
            url.len()
        )));
    }
    Ok(url)
}

#[cfg(target_os = "windows")]
fn decode_media_foundation(path: &Path, info: &SourceInfo) -> io::Result<(u64, f32)> {
    // SAFETY: Read access to the just written file via self-generated media foundation
    // objects.
    let url = media_foundation_url(path)?;
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&url, None).map_err(io::Error::other)?;
        let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0.cast_unsigned();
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
            .SetCurrentMediaType(stream, None, &wanted)
            .map_err(io::Error::other)?;
        let current = reader
            .GetCurrentMediaType(stream)
            .map_err(io::Error::other)?;
        let rate = current
            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .map_err(io::Error::other)?;
        let channels = current
            .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
            .map_err(io::Error::other)?;
        if rate != info.rate || channels != u32::from(info.channels) {
            return Err(invalid(tr!(
                "Ausgabe hat ein anderes Format als die Quelle",
                "Output has a different format than the source"
            )));
        }
        let mut samples = 0u64;
        let mut peak = 0i32;
        loop {
            let mut flags = 0u32;
            let mut sample = None;
            reader
                .ReadSample(
                    stream,
                    0,
                    None,
                    Some(&raw mut flags),
                    None,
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
                // Read bytewise: Media Foundation assures no alignment to two bytes for the
                // buffer.
                let bytes = std::slice::from_raw_parts(data, length as usize);
                let (values, _) = bytes.as_chunks::<2>();
                samples += values.len() as u64;
                peak = values.iter().fold(peak, |peak, &value| {
                    peak.max(i32::from(i16::from_le_bytes(value)).abs())
                });
                buffer.Unlock().map_err(io::Error::other)?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0.cast_unsigned() != 0 {
                break;
            }
        }
        Ok((
            samples / u64::from(info.channels),
            numeric::f32_from_i32(peak) / 32768.0,
        ))
    }
}

fn decode_opus(path: &Path, info: &SourceInfo) -> io::Result<(u64, f32)> {
    let mut reader = ogg::PacketReader::new(BufReader::new(File::open(path)?));
    let channels = match info.channels {
        1 => opus::Channels::Mono,
        _ => opus::Channels::Stereo,
    };
    let mut decoder =
        opus::Decoder::new(48_000, channels).map_err(|error| invalid(error.to_string()))?;
    let width = usize::from(info.channels);
    let mut buffer = vec![0f32; 5760 * width];
    let mut pre_skip = 0u64;
    let mut decoded_frames = 0u64;
    let mut last_granule = 0u64;
    let mut peak = 0f32;
    let mut index = 0;
    while let Some(packet) = reader
        .read_packet()
        .map_err(|error| invalid(error.to_string()))?
    {
        index += 1;
        if index == 1 {
            let Some([b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', _, _, low, high, ..]) =
                packet.data.get(..19)
            else {
                return Err(invalid(crate::tr!(
                    "Opus-Kopf fehlt",
                    "Opus header missing"
                )));
            };
            pre_skip = u64::from(u16::from_le_bytes([*low, *high]));
            continue;
        }
        if index == 2 {
            continue;
        }
        let frames = decoder
            .decode_float(&packet.data, &mut buffer, false)
            .map_err(|error| invalid(error.to_string()))?;
        // Peak value only over the frames after the run-up.
        let decoded_samples = buffer.get(..frames * width).unwrap_or(&buffer);
        for (frame, values) in decoded_samples.chunks(width).enumerate() {
            if decoded_frames + frame as u64 >= pre_skip {
                peak = values
                    .iter()
                    .fold(peak, |peak, value| peak.max(value.abs()));
            }
        }
        decoded_frames += frames as u64;
        last_granule = packet.absgp_page();
    }
    Ok((
        last_granule.min(decoded_frames).saturating_sub(pre_skip),
        peak,
    ))
}

/// Compare a WAV sample by sample generated from FLAC with the source.
fn verify_wav(source: &Path, info: &SourceInfo, output: &Path) -> io::Result<()> {
    let mut written = hound::WavReader::open(output).map_err(|error| invalid(error.to_string()))?;
    if u64::from(written.duration()) != info.frames {
        return Err(invalid(tr!(
            "WAV hat eine andere Länge als die Quelle",
            "WAV has a different length than the source"
        )));
    }
    let mut samples = written.samples::<i32>();
    read_source(source, info, |block| {
        let Samples::Int { data, .. } = block else {
            return Err(invalid(tr!("Unerwartete Quelle", "Unexpected source")));
        };
        for expected in data {
            let actual = samples
                .next()
                .ok_or_else(|| {
                    invalid(tr!(
                        "WAV ist kürzer als die Quelle",
                        "WAV is shorter than the source"
                    ))
                })?
                .map_err(|error| invalid(error.to_string()))?;
            if actual != *expected {
                return Err(invalid(tr!(
                    "WAV weicht von der Quelle ab",
                    "WAV differs from the source"
                )));
            }
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------------------------------------

/// Result of a source file.
#[derive(Clone, Debug)]
pub enum FileResult {
    Done { source: PathBuf, output: PathBuf },
    Failed { source: PathBuf, error: String },
}

#[derive(Default)]
struct Shared {
    file: usize,
    files: usize,
    /// Progress within the current file, 0 to 1.
    fraction: f32,
    current: String,
    results: Vec<FileResult>,
    finished: bool,
}

/// Conversion in its own thread; the sources are edited one after the other.
pub struct Job {
    shared: Arc<Mutex<Shared>>,
    cancel: Arc<AtomicBool>,
    /// Sources in edit order, for the state per row.
    sources: Vec<PathBuf>,
}

impl Job {
    /// Start the thread immediately.
    pub fn start(sources: Vec<PathBuf>, target: Target) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            files: sources.len(),
            ..Default::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (thread_shared, thread_cancel) = (Arc::clone(&shared), Arc::clone(&cancel));
        let thread_sources = sources.clone();
        std::thread::spawn(move || run(thread_sources, target, &thread_shared, &thread_cancel));
        Self {
            shared,
            cancel,
            sources,
        }
    }

    /// Request the termination. The thread checks this before each file and for WAV, MP3,
    /// M4A, Opus and Vorbis also between the read blocks; files not yet started end as
    /// “Canceled”.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn run(sources: Vec<PathBuf>, target: Target, shared: &Mutex<Shared>, cancel: &AtomicBool) {
    let lock = || {
        shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    // SAFETY: COM and Media Foundation are started for this thread and ended again at the
    // end.
    #[cfg(target_os = "windows")]
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() };
    #[cfg(target_os = "windows")]
    let started = match &com {
        // SAFETY: COM is launched for this thread.
        Ok(()) => unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) },
        Err(error) => Err(error.clone()),
    };
    // The macOS encoders need no start-up.
    #[cfg(target_os = "macos")]
    let started: Result<(), io::Error> = Ok(());
    for (index, source) in sources.into_iter().enumerate() {
        {
            let mut state = lock();
            state.file = index;
            state.fraction = 0.0;
            state.current = file_name(&source);
        }
        let result = if cancel.load(Ordering::Relaxed) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                tr!("Abgebrochen", "Cancelled"),
            ))
        } else if let (Err(error), Target::Mp3 | Target::M4a) = (&started, target) {
            Err(io::Error::other(trf!(
                "Media Foundation nicht verfügbar: {error}",
                "Media Foundation not available: {error}"
            )))
        } else {
            convert_file(&source, target, cancel, |fraction| {
                lock().fraction = fraction;
            })
        };
        let entry = match result {
            Ok(output) => {
                app_log::info(
                    app_log::Area::Output,
                    format!("Converted: {} → {}", source.display(), output.display()),
                );
                FileResult::Done { source, output }
            }
            Err(error) => {
                app_log::info(
                    app_log::Area::Output,
                    format!("Conversion failed: {}: {error}", source.display()),
                );
                FileResult::Failed {
                    source,
                    error: error.to_string(),
                }
            }
        };
        lock().results.push(entry);
    }
    // SAFETY: Counterparts to the successful calls above.
    #[cfg(target_os = "windows")]
    unsafe {
        if started.is_ok() {
            let _ = MFShutdown();
        }
        if com.is_ok() {
            CoUninitialize();
        }
    }
    lock().finished = true;
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Free target name next to the source: “Track.mp3”, otherwise “Track (2).mp3”, etc.
fn free_target(source: &Path, extension: &str) -> io::Result<PathBuf> {
    let directory = source
        .parent()
        .ok_or_else(|| invalid(tr!("Quelle ohne Ordner", "Source without folder")))?;
    let stem = source
        .file_stem()
        .ok_or_else(|| invalid(tr!("Quelle ohne Namen", "Source without name")))?
        .to_string_lossy();
    for number in 1..1000 {
        let name = if number == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem} ({number}).{extension}")
        };
        let candidate = directory.join(name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(invalid(tr!(
        "Kein freier Dateiname gefunden",
        "No free file name found"
    )))
}

fn temp_path(directory: &Path, extension: &str) -> PathBuf {
    directory.join(format!(
        "{TEMP_PREFIX}{}-{}.{extension}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Renamed without overriding an existing target.
fn publish(temp: &Path, target: &Path) -> io::Result<()> {
    crate::safe_fs::publish_no_replace(temp, target)
}

fn convert_file(
    source: &Path,
    target: Target,
    cancel: &AtomicBool,
    progress: impl Fn(f32),
) -> io::Result<PathBuf> {
    let info = source_info(source)?;
    let same = if info.flac {
        target == Target::Flac
    } else {
        target == Target::Wav
    };
    if same {
        return Err(invalid(tr!(
            "Die Datei liegt bereits in diesem Format vor",
            "The file is already in this format"
        )));
    }
    let output = free_target(source, target.extension())?;
    // The output shall contain all the information relating to the source. If they cannot be
    // read or stored in the target format, the conversion is omitted instead of tacitly
    // dropping information.
    let tags = audio_tags::read(source).map_err(|error| {
        invalid(trf!(
            "Angaben der Quelle nicht lesbar: {error}",
            "Source details not readable: {error}"
        ))
    })?;
    audio_tags::check_representable(&tags, target.container())?;
    if target == Target::Flac {
        // Existing path with sample-accurate examination; never writes about an existing
        // goal.
        if info.float || info.bits != 16 {
            return Err(invalid(tr!(
                "FLAC wird nur aus 16-Bit-WAV erzeugt",
                "FLAC is only created from 16-bit WAV"
            )));
        }
        flac::convert_wav_tagged(source, &output, None, &tags)?;
        progress(1.0);
        return Ok(output);
    }
    let directory = source
        .parent()
        .ok_or_else(|| invalid(tr!("Quelle ohne Ordner", "Source without folder")))?;
    let temp = temp_path(directory, target.extension());
    let result = encode_and_verify(source, &info, target, &temp, &tags, cancel, &progress)
        .and_then(|()| publish(&temp, &output));
    if let Err(error) = result {
        if temp.exists() {
            if let Err(cleanup) = std::fs::remove_file(&temp) {
                return Err(io::Error::other(trf!(
                    "{error}; Zwischendatei {} konnte nicht entfernt werden: {cleanup}",
                    "{error}; intermediate file {} could not be removed: {cleanup}",
                    temp.display()
                )));
            }
        }
        return Err(error);
    }
    Ok(output)
}

fn encode_and_verify(
    source: &Path,
    info: &SourceInfo,
    target: Target,
    temp: &Path,
    tags: &audio_tags::Tags,
    cancel: &AtomicBool,
    progress: &impl Fn(f32),
) -> io::Result<()> {
    let serial = (std::process::id() ^ NEXT_TEMP.fetch_add(1, Ordering::Relaxed)).cast_signed();
    let mut sink: Box<dyn Sink> = match target {
        Target::Wav => {
            let spec = hound::WavSpec {
                channels: info.channels,
                sample_rate: info.rate,
                bits_per_sample: info.bits,
                sample_format: hound::SampleFormat::Int,
            };
            let file = File::options().write(true).create_new(true).open(temp)?;
            Box::new(WavSink(
                hound::WavWriter::new(BufWriter::new(file), spec)
                    .map_err(|error| invalid(error.to_string()))?,
            ))
        }
        #[cfg(target_os = "windows")]
        Target::Mp3 | Target::M4a => Box::new(MediaFoundationSink::new(temp, target, info)?),
        #[cfg(target_os = "macos")]
        Target::Mp3 => {
            let file = File::options().write(true).create_new(true).open(temp)?;
            Box::new(mac_encoders::Mp3Sink::new(file, info)?)
        }
        #[cfg(target_os = "macos")]
        Target::M4a => Box::new(mac_encoders::AacSink::new(temp, info)?),
        Target::Vorbis => {
            let file = File::options().write(true).create_new(true).open(temp)?;
            Box::new(VorbisSink::new(file, info, serial, tags)?)
        }
        Target::Opus => {
            let file = File::options().write(true).create_new(true).open(temp)?;
            Box::new(OpusSink::new(file, info, serial.cast_unsigned(), tags)?)
        }
        Target::Flac => {
            return Err(invalid(tr!(
                "FLAC läuft über einen eigenen Weg",
                "FLAC takes its own path"
            )))
        }
    };
    let mut done = 0u64;
    let mut source_peak = 0f32;
    read_source(source, info, |block| {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                tr!("Abgebrochen", "Cancelled"),
            ));
        }
        source_peak = source_peak.max(block.peak());
        sink.write(&block)?;
        done += (block.len() / usize::from(info.channels)) as u64;
        progress(0.9 * numeric::fraction(done, info.frames));
        Ok(())
    })?;
    sink.finish()?;
    if done != info.frames {
        return Err(invalid(trf!(
            "Quelle lieferte {done} statt {} Frames",
            "Source delivered {done} instead of {} frames",
            info.frames
        )));
    }
    if target == Target::Wav {
        verify_wav(source, info, temp)?;
        audio_tags::append_to_wav(temp, tags)?;
        audio_tags::verify(temp, tags)?;
        progress(1.0);
        return Ok(());
    }
    // Before checking, so that it reads back the finished file with tags.
    match target {
        Target::Mp3 => audio_tags::prepend_id3(temp, tags)?,
        Target::M4a => audio_tags::append_to_mp4(temp, tags)?,
        _ => {}
    }
    let (frames, peak) = decode_lossy(temp, target, info)?;
    // Measured: Vorbis and Opus return exactly the source length, the Windows encoders
    // attach pre- and post-run (below 0.1 s).
    let length_ok = match target {
        Target::Vorbis | Target::Opus => frames == info.frames,
        _ => frames >= info.frames && frames <= info.frames + u64::from(info.rate / 10),
    };
    if !length_ok {
        return Err(invalid(trf!(
            "Prüfung: {frames} Frames zurückgelesen, Quelle hat {}",
            "Check: {frames} frames read back, source has {}",
            info.frames
        )));
    }
    if source_peak > 1.0 / 32768.0 && peak == 0.0 {
        return Err(invalid(tr!(
            "Prüfung: Ausgabe ist stumm, die Quelle nicht",
            "Check: output is silent, the source is not"
        )));
    }
    audio_tags::verify(temp, tags)?;
    progress(1.0);
    Ok(())
}

// Page

/// State of a file in the list during and after a conversion.
enum RowState {
    Waiting,
    Running(f32),
    Done,
    Failed(String),
}

struct ListedFile {
    path: PathBuf,
    size: u64,
    selected: bool,
}

/// "Conversion" page: Files in the output folder, target format and ongoing conversion.
pub struct ConvertPage {
    files: Vec<ListedFile>,
    scanned: Option<PathBuf>,
    scan_error: Option<String>,
    target: Target,
    job: Option<Job>,
    results: Vec<FileResult>,
    /// Originals of successfully converted files, for deletion query.
    delete_prompt: Vec<PathBuf>,
    status: String,
}

impl Default for ConvertPage {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            scanned: None,
            scan_error: None,
            target: Target::Mp3,
            job: None,
            results: Vec::new(),
            delete_prompt: Vec::new(),
            status: String::new(),
        }
    }
}

/// `true` for an intermediate file of a conversion, also one written by an earlier version.
pub(crate) fn is_temporary(name: &str) -> bool {
    name.starts_with(TEMP_PREFIX) || name.starts_with(LEGACY_TEMP_PREFIX)
}

fn is_audio_source(path: &Path) -> bool {
    let name = file_name(path);
    !is_temporary(&name)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("flac"))
}

/// Lowest searched subfolder level. The recording has a maximum of two levels (per playlist
/// and per day); the limit keeps the search short even in foreign, deeply nested folders.
const MAX_DEPTH: usize = 8;

/// WAV and FLAC files in the folder and in its subfolders, sorted by path relative to the
/// folder. Linkages are not tracked so that the search does not leave the folder and does
/// not run in a circle.
fn list_sources(folder: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut files = Vec::new();
    collect_sources(folder, 0, &mut files)?;
    files.sort_by_key(|(path, _)| {
        path.strip_prefix(folder)
            .unwrap_or(path)
            .to_string_lossy()
            .to_lowercase()
    });
    Ok(files)
}

fn collect_sources(folder: &Path, depth: usize, files: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        // `DirEntry::file_type` does not follow any linkage.
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() && depth < MAX_DEPTH {
            collect_sources(&path, depth + 1, files)?;
        } else if kind.is_file() && is_audio_source(&path) {
            files.push((path, entry.metadata()?.len()));
        }
    }
    Ok(())
}

impl ConvertPage {
    /// `true` as long as the conversion is working. The result is only taken over by the
    /// side itself; until then, a finished conversion is no longer considered to be ongoing.
    pub fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|job| !job.lock().finished)
    }

    /// Break off an ongoing conversion; the current file will not be finished.
    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }

    fn rescan(&mut self, folder: &Path) {
        let previous: Vec<PathBuf> = self
            .files
            .iter()
            .filter(|file| file.selected)
            .map(|file| file.path.clone())
            .collect();
        match list_sources(folder) {
            Ok(files) => {
                self.files = files
                    .into_iter()
                    .map(|(path, size)| ListedFile {
                        selected: previous.contains(&path),
                        path,
                        size,
                    })
                    .collect();
                self.scan_error = None;
            }
            Err(error) => {
                self.files.clear();
                self.scan_error = Some(trf!(
                    "Ordner konnte nicht gelesen werden: {error}",
                    "Folder could not be read: {error}"
                ));
            }
        }
        self.scanned = Some(folder.to_owned());
    }

    fn poll(&mut self, folder: Option<&Path>) {
        let Some(job) = &self.job else {
            return;
        };
        let state = job.lock();
        if !state.finished {
            return;
        }
        let results = state.results.clone();
        drop(state);
        self.job = None;
        let done = results
            .iter()
            .filter(|result| matches!(result, FileResult::Done { .. }))
            .count();
        self.status = crate::trf!(
            "{done} von {} Dateien umgewandelt.",
            "{done} of {} files converted.",
            results.len()
        );
        self.delete_prompt = results
            .iter()
            .filter_map(|result| match result {
                FileResult::Done { source, .. } if source.is_file() => Some(source.clone()),
                _ => None,
            })
            .collect();
        self.results = results;
        if let Some(folder) = folder {
            self.rescan(folder);
        }
    }

    /// Draw the page. Without an output folder, only an indication appears.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        folder: Option<&Path>,
        recording: bool,
        muted: egui::Color32,
    ) {
        self.poll(folder);
        ui.heading(tr!("Konvertierung", "Conversion"));
        let Some(folder) = folder else {
            ui.label(tr!(
                "Bitte zuerst in den Einstellungen einen Ausgabeordner festlegen.",
                "Please set an output folder in the settings first."
            ));
            return;
        };
        if self.scanned.as_deref() != Some(folder) {
            self.rescan(folder);
        }
        ui.label(
            egui::RichText::new(trf!(
                "Ausgabeordner: {}",
                "Output folder: {}",
                folder.display()
            ))
            .color(muted),
        );
        let running = self.job.is_some();
        ui.horizontal(|ui| {
            ui.label(tr!("Zielformat:", "Target format:"));
            ui.add_enabled_ui(!running, |ui| {
                egui::ComboBox::from_id_salt("convert_target")
                    .selected_text(self.target.label())
                    .show_ui(ui, |ui| {
                        for target in Target::ALL {
                            ui.selectable_value(&mut self.target, target, target.label());
                        }
                    });
            });
            if ui
                .add_enabled(!running, egui::Button::new(tr!("Aktualisieren", "Refresh")))
                .clicked()
            {
                self.rescan(folder);
            }
        });
        if let Some(error) = &self.scan_error {
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
        }
        let target = self.target;
        let convertible = |path: &Path| {
            if is_flac(path) {
                target != Target::Flac
            } else {
                target != Target::Wav
            }
        };
        let selected = self
            .files
            .iter()
            .filter(|file| file.selected && convertible(&file.path))
            .count();
        ui.horizontal(|ui| {
            let mut all = !self.files.is_empty() && self.files.iter().all(|file| file.selected);
            if ui
                .add_enabled(
                    !running,
                    egui::Checkbox::new(&mut all, tr!("Alle auswählen", "Select all")),
                )
                .changed()
            {
                for file in &mut self.files {
                    file.selected = all;
                }
            }
            let enabled = !running && !recording && selected > 0;
            let button = ui.add_enabled(
                enabled,
                egui::Button::new(trf!("Konvertieren ({selected})", "Convert ({selected})")),
            );
            let button = if recording {
                button.on_disabled_hover_text(tr!(
                    "Während einer Aufnahme gesperrt.",
                    "Locked during a recording."
                ))
            } else {
                button
            };
            if button.clicked() {
                let sources: Vec<PathBuf> = self
                    .files
                    .iter()
                    .filter(|file| file.selected && convertible(&file.path))
                    .map(|file| file.path.clone())
                    .collect();
                app_log::info(
                    app_log::Area::Output,
                    format!(
                        "Conversion of {} files to {} started",
                        sources.len(),
                        target.label()
                    ),
                );
                self.results.clear();
                self.status.clear();
                self.job = Some(Job::start(sources, target));
            }
        });
        if recording && !running {
            ui.label(
                egui::RichText::new(tr!(
                    "Während einer Aufnahme ist die Konvertierung gesperrt.",
                    "Conversion is locked during a recording."
                ))
                .color(muted),
            );
        }
        #[cfg(target_os = "windows")]
        if target == Target::Mp3 {
            ui.label(
                egui::RichText::new(tr!(
                    "Der Windows-MP3-Encoder setzt etwa 14 ms Stille an den Anfang.",
                    "The Windows MP3 encoder puts about 14 ms of silence at the start."
                ))
                .color(muted),
            );
        }
        // Condition per source: continuous with share, waiting or result.
        let mut row_state: Vec<(PathBuf, RowState)> = Vec::new();
        if let Some(job) = &self.job {
            let state = job.lock();
            let files = state.files.max(1);
            let overall = (numeric::f32_from_usize(state.file) + state.fraction)
                / numeric::f32_from_usize(files);
            let current = state.fraction;
            let phase = if (0.9..1.0).contains(&current) {
                tr!("wird geprüft", "checking")
            } else {
                tr!("wird umgewandelt", "converting")
            };
            let file_text = format!("{} {phase} – {:.0} %", state.current, current * 100.0);
            let overall_text = trf!(
                "Gesamt: Datei {} von {} – {:.0} %",
                "Total: file {} of {} – {:.0} %",
                (state.file + 1).min(state.files),
                state.files,
                overall * 100.0
            );
            for (index, source) in job.sources.iter().enumerate() {
                let row = match state.results.get(index) {
                    Some(FileResult::Done { .. }) => RowState::Done,
                    Some(FileResult::Failed { error, .. }) => RowState::Failed(error.clone()),
                    None if index == state.file => RowState::Running(current),
                    None => RowState::Waiting,
                };
                row_state.push((source.clone(), row));
            }
            drop(state);
            ui.add_space(4.0);
            ui.add(
                egui::ProgressBar::new(overall)
                    .text(overall_text)
                    .desired_width(520.0)
                    .animate(true),
            );
            ui.horizontal(|ui| {
                ui.add(
                    egui::ProgressBar::new(current)
                        .text(file_text)
                        .desired_width(420.0),
                );
                if ui.button(tr!("Abbrechen", "Cancel")).clicked() {
                    job.cancel();
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            for result in &self.results {
                let (source, row) = match result {
                    FileResult::Done { source, .. } => (source, RowState::Done),
                    FileResult::Failed { source, error } => {
                        (source, RowState::Failed(error.clone()))
                    }
                };
                row_state.push((source.clone(), row));
            }
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        for result in &self.results {
            match result {
                FileResult::Done { output, .. } => {
                    ui.label(trf!("Fertig: {}", "Done: {}", file_name(output)));
                }
                FileResult::Failed { source, error } => {
                    ui.label(
                        egui::RichText::new(trf!(
                            "Fehler: {}: {error}",
                            "Error: {}: {error}",
                            file_name(source)
                        ))
                        .color(egui::Color32::LIGHT_RED),
                    );
                }
            }
        }
        ui.separator();
        if self.files.is_empty() {
            ui.label(tr!(
                "Keine WAV- oder FLAC-Dateien im Ausgabeordner und seinen Unterordnern.",
                "No WAV or FLAC files in the output folder and its subfolders."
            ));
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for file in &mut self.files {
                let usable = convertible(&file.path);
                ui.horizontal(|ui| {
                    let mut checked = file.selected && usable;
                    let response = ui.add_enabled(
                        !running && usable,
                        egui::Checkbox::without_text(&mut checked),
                    );
                    if response.changed() {
                        file.selected = checked;
                    }
                    if !usable {
                        response.on_disabled_hover_text(tr!(
                            "Liegt bereits im Zielformat vor.",
                            "Already in the target format."
                        ));
                    }
                    // In subfolders, the path is from the output folder.
                    let shown = file.path.strip_prefix(folder).map_or_else(
                        |_| file_name(&file.path),
                        |relative| relative.display().to_string(),
                    );
                    ui.label(shown);
                    ui.label(
                        egui::RichText::new(format!(
                            "{:.1} MB",
                            numeric::f64_from_u64(file.size) / 1_048_576.0
                        ))
                        .color(muted),
                    );
                    let row = row_state
                        .iter()
                        .find(|(path, _)| path == &file.path)
                        .map(|(_, row)| row);
                    match row {
                        Some(RowState::Running(fraction)) => {
                            ui.add(
                                egui::ProgressBar::new(*fraction)
                                    .text(format!("{:.0} %", fraction * 100.0))
                                    .desired_width(160.0),
                            );
                        }
                        Some(RowState::Waiting) => {
                            ui.label(egui::RichText::new(tr!("wartet", "waiting")).color(muted));
                        }
                        Some(RowState::Done) => {
                            ui.label(
                                egui::RichText::new(tr!("fertig", "done"))
                                    .color(egui::Color32::from_rgb(120, 200, 140)),
                            );
                        }
                        Some(RowState::Failed(error)) => {
                            ui.label(
                                egui::RichText::new(tr!("Fehler", "Error"))
                                    .color(egui::Color32::LIGHT_RED),
                            )
                            .on_hover_text(error);
                        }
                        None => {}
                    }
                });
            }
        });
        self.show_delete_prompt(ui.ctx(), folder);
    }

    fn show_delete_prompt(&mut self, ctx: &egui::Context, folder: &Path) {
        if self.delete_prompt.is_empty() {
            return;
        }
        let mut close = false;
        let mut delete = false;
        let response = egui::Modal::new(egui::Id::unique("convert_delete_originals")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.heading(tr!("Originale löschen?", "Delete originals?"));
            ui.label(trf!(
                "{} Datei(en) wurden umgewandelt und geprüft. Sollen die Originale gelöscht werden?", "{} file(s) were converted and checked. Should the originals be deleted?",
                self.delete_prompt.len()
            ));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                for path in &self.delete_prompt {
                    ui.label(egui::RichText::new(file_name(path)).small());
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(tr!("Originale behalten", "Keep originals")).clicked() {
                    close = true;
                }
                if ui
                    .button(egui::RichText::new(tr!("Originale löschen", "Delete originals")).color(egui::Color32::LIGHT_RED))
                    .on_hover_text(tr!("Löscht die Originaldateien endgültig vom Datenträger.", "Deletes the original files permanently from disk."))
                    .clicked()
                {
                    delete = true;
                }
            });
        });
        if response.should_close() {
            close = true;
        }
        if delete {
            let mut removed = 0;
            let mut errors = Vec::new();
            for path in std::mem::take(&mut self.delete_prompt) {
                match history_store::remove_audio_file(&path) {
                    Ok(_) => removed += 1,
                    Err(error) => errors.push(format!("{}: {error}", file_name(&path))),
                }
            }
            let status = || {
                let deleted = trf!(
                    "{removed} Original(e) gelöscht.",
                    "{removed} original(s) deleted."
                );
                match errors.first() {
                    Some(first) => trf!(
                        "{} {} Fehler, zuerst: {first}",
                        "{} {} error(s), first: {first}",
                        deleted,
                        errors.len()
                    ),
                    None => deleted,
                }
            };
            app_log::info(app_log::Area::Output, crate::i18n::in_english(status));
            self.status = status();
            self.rescan(folder);
        } else if close {
            self.delete_prompt.clear();
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Test signals and measurements with value ranges fixed in the tests; helpers stay next to their use"
)]
mod tests {
    use super::*;

    #[test]
    fn finished_job_no_longer_counts_as_running() {
        let mut page = ConvertPage::default();
        assert!(!page.running());
        page.job = Some(Job::start(Vec::new(), Target::Mp3));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while page.running() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!page.running());
        // The result is still on the side until she picks it up.
        assert!(page.job.is_some());
    }

    fn write_wav(path: &Path, rate: u32, frames: usize) {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        let mut state = 0x1234_5678u32;
        for n in 0..frames {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((state >> 16) as i32 - 32768) / 16;
            let tone = (8000.0 * (n as f32 * 0.05).sin()) as i32;
            writer.write_sample((tone + noise) as i16).unwrap();
            writer.write_sample((tone - noise) as i16).unwrap();
        }
        writer.finalize().unwrap();
    }

    fn convert(source: &Path, target: Target) -> io::Result<PathBuf> {
        let cancel = AtomicBool::new(false);
        // SAFETY: COM and Media Foundation for the test thread.
        #[cfg(target_os = "windows")]
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        convert_file(source, target, &cancel, |_| {})
    }

    #[test]
    fn tags_of_the_source_reach_every_target() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("Track.wav");
        write_wav(&wav, 48_000, 48_000);
        let mut cover = Vec::new();
        image::RgbImage::from_pixel(4, 4, image::Rgb([200, 10, 10]))
            .write_to(
                &mut std::io::Cursor::new(&mut cover),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let tags = audio_tags::Tags {
            title: Some("Empty Shell".into()),
            artist: Some("Minuit Machine".into()),
            album: Some("Infrarouge".into()),
            year: Some("2019".into()),
            track: Some("3/12".into()),
            genre: Some("Darkwave".into()),
            comment: Some("Live, second encore".into()),
            cover: Some(cover.clone()),
        };
        audio_tags::append_to_wav(&wav, &tags).unwrap();
        let contains = |bytes: &[u8], part: &[u8]| bytes.windows(part.len()).any(|w| w == part);
        for target in [Target::Mp3, Target::M4a, Target::Opus, Target::Vorbis] {
            let output = convert(&wav, target).unwrap();
            // All fields including cover arrive.
            audio_tags::verify(&output, &tags).unwrap();
            let bytes = std::fs::read(&output).unwrap();
            match target {
                Target::Mp3 => {
                    assert!(bytes.starts_with(b"ID3\x03"));
                    assert!(contains(&bytes, &cover));
                }
                Target::M4a => {
                    assert!(contains(&bytes, b"\xA9nam"));
                    assert!(contains(&bytes, b"Minuit Machine"));
                    assert!(contains(&bytes, &cover));
                }
                _ => {
                    assert!(contains(&bytes, b"ARTIST=Minuit Machine"), "{target:?}");
                    assert!(contains(&bytes, b"METADATA_BLOCK_PICTURE="), "{target:?}");
                }
            }
        }
        let flac = convert(&wav, Target::Flac).unwrap();
        assert_eq!(audio_tags::read(&flac).unwrap(), tags);
        let back = convert(&flac, Target::Wav).unwrap();
        assert_eq!(audio_tags::read(&back).unwrap(), tags);
    }

    #[test]
    fn tags_that_cannot_be_kept_stop_the_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let only_files = |dir: &Path| std::fs::read_dir(dir).unwrap().count();

        // A track number that ID3 and M4A cannot carry as a number.
        let wav = dir.path().join("Text.wav");
        write_wav(&wav, 48_000, 4800);
        let tags = audio_tags::Tags {
            title: Some("Probe".into()),
            track: Some("B2".into()),
            ..audio_tags::Tags::default()
        };
        audio_tags::append_to_wav(&wav, &tags).unwrap();
        for target in [Target::Mp3, Target::M4a] {
            let error = convert(&wav, target).unwrap_err();
            assert!(error.to_string().contains("Track"), "{target:?}: {error}");
        }
        assert_eq!(only_files(dir.path()), 1);
        // Vorbis comments take the text unchanged.
        let ogg = convert(&wav, Target::Vorbis).unwrap();
        audio_tags::verify(&ogg, &tags).unwrap();
        std::fs::remove_file(&ogg).unwrap();

        // An ID3 tag that cannot be read (unsynchronization set).
        let broken = dir.path().join("Broken.wav");
        write_wav(&broken, 48_000, 4800);
        audio_tags::append_to_wav(&broken, &tags).unwrap();
        let mut bytes = std::fs::read(&broken).unwrap();
        let at = bytes.windows(4).position(|w| w == b"ID3\x03").unwrap();
        bytes[at + 5] |= 0x80;
        std::fs::write(&broken, &bytes).unwrap();
        for target in [Target::Mp3, Target::Flac, Target::Opus] {
            let error = convert(&broken, target).unwrap_err();
            assert!(
                error.to_string().contains("not readable"),
                "{target:?}: {error}"
            );
        }
        assert_eq!(only_files(dir.path()), 2);
    }

    #[test]
    fn long_paths_convert_or_are_rejected_with_a_clear_message() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a".repeat(100)).join("b".repeat(100));
        std::fs::create_dir_all(&deep).unwrap();
        let wav = deep.join(format!("{}.wav", "t".repeat(60)));
        assert!(wav.as_os_str().len() > 260);
        write_wav(&wav, 48_000, 4800);
        for target in [Target::Opus, Target::Vorbis, Target::Flac] {
            convert(&wav, target).unwrap();
        }
        // Media Foundation opens at most 259 characters; LAME and AudioToolbox on macOS have
        // no such limit.
        #[cfg(target_os = "windows")]
        for target in [Target::Mp3, Target::M4a] {
            let error = convert(&wav, target).unwrap_err();
            assert!(
                error.to_string().contains("too long"),
                "{target:?}: {error}"
            );
        }
        #[cfg(target_os = "macos")]
        for target in [Target::Mp3, Target::M4a] {
            convert(&wav, target).unwrap();
        }
        // Only the results and the source, no intermediate files.
        #[cfg(target_os = "windows")]
        assert_eq!(std::fs::read_dir(&deep).unwrap().count(), 4);
        #[cfg(target_os = "macos")]
        assert_eq!(std::fs::read_dir(&deep).unwrap().count(), 6);
    }

    #[test]
    fn every_target_round_trips_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("Track.wav");
        write_wav(&wav, 48_000, 48_000 * 2);
        let original = std::fs::read(&wav).unwrap();
        for target in [
            Target::Mp3,
            Target::M4a,
            Target::Opus,
            Target::Vorbis,
            Target::Flac,
        ] {
            let output = convert(&wav, target).unwrap();
            assert_eq!(
                output,
                dir.path().join(format!("Track.{}", target.extension()))
            );
            assert!(output.metadata().unwrap().len() > 0, "{target:?}");
        }
        // A second run writes next to the existing file.
        let second = convert(&wav, Target::Opus).unwrap();
        assert_eq!(second, dir.path().join("Track (2).opus"));
        // FLAC back to WAV is sample accurate and lands under a new name.
        let back = convert(&dir.path().join("Track.flac"), Target::Wav).unwrap();
        assert_eq!(back, dir.path().join("Track (2).wav"));
        let mut a = hound::WavReader::open(&wav).unwrap();
        let mut b = hound::WavReader::open(&back).unwrap();
        assert!(a
            .samples::<i16>()
            .map(Result::unwrap)
            .eq(b.samples::<i16>().map(Result::unwrap)));
        assert_eq!(std::fs::read(&wav).unwrap(), original);
        // No intermediate files remain.
        assert!(std::fs::read_dir(dir.path())
            .unwrap()
            .all(|entry| !is_temporary(&file_name(&entry.unwrap().path()))));
    }

    #[test]
    fn rejects_same_format_and_opus_without_48_khz() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("Track.wav");
        write_wav(&wav, 44_100, 4410);
        assert!(convert(&wav, Target::Wav).is_err());
        let error = convert(&wav, Target::Opus).unwrap_err();
        assert!(error.to_string().contains("48000"), "{error}");
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| file_name(&entry.unwrap().path()))
            .collect();
        assert_eq!(names, ["Track.wav"]);
    }

    /// LAME writes 320 kbit/s only as MPEG-1, which has 32, 44.1 and 48 kHz.
    #[cfg(target_os = "macos")]
    #[test]
    fn mp3_rejects_rates_outside_mpeg_1() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("Track.wav");
        write_wav(&wav, 22_050, 2205);
        let error = convert(&wav, Target::Mp3).unwrap_err();
        assert!(error.to_string().contains("22050"), "{error}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn listing_skips_temporary_and_other_files() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "b.WAV",
            "a.flac",
            "~converting-1-2.wav",
            "~konvertierung-1-3.wav",
            "c.mp3",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(dir.path().join("folder.wav")).unwrap();
        let names: Vec<String> = list_sources(dir.path())
            .unwrap()
            .into_iter()
            .map(|(path, _)| file_name(&path))
            .collect();
        assert_eq!(names, ["a.flac", "b.WAV"]);
    }

    #[test]
    fn listing_includes_subfolders_up_to_the_depth_limit() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("Playlist").join("07-12-2026");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("Track.wav"), b"x").unwrap();
        std::fs::write(day.join("Track.mp3"), b"x").unwrap();
        std::fs::write(dir.path().join("Above.flac"), b"x").unwrap();
        let mut deep = dir.path().to_path_buf();
        for level in 0..=MAX_DEPTH {
            deep = deep.join(format!("e{level}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("too-deep.wav"), b"x").unwrap();
        let relative: Vec<PathBuf> = list_sources(dir.path())
            .unwrap()
            .into_iter()
            .map(|(path, _)| path.strip_prefix(dir.path()).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            relative,
            [
                PathBuf::from("Above.flac"),
                PathBuf::from("Playlist")
                    .join("07-12-2026")
                    .join("Track.wav"),
            ]
        );
    }
}

/// Hand check with a real recording: `AUDIO_CONVERT_SAMPLE` calls a WAV copy in its own
/// folder; all formats are created next to it.
#[cfg(test)]
mod sample_check {
    use super::*;

    #[test]
    #[ignore = "needs AUDIO_CONVERT_SAMPLE"]
    fn converts_a_real_recording_into_every_format() {
        let source = PathBuf::from(std::env::var("AUDIO_CONVERT_SAMPLE").unwrap());
        let cancel = AtomicBool::new(false);
        // SAFETY: COM and Media Foundation for the test thread.
        #[cfg(target_os = "windows")]
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        let info = source_info(&source).unwrap();
        println!("Source: {info:?}");
        for target in [
            Target::Mp3,
            Target::M4a,
            Target::Opus,
            Target::Vorbis,
            Target::Flac,
        ] {
            let started = std::time::Instant::now();
            let output = convert_file(&source, target, &cancel, |_| {}).unwrap();
            println!(
                "{:?}: {} ({} Bytes) in {:.1} s",
                target,
                file_name(&output),
                output.metadata().unwrap().len(),
                started.elapsed().as_secs_f32()
            );
        }
    }

    /// In `AUDIO_TAG_SAMPLE_DIR`, drop a red-cover tagged WAV and its conversions to check
    /// the preview images in Explorer.
    #[test]
    #[ignore = "needs AUDIO_TAG_SAMPLE_DIR"]
    fn writes_tagged_files_for_the_explorer() {
        let folder = PathBuf::from(std::env::var("AUDIO_TAG_SAMPLE_DIR").unwrap());
        let wav = folder.join("Cover-test.wav");
        assert!(!wav.exists(), "{} already exists", wav.display());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&wav, spec).unwrap();
        for _ in 0..48_000 * 2 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        let mut cover = Vec::new();
        image::RgbImage::from_pixel(64, 64, image::Rgb([220, 20, 20]))
            .write_to(
                &mut std::io::Cursor::new(&mut cover),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let tags = audio_tags::Tags {
            title: Some("Cover-Probe".into()),
            artist: Some("Probe".into()),
            album: Some("Probe".into()),
            year: None,
            cover: Some(cover),
            ..audio_tags::Tags::default()
        };
        audio_tags::append_to_wav(&wav, &tags).unwrap();
        let cancel = AtomicBool::new(false);
        // SAFETY: COM and Media Foundation for the test thread.
        #[cfg(target_os = "windows")]
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        for target in [
            Target::Mp3,
            Target::M4a,
            Target::Opus,
            Target::Vorbis,
            Target::Flac,
        ] {
            let output = convert_file(&wav, target, &cancel, |_| {}).unwrap();
            println!("{}", output.display());
        }
    }
}
