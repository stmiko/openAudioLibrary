#![forbid(unsafe_code)]

use std::{
    io::{self, BufWriter, Read, Seek, Write},
    ops::Range,
    path::Path,
};

use flacenc::{
    bitsink::ByteSink,
    component::{BitRepr, Stream, StreamInfo},
    config::Encoder,
    error::Verify,
    source::{Fill, FrameBuf},
};
use hound::{SampleFormat, WavReader};

use crate::audio_tags::Tags;
use tempfile::NamedTempFile;

const BLOCK_FRAMES: usize = 4096;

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

/// Wie [`convert_wav_range`], ohne Bereich die ganze WAV; schreibt `tags` als
/// Metadatenblöcke hinter `STREAMINFO`.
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
            "Ungültiger PCM-Framebereich für die FLAC-Ausgabe",
        ));
    }
    let directory = output
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "FLAC-Ziel ohne Verzeichnis"))?;
    let mut temporary = NamedTempFile::new_in(directory)?;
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
    verify_and_publish(input, output, temporary, frames)
}

fn verify_and_publish(
    input: &Path,
    output: &Path,
    temporary: NamedTempFile,
    frames: Range<u32>,
) -> io::Result<()> {
    if let Err(error) = verify(input, &temporary, frames) {
        return Err(cleanup(error, temporary));
    }
    if let Err(error) = temporary.persist_noclobber(output) {
        return Err(cleanup(error.error, error.file));
    }
    Ok(())
}

fn verify(input: &Path, temporary: &NamedTempFile, range: Range<u32>) -> io::Result<()> {
    let mut source = WavReader::open(input).map_err(wav_error)?;
    let spec = source.spec();
    if range.start >= range.end || range.end > source.duration() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "FLAC-Prüfung: PCM-Framebereich liegt außerhalb der WAV",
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
        || info.md5sum != [0; 16]
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "FLAC-Prüfung: Format oder Framezahl stimmt nicht mit der WAV überein",
        ));
    }

    let sample_count = usize::try_from(frames * u64::from(spec.channels)).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "FLAC-Prüfung: zu viele Samples")
    })?;
    let mut wav_samples = source.samples::<i16>().take(sample_count);
    let mut flac_samples = decoded.samples();
    let mut samples_read = 0_u64;
    loop {
        match (wav_samples.next(), flac_samples.next()) {
            (None, None) => break,
            (Some(wav), Some(flac)) => {
                if i32::from(wav.map_err(wav_error)?) != flac.map_err(verification_error)? {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "FLAC-Prüfung: Audiodaten stimmen nicht mit der WAV überein",
                    ));
                }
                samples_read += 1;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "FLAC-Prüfung: Samplezahl stimmt nicht mit der WAV überein",
                ));
            }
        }
    }
    if samples_read != frames * u64::from(spec.channels) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "FLAC-Prüfung: gelesene Samplezahl stimmt nicht mit der Framezahl überein",
        ));
    }
    Ok(())
}

fn verification_error(error: claxon::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("FLAC-Prüfung: {error}"))
}

fn cleanup(error: io::Error, temporary: NamedTempFile) -> io::Error {
    let path = temporary.path().to_path_buf();
    match temporary.close() {
        Ok(()) => error,
        Err(cleanup) => io::Error::new(
            error.kind(),
            format!(
                "{error}; temporäre Datei {} konnte nicht entfernt werden: {cleanup}",
                path.display()
            ),
        ),
    }
}

/// `extra`: fertige Metadatenblöcke hinter `STREAMINFO`, der letzte mit
/// gesetztem Endkennzeichen; leer für keine.
fn encode<R: Read + Seek, W: Write>(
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
            "Ungültiger PCM-Framebereich für die FLAC-Kodierung",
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
            "FLAC benötigt eine nichtleere 16-Bit-PCM-WAV-Datei mit ein oder zwei Kanälen",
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

    let mut bytes = ByteSink::new();
    Stream::with_stream_info(info.clone())
        .write(&mut bytes)
        .map_err(flac_error)?;
    let mut header = bytes.as_slice().to_vec();
    if !extra.is_empty() {
        // „fLaC“, dann der Kopf von STREAMINFO: Endkennzeichen löschen, weil
        // weitere Blöcke folgen (RFC 9639, Abschnitt 8.1).
        if header.get(..4) != Some(b"fLaC".as_slice()) || header.get(4) != Some(&0x80) {
            return Err(flac_error("unerwarteter Stream-Kopf"));
        }
        header[4] = 0;
        header.extend_from_slice(extra);
    }
    output.write_all(&header)?;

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
        frame.fill_interleaved(&pcm).map_err(flac_error)?;
        let encoded =
            flacenc::encode_fixed_size_frame(&config, &frame, number, &info).map_err(flac_error)?;
        bytes.clear();
        encoded.write(&mut bytes).map_err(flac_error)?;
        output.write_all(bytes.as_slice())?;
    }
    Ok(())
}

fn wav_error(error: hound::Error) -> io::Error {
    match error {
        hound::Error::IoError(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

fn flac_error(error: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("FLAC-Kodierung: {error:?}"))
}

#[cfg(test)]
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
            let mut temporary = NamedTempFile::new_in(dir.path()).unwrap();
            let wav = WavReader::open(&other).unwrap();
            encode(wav, temporary.as_file_mut(), 0..4097, &[]).unwrap();
            let error = verify_and_publish(&source, &output, temporary, 0..4097).unwrap_err();
            assert!(error.to_string().contains("Audiodaten"));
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
        let mut temporary = NamedTempFile::new_in(dir.path()).unwrap();
        encode(
            WavReader::open(&other).unwrap(),
            temporary.as_file_mut(),
            0..4097,
            &[],
        )
        .unwrap();
        let error = verify_and_publish(&source, &output, temporary, 0..4097).unwrap_err();
        assert!(error.to_string().contains("Format"));
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        for offset in [11, 14, 17, 26] {
            let mut temporary = NamedTempFile::new_in(dir.path()).unwrap();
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
            let error = verify_and_publish(&source, &output, temporary, 0..4097).unwrap_err();
            assert!(error.to_string().contains("Format"));
            assert!(!output.exists());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        }

        let mut temporary = NamedTempFile::new_in(dir.path()).unwrap();
        let wav = WavReader::open(&source).unwrap();
        encode(wav, temporary.as_file_mut(), 0..4097, &[]).unwrap();
        let length = temporary.as_file().metadata().unwrap().len();
        temporary.as_file().set_len(length - 1).unwrap();
        assert!(verify_and_publish(&source, &output, temporary, 0..4097).is_err());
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
        let mut temporary = NamedTempFile::new_in(dir.path()).unwrap();
        encode(
            WavReader::open(&other).unwrap(),
            temporary.as_file_mut(),
            1..4,
            &[],
        )
        .unwrap();
        let error = verify_and_publish(&source, &output, temporary, 1..4).unwrap_err();
        assert!(error.to_string().contains("Audiodaten"));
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
            title: Some("Titel".into()),
            artist: Some("Künstler".into()),
            album: Some("Album".into()),
            year: Some("2005".into()),
            cover: Some(cover),
        };
        convert_wav_tagged(&input, &output, Some(100..4100), &tags).unwrap();
        let mut reader = claxon::FlacReader::open(&output).unwrap();
        assert_eq!(reader.get_tag("TITLE").collect::<Vec<_>>(), ["Titel"]);
        assert_eq!(reader.get_tag("ARTIST").collect::<Vec<_>>(), ["Künstler"]);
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
