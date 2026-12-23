#![forbid(unsafe_code)]

use std::{
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Seek, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use flacenc::{
    bitsink::ByteSink,
    component::{BitRepr, Stream, StreamInfo},
    config::Encoder,
    error::Verify,
    source::{Context, Fill, FrameBuf},
};
use hound::{SampleFormat, WavReader};

use crate::audio_tags::Tags;

const BLOCK_FRAMES: usize = 4096;

/// Counters for the names of the intermediate files of this process.
static NEXT_TEMPORARY: AtomicU32 = AtomicU32::new(0);

/// Cut file next to the target; it is removed when discarded as long as it is not published.
///
/// Measured on 11-12-2026: With the temporary file type from `tempfile`, the publication
/// failed at a target with over 260 characters (“path not found”), and the file had the
/// attribute `FILE_ATTRIBUTE_TEMPORARY` until then. This file creates `std` with normal
/// attributes, it is renamed over `safe_fs`; both tolerate long paths.
struct Temporary {
    file: File,
    path: PathBuf,
    keep: bool,
}

impl Temporary {
    fn new_in(directory: &Path) -> io::Result<Self> {
        loop {
            let path = directory.join(format!(
                ".flac-{}-{}.tmp",
                std::process::id(),
                NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Self {
                        file,
                        path,
                        keep: false,
                    })
                }
                // Remaining from an earlier run with the same process number.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn as_file(&self) -> &File {
        &self.file
    }

    fn as_file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn reopen(&self) -> io::Result<File> {
        File::open(&self.path)
    }

    /// Gives the file the name `output` without replacing an existing target.
    fn publish(mut self, output: &Path) -> Result<(), (io::Error, Self)> {
        // The writing connection is closed; a reading connection replaces it. `std` opens
        // with FILE_SHARE_DELETE, so the renaming is still possible.
        let reader = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) => return Err((error, self)),
        };
        drop(std::mem::replace(&mut self.file, reader));
        match crate::safe_fs::publish_no_replace(&self.path, output) {
            Ok(()) => {
                self.keep = true;
                Ok(())
            }
            Err(error) => Err((error, self)),
        }
    }

    /// Remove the file and report if it fails.
    fn close(mut self) -> io::Result<()> {
        self.keep = true;
        std::fs::remove_file(&self.path)
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        if let Err(error) = std::fs::remove_file(&self.path) {
            crate::app_log::warn(
                crate::app_log::Area::Output,
                format!(
                    "Intermediate FLAC file {} not removed: {error}",
                    self.path.display()
                ),
            );
        }
    }
}

#[cfg(test)]
pub fn convert_wav(input: &Path, output: &Path) -> io::Result<()> {
    let source = WavReader::open(input).map_err(wav_error)?;
    let frames = 0..source.duration();
    convert_wav_range(input, output, frames)
}

#[cfg(test)]
/// Converts a nonempty PCM frame range (exclusive end) and verifies every sample.
pub fn convert_wav_range(input: &Path, output: &Path, frames: Range<u32>) -> io::Result<()> {
    convert_tagged(input, output, frames, &Tags::default())
}

/// Convert the WAV to FLAC and check each sample. `frames` is a non-empty frame area with
/// exclusive end, `None` the whole file; `tags` go as metadata blocks behind `STREAMINFO`.
pub fn convert_wav_tagged(
    input: &Path,
    output: &Path,
    frames: Option<Range<u32>>,
    tags: &Tags,
) -> io::Result<()> {
    let frames = match frames {
        Some(frames) => frames,
        None => 0..WavReader::open(input).map_err(wav_error)?.duration(),
    };
    convert_tagged(input, output, frames, tags)
}

fn convert_tagged(input: &Path, output: &Path, frames: Range<u32>, tags: &Tags) -> io::Result<()> {
    let extra = if tags.is_empty() {
        Vec::new()
    } else {
        crate::audio_tags::flac_blocks(tags)?
    };
    let source = WavReader::open(input).map_err(wav_error)?;
    if frames.start >= frames.end || frames.end > source.duration() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!(
                "Ungültiger PCM-Framebereich für die FLAC-Ausgabe",
                "Invalid PCM frame range for the FLAC output"
            ),
        ));
    }
    let directory = output.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!("FLAC-Ziel ohne Verzeichnis", "FLAC target without folder"),
        )
    })?;
    let mut temporary = Temporary::new_in(directory)?;
    let result = (|| {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        encode(source, &mut writer, frames.clone(), &extra)?;
        writer.flush()?;
        drop(writer);
        temporary.as_file().sync_all()
    })();
    if let Err(error) = result {
        return Err(cleanup(error, temporary));
    }
    verify_and_publish(input, output, temporary, frames, tags)
}

fn verify_and_publish(
    input: &Path,
    output: &Path,
    temporary: Temporary,
    frames: Range<u32>,
    tags: &Tags,
) -> io::Result<()> {
    let checked = verify(input, &temporary, frames)
        .and_then(|()| crate::audio_tags::verify(&temporary.path, tags));
    if let Err(error) = checked {
        return Err(cleanup(error, temporary));
    }
    if let Err((error, temporary)) = temporary.publish(output) {
        return Err(cleanup(error, temporary));
    }
    Ok(())
}

fn verify(input: &Path, temporary: &Temporary, range: Range<u32>) -> io::Result<()> {
    let mut source = WavReader::open(input).map_err(wav_error)?;
    let spec = source.spec();
    if range.start >= range.end || range.end > source.duration() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!(
                "FLAC-Prüfung: PCM-Framebereich liegt außerhalb der WAV",
                "FLAC check: PCM frame range lies outside the WAV"
            ),
        ));
    }
    let frames = u64::from(range.end - range.start);
    source.seek(range.start)?;
    let mut decoded = claxon::FlacReader::new(temporary.reopen()?).map_err(verification_error)?;
    let info = decoded.streaminfo();
    if info.sample_rate != spec.sample_rate
        || info.channels != u32::from(spec.channels)
        || info.bits_per_sample != u32::from(spec.bits_per_sample)
        || info.samples != Some(frames)
        || usize::from(info.min_block_size) != BLOCK_FRAMES
        || usize::from(info.max_block_size) != BLOCK_FRAMES
        || info.min_frame_size.is_some()
        || info.max_frame_size.is_some()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!(
                "FLAC-Prüfung: Format oder Framezahl stimmt nicht mit der WAV überein",
                "FLAC check: format or frame count does not match the WAV"
            ),
        ));
    }

    let sample_count = usize::try_from(frames * u64::from(spec.channels)).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!(
                "FLAC-Prüfung: zu viele Samples",
                "FLAC check: too many samples"
            ),
        )
    })?;
    let expected_md5 = info.md5sum;
    let mut md5 = Context::new(16, usize::from(spec.channels));
    let mut wav_samples = source.samples::<i16>().take(sample_count);
    let mut flac_samples = decoded.samples();
    let mut samples_read = 0_u64;
    loop {
        match (wav_samples.next(), flac_samples.next()) {
            (None, None) => break,
            (Some(wav), Some(flac)) => {
                let wav = i32::from(wav.map_err(wav_error)?);
                md5.fill_interleaved(&[wav]).map_err(flac_error)?;
                if wav != flac.map_err(verification_error)? {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        crate::tr!(
                            "FLAC-Prüfung: Audiodaten stimmen nicht mit der WAV überein",
                            "FLAC check: audio data does not match the WAV"
                        ),
                    ));
                }
                samples_read += 1;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    crate::tr!(
                        "FLAC-Prüfung: Samplezahl stimmt nicht mit der WAV überein",
                        "FLAC check: sample count does not match the WAV"
                    ),
                ));
            }
        }
    }
    if samples_read != frames * u64::from(spec.channels) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!(
                "FLAC-Prüfung: gelesene Samplezahl stimmt nicht mit der Framezahl überein",
                "FLAC check: number of samples read does not match the frame count"
            ),
        ));
    }
    // The checksum in STREAMINFO can also be checked with `flac -t`.
    if md5.md5_digest() != expected_md5 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!(
                "FLAC-Prüfung: MD5-Prüfsumme stimmt nicht mit der WAV überein",
                "FLAC check: MD5 checksum does not match the WAV"
            ),
        ));
    }
    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Passed directly to `map_err`"
)]
fn verification_error(error: claxon::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        crate::trf!("FLAC-Prüfung: {error}", "FLAC check: {error}"),
    )
}

fn cleanup(error: io::Error, temporary: Temporary) -> io::Error {
    let path = temporary.path().to_path_buf();
    match temporary.close() {
        Ok(()) => error,
        Err(cleanup) => io::Error::new(
            error.kind(),
            crate::trf!(
                "{error}; temporäre Datei {} konnte nicht entfernt werden: {cleanup}",
                "{error}; temporary file {} could not be removed: {cleanup}",
                path.display()
            ),
        ),
    }
}

/// `extra`: completed metadata blocks behind `STREAMINFO`, the last one with set end
/// identifier; empty for none. The MD5 checksum of the samples is only fixed at the end; the
/// header is therefore rewritten afterwards.
fn encode<R: Read + Seek, W: Write + Seek>(
    mut source: WavReader<R>,
    output: &mut W,
    frames: Range<u32>,
    extra: &[u8],
) -> io::Result<()> {
    let spec = source.spec();
    let channels = usize::from(spec.channels);
    if frames.start >= frames.end || frames.end > source.duration() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!(
                "Ungültiger PCM-Framebereich für die FLAC-Kodierung",
                "Invalid PCM frame range for the FLAC encoding"
            ),
        ));
    }
    let frame_count = (frames.end - frames.start) as usize;
    if spec.sample_format != SampleFormat::Int
        || spec.bits_per_sample != 16
        || !matches!(channels, 1 | 2)
        || frame_count == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!(
                "FLAC benötigt eine nichtleere 16-Bit-PCM-WAV-Datei mit ein oder zwei Kanälen",
                "FLAC needs a non-empty 16-bit PCM WAV file with one or two channels"
            ),
        ));
    }
    source.seek(frames.start)?;
    let mut config = Encoder::default();
    config.block_size = BLOCK_FRAMES;
    let config = config.into_verified().map_err(flac_error)?;
    let mut info = StreamInfo::new(spec.sample_rate as usize, channels, 16).map_err(flac_error)?;
    info.set_block_sizes(BLOCK_FRAMES, BLOCK_FRAMES)
        .map_err(flac_error)?;
    // RFC 9639 §8.2: zero denotes an unknown encoded frame size.
    info.set_frame_sizes(0, 0).map_err(flac_error)?;
    info.set_total_samples(frame_count);

    let start = output.stream_position()?;
    let header = stream_header(&info, extra)?;
    output.write_all(&header)?;

    let mut md5 = Context::new(16, channels);
    let mut bytes = ByteSink::new();
    let mut pcm = Vec::with_capacity(BLOCK_FRAMES * channels);
    let mut frame = FrameBuf::with_size(channels, BLOCK_FRAMES).map_err(flac_error)?;
    let mut samples = source.samples::<i16>();
    for (number, start) in (0..frame_count).step_by(BLOCK_FRAMES).enumerate() {
        let count = (frame_count - start).min(BLOCK_FRAMES) * channels;
        pcm.clear();
        for _ in 0..count {
            let sample = samples
                .next()
                .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
            pcm.push(i32::from(sample.map_err(wav_error)?));
        }
        (&mut frame, &mut md5)
            .fill_interleaved(&pcm)
            .map_err(flac_error)?;
        let encoded =
            flacenc::encode_fixed_size_frame(&config, &frame, number, &info).map_err(flac_error)?;
        bytes.clear();
        encoded.write(&mut bytes).map_err(flac_error)?;
        output.write_all(bytes.as_slice())?;
    }
    info.set_md5_digest(&md5.md5_digest());
    let complete = stream_header(&info, extra)?;
    if complete.len() != header.len() {
        return Err(flac_error(crate::tr!(
            "Stream-Kopf hat die Länge geändert",
            "Stream header changed its length"
        )));
    }
    let end = output.stream_position()?;
    output.seek(io::SeekFrom::Start(start))?;
    output.write_all(&complete)?;
    output.seek(io::SeekFrom::Start(end))?;
    Ok(())
}

/// “fLaC”, `STREAMINFO` and `extra`.
fn stream_header(info: &StreamInfo, extra: &[u8]) -> io::Result<Vec<u8>> {
    let mut bytes = ByteSink::new();
    Stream::with_stream_info(info.clone())
        .write(&mut bytes)
        .map_err(flac_error)?;
    let mut header = bytes.as_slice().to_vec();
    if !extra.is_empty() {
        // Delete STREAMINFO end marks because further blocks follow (RFC 9639, Section 8.1).
        match header.get_mut(..5) {
            Some([b'f', b'L', b'a', b'C', flag @ 0x80]) => *flag = 0,
            _ => {
                return Err(flac_error(crate::tr!(
                    "unerwarteter Stream-Kopf",
                    "unexpected stream header"
                )))
            }
        }
        header.extend_from_slice(extra);
    }
    Ok(header)
}

fn wav_error(error: hound::Error) -> io::Error {
    match error {
        hound::Error::IoError(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

fn flac_error(error: impl std::fmt::Debug) -> io::Error {
    io::Error::other(crate::trf!(
        "FLAC-Kodierung: {error:?}",
        "FLAC encoding: {error:?}"
    ))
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
    use std::io::{Seek, SeekFrom};

    #[test]
    fn converts_pcm_losslessly_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.wav");
        let output = dir.path().join("output.flac");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let samples: Vec<i16> = (0..8200).map(|i| (i as i16).wrapping_mul(997)).collect();
        let mut writer = hound::WavWriter::create(&input, spec).unwrap();
        for &sample in &samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        convert_wav(&input, &output).unwrap();
        let mut reader = claxon::FlacReader::open(&output).unwrap();
        assert_eq!(reader.streaminfo().sample_rate, spec.sample_rate);
        assert_eq!(reader.streaminfo().channels, 2);
        assert_eq!(reader.streaminfo().min_frame_size, None);
        assert_eq!(reader.streaminfo().max_frame_size, None);
        let decoded: Vec<_> = reader.samples().collect::<Result<_, _>>().unwrap();
        assert!(decoded.into_iter().eq(samples.into_iter().map(i32::from)));
        let original = std::fs::read(&output).unwrap();
        assert_eq!(
            convert_wav(&input, &output).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&output).unwrap(), original);
    }

    #[test]
    fn invalid_input_never_publishes_output() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("invalid.wav");
        let output = dir.path().join("output.flac");
        std::fs::write(&input, b"invalid").unwrap();
        assert!(convert_wav(&input, &output).is_err());
        assert!(!output.exists());
        let mut writer = hound::WavWriter::create(
            &input,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..100 {
            writer.write_sample(4_i16).unwrap();
        }
        writer.finalize().unwrap();
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap();
        file.set_len(file.metadata().unwrap().len() - 3).unwrap();
        drop(file);
        assert!(convert_wav(&input, &output).is_err());
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn verification_failure_never_publishes_or_leaves_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.wav");
        let other = dir.path().join("other.wav");
        let output = dir.path().join("output.flac");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&source, spec).unwrap();
        for _ in 0..8194 {
            wav.write_sample(1_i16).unwrap();
        }
        wav.finalize().unwrap();
        for changed in [0, 4097, 8193] {
            let mut wav = hound::WavWriter::create(&other, spec).unwrap();
            for index in 0..8194 {
                wav.write_sample(if index == changed { 2_i16 } else { 1_i16 })
                    .unwrap();
            }
            wav.finalize().unwrap();
            let mut temporary = Temporary::new_in(dir.path()).unwrap();
            let wav = WavReader::open(&other).unwrap();
            encode(wav, temporary.as_file_mut(), 0..4097, &[]).unwrap();
            let error = verify_and_publish(&source, &output, temporary, 0..4097, &Tags::default())
                .unwrap_err();
            assert!(error.to_string().contains("audio data"));
            assert!(!output.exists());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        }

        let mut wav = hound::WavWriter::create(
            &other,
            hound::WavSpec {
                sample_rate: 44_100,
                ..spec
            },
        )
        .unwrap();
        for _ in 0..8194 {
            wav.write_sample(1_i16).unwrap();
        }
        wav.finalize().unwrap();
        let mut temporary = Temporary::new_in(dir.path()).unwrap();
        encode(
            WavReader::open(&other).unwrap(),
            temporary.as_file_mut(),
            0..4097,
            &[],
        )
        .unwrap();
        let error =
            verify_and_publish(&source, &output, temporary, 0..4097, &Tags::default()).unwrap_err();
        assert!(error.to_string().contains("format"));
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        for (offset, part) in [(11, "format"), (14, "format"), (17, "format"), (26, "MD5")] {
            let mut temporary = Temporary::new_in(dir.path()).unwrap();
            encode(
                WavReader::open(&source).unwrap(),
                temporary.as_file_mut(),
                0..4097,
                &[],
            )
            .unwrap();
            temporary
                .as_file_mut()
                .seek(SeekFrom::Start(offset))
                .unwrap();
            temporary.as_file_mut().write_all(&[1]).unwrap();
            let error = verify_and_publish(&source, &output, temporary, 0..4097, &Tags::default())
                .unwrap_err();
            assert!(error.to_string().contains(part), "{offset}: {error}");
            assert!(!output.exists());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        }

        let mut temporary = Temporary::new_in(dir.path()).unwrap();
        let wav = WavReader::open(&source).unwrap();
        encode(wav, temporary.as_file_mut(), 0..4097, &[]).unwrap();
        let length = temporary.as_file().metadata().unwrap().len();
        temporary.as_file().set_len(length - 1).unwrap();
        assert!(
            verify_and_publish(&source, &output, temporary, 0..4097, &Tags::default()).is_err()
        );
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn converts_exact_frame_range_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.wav");
        let output = dir.path().join("output.flac");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let samples: Vec<i16> = (0..10000).map(|i| (i as i16).wrapping_mul(997)).collect();
        let mut writer = hound::WavWriter::create(&input, spec).unwrap();
        for &sample in &samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();

        for range in [0..1, 1..4099, 4999..5000] {
            convert_wav_range(&input, &output, range.clone()).unwrap();
            let mut reader = claxon::FlacReader::open(&output).unwrap();
            assert_eq!(
                reader.streaminfo().samples,
                Some(u64::from(range.end - range.start))
            );
            let decoded: Vec<_> = reader.samples().collect::<Result<_, _>>().unwrap();
            assert!(decoded.into_iter().eq(samples
                [range.start as usize * 2..range.end as usize * 2]
                .iter()
                .copied()
                .map(i32::from)));
            let original = std::fs::read(&output).unwrap();
            assert_eq!(
                convert_wav_range(&input, &output, range)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(std::fs::read(&output).unwrap(), original);
            std::fs::remove_file(&output).unwrap();
        }
        for range in [0..0, Range { start: 7, end: 6 }, 0..5001, 5000..5001] {
            assert_eq!(
                convert_wav_range(&input, &output, range)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(!output.exists());
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn range_verification_checks_only_requested_samples() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.wav");
        let other = dir.path().join("other.wav");
        let output = dir.path().join("output.flac");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        for (path, changed) in [(&source, None), (&other, Some(4))] {
            let mut wav = hound::WavWriter::create(path, spec).unwrap();
            for index in 0..12 {
                wav.write_sample(if Some(index) == changed { 2_i16 } else { 1_i16 })
                    .unwrap();
            }
            wav.finalize().unwrap();
        }
        let mut temporary = Temporary::new_in(dir.path()).unwrap();
        encode(
            WavReader::open(&other).unwrap(),
            temporary.as_file_mut(),
            1..4,
            &[],
        )
        .unwrap();
        let error =
            verify_and_publish(&source, &output, temporary, 1..4, &Tags::default()).unwrap_err();
        assert!(error.to_string().contains("audio data"));
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn tagged_flac_keeps_the_audio_and_carries_the_tags() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.wav");
        let output = dir.path().join("output.flac");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let samples: Vec<i16> = (0..9000).map(|i| (i as i16).wrapping_mul(613)).collect();
        let mut writer = hound::WavWriter::create(&input, spec).unwrap();
        for &sample in &samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        let mut cover = Vec::new();
        image::RgbImage::from_pixel(4, 4, image::Rgb([1, 2, 3]))
            .write_to(
                &mut std::io::Cursor::new(&mut cover),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let tags = Tags {
            title: Some("Track".into()),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            year: Some("2005".into()),
            cover: Some(cover),
            ..Tags::default()
        };
        convert_wav_tagged(&input, &output, Some(100..4100), &tags).unwrap();
        let mut reader = claxon::FlacReader::open(&output).unwrap();
        assert_eq!(reader.get_tag("TITLE").collect::<Vec<_>>(), ["Track"]);
        assert_eq!(reader.get_tag("ARTIST").collect::<Vec<_>>(), ["Artist"]);
        assert_eq!(reader.get_tag("ALBUM").collect::<Vec<_>>(), ["Album"]);
        let decoded: Vec<_> = reader.samples().collect::<Result<_, _>>().unwrap();
        assert!(decoded
            .into_iter()
            .eq(samples[200..8200].iter().map(|&s| i32::from(s))));
        assert!(std::fs::read(&output)
            .unwrap()
            .windows(10)
            .any(|w| w == b"image/jpeg"));
    }
}
