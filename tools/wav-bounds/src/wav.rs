//! Read headers and samples of a WAV file.
//!
//! Structure according to "Multimedia Programming Interface and Data Specifications 1.0"
//! (IBM/Microsoft, 1991), sections RIFF and WAVE: file = "RIFF", length, "WAVE", then
//! sections (identification, 4 bytes length little-endian, content, if the odd length is one
//! fill byte). The extension format `WAVE_FORMAT_EXTENSIBLE` (0xFFFE) follows the Microsoft
//! documentation for `WAVEFORMATEXTENSIBLE`: `cbSize` = 22, then `wValidBitsPerSample`,
//! `dwChannelMask` and the `SubFormat` GUID, whose first two bytes carry the actual format
//! (`KSDATAFORMAT_SUBTYPE_PCM` = 1, `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` = 3).

use std::io::{self, Read, Seek, SeekFrom};

const FORMAT_PCM: u16 = 1;
const FORMAT_FLOAT: u16 = 3;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Memory form of a single sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    /// Integer with 8 (unsigned), 16, 24 or 32 bits.
    Int(u16),
    /// 32-bit or 64-bit floating point.
    Float(u16),
}

impl SampleFormat {
    fn bytes(self) -> usize {
        match self {
            SampleFormat::Int(bits) | SampleFormat::Float(bits) => usize::from(bits / 8),
        }
    }
}

/// Format and position of the audio data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavInfo {
    /// Number of channels.
    pub channels: u16,
    /// sampling rate in Hz.
    pub rate: u32,
    /// Storage form of the samples.
    pub format: SampleFormat,
    /// Bytes per frame (all channels of a time).
    pub block_align: u16,
    /// Position of the first data byte in the file.
    pub data_offset: u64,
    /// Length of audio data in bytes, limited to file size.
    pub data_len: u64,
    /// Length reported by the header if it exceeds the file size.
    pub declared_len: Option<u64>,
}

impl WavInfo {
    /// Number of complete frames in the audio data.
    #[must_use]
    pub fn frames(&self) -> u64 {
        self.data_len / u64::from(self.block_align)
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let raw = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([*raw.first()?, *raw.get(1)?]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

fn parse_fmt(body: &[u8]) -> io::Result<(u16, u32, u16, SampleFormat)> {
    let short = || invalid("fmt chunk is too short");
    let tag = u16_at(body, 0).ok_or_else(short)?;
    let channels = u16_at(body, 2).ok_or_else(short)?;
    let rate = u32_at(body, 4).ok_or_else(short)?;
    let block_align = u16_at(body, 12).ok_or_else(short)?;
    let bits = u16_at(body, 14).ok_or_else(short)?;

    let tag = if tag == FORMAT_EXTENSIBLE {
        // SubFormat GUID starts at Byte 24 of the fmt content.
        u16_at(body, 24).ok_or_else(|| invalid("WAVE_FORMAT_EXTENSIBLE without SubFormat"))?
    } else {
        tag
    };
    let format = match (tag, bits) {
        (FORMAT_PCM, 8 | 16 | 24 | 32) => SampleFormat::Int(bits),
        (FORMAT_FLOAT, 32 | 64) => SampleFormat::Float(bits),
        _ => {
            return Err(invalid(format!(
                "unsupported format {tag} with {bits} bits"
            )))
        }
    };
    if channels == 0 || rate == 0 {
        return Err(invalid("channel count or sample rate is 0"));
    }
    if usize::from(block_align) != usize::from(channels) * format.bytes() {
        return Err(invalid(format!(
            "block size {block_align} does not match {channels} channels with {bits} bits"
        )));
    }
    Ok((channels, rate, block_align, format))
}

/// Read the header until the start of the data section.
///
/// # Errors
///
/// Read error, no RIFF/WAVE file, missing or incorrect fmt/data section and unsupported
/// formats.
pub fn read_header<R: Read + Seek>(reader: &mut R) -> io::Result<WavInfo> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;

    let mut riff = [0u8; 12];
    reader.read_exact(&mut riff)?;
    if riff.get(0..4) != Some(b"RIFF".as_slice()) || riff.get(8..12) != Some(b"WAVE".as_slice()) {
        return Err(invalid("not a RIFF/WAVE file"));
    }

    let mut fmt = None;
    let mut position = 12u64;
    loop {
        let mut head = [0u8; 8];
        reader.read_exact(&mut head).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                invalid("data chunk missing")
            } else {
                error
            }
        })?;
        let size = u64::from(u32_at(&head, 4).ok_or_else(|| invalid("chunk header incomplete"))?);
        let id = head.get(0..4).unwrap_or_default();
        position += 8;

        if id == b"fmt " {
            let len = usize::try_from(size).map_err(|_| invalid("fmt chunk too large"))?;
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body)?;
            fmt = Some(parse_fmt(&body)?);
        } else if id == b"data" {
            let (channels, rate, block_align, format) =
                fmt.ok_or_else(|| invalid("data chunk comes before the fmt chunk"))?;
            let available = file_len.saturating_sub(position);
            let declared_len = (size > available).then_some(size);
            return Ok(WavInfo {
                channels,
                rate,
                format,
                block_align,
                data_offset: position,
                data_len: size.min(available),
                declared_len,
            });
        } else {
            reader.seek(SeekFrom::Current(
                i64::try_from(size).map_err(|_| invalid("chunk too large"))?,
            ))?;
        }
        position += size;
        if size % 2 == 1 {
            reader.seek(SeekFrom::Current(1))?;
            position += 1;
        }
    }
}

/// Converts a sample to the range -1.0 to 1.0.
#[must_use]
pub fn decode(format: SampleFormat, raw: &[u8]) -> Option<f64> {
    let value = match format {
        SampleFormat::Int(8) => (f64::from(*raw.first()?) - 128.0) / 128.0,
        SampleFormat::Int(16) => f64::from(i16::from_le_bytes(raw.try_into().ok()?)) / 32_768.0,
        SampleFormat::Int(24) => {
            let wide = [0, *raw.first()?, *raw.get(1)?, *raw.get(2)?];
            // The three bytes land in the upper 24 bits; the shift to the right takes over
            // the sign.
            f64::from(i32::from_le_bytes(wide) >> 8) / 8_388_608.0
        }
        SampleFormat::Int(32) => {
            f64::from(i32::from_le_bytes(raw.try_into().ok()?)) / 2_147_483_648.0
        }
        SampleFormat::Float(32) => f64::from(f32::from_le_bytes(raw.try_into().ok()?)),
        SampleFormat::Float(64) => f64::from_le_bytes(raw.try_into().ok()?),
        _ => return None,
    };
    Some(value)
}

/// The length of a sample in bytes.
#[must_use]
pub fn sample_bytes(format: SampleFormat) -> usize {
    format.bytes()
}

#[cfg(test)]
pub mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::cast_possible_truncation,
        missing_docs
    )]

    use super::*;
    use std::io::Cursor;

    /// Builds a WAV file in memory. `extra` is inserted as an additional section before
    /// "data".
    #[must_use]
    pub fn build(
        tag: u16,
        channels: u16,
        rate: u32,
        bits: u16,
        extra: Option<(&[u8; 4], &[u8])>,
        data: &[u8],
    ) -> Vec<u8> {
        let block = channels * (bits / 8);
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
        fmt.extend_from_slice(&block.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        if tag == FORMAT_EXTENSIBLE {
            fmt.extend_from_slice(&22u16.to_le_bytes());
            fmt.extend_from_slice(&bits.to_le_bytes());
            fmt.extend_from_slice(&3u32.to_le_bytes());
            // KSDATAFORMAT_SUBTYPE_PCM: 00000001-0000-0010-8000-00aa00389b71
            fmt.extend_from_slice(&[
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
                0x9B, 0x71,
            ]);
        }
        let mut body = b"WAVE".to_vec();
        for (id, content) in [(b"fmt ", fmt.as_slice())].into_iter().chain(extra) {
            body.extend_from_slice(id);
            body.extend_from_slice(&(content.len() as u32).to_le_bytes());
            body.extend_from_slice(content);
            if content.len() % 2 == 1 {
                body.push(0);
            }
        }
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file.extend_from_slice(&body);
        file
    }

    #[test]
    fn reads_plain_pcm_header() {
        let file = build(FORMAT_PCM, 2, 48_000, 16, None, &[0; 40]);
        let info = read_header(&mut Cursor::new(file)).unwrap();
        assert_eq!(info.channels, 2);
        assert_eq!(info.rate, 48_000);
        assert_eq!(info.format, SampleFormat::Int(16));
        assert_eq!(info.data_offset, 44);
        assert_eq!(info.frames(), 10);
        assert_eq!(info.declared_len, None);
    }

    #[test]
    fn skips_other_chunks_including_padding_byte() {
        let file = build(
            FORMAT_FLOAT,
            1,
            44_100,
            32,
            Some((b"LIST", b"abc")),
            &[0; 8],
        );
        let info = read_header(&mut Cursor::new(file)).unwrap();
        // 12 RIFF + 8+16 fmt + 8+3+1 LIST + 8 data header
        assert_eq!(info.data_offset, 56);
        assert_eq!(info.format, SampleFormat::Float(32));
        assert_eq!(info.frames(), 2);
    }

    #[test]
    fn reads_extensible_format() {
        let file = build(FORMAT_EXTENSIBLE, 2, 96_000, 24, None, &[0; 12]);
        let info = read_header(&mut Cursor::new(file)).unwrap();
        assert_eq!(info.format, SampleFormat::Int(24));
        assert_eq!(info.frames(), 2);
    }

    #[test]
    fn data_length_beyond_file_end_is_limited() {
        let mut file = build(FORMAT_PCM, 1, 8_000, 16, None, &[0; 10]);
        // Set the length field of the data section to 1000
        file[40..44].copy_from_slice(&1000u32.to_le_bytes());
        let info = read_header(&mut Cursor::new(file)).unwrap();
        assert_eq!(info.data_len, 10);
        assert_eq!(info.declared_len, Some(1000));
    }

    #[test]
    fn rejects_broken_files() {
        assert!(read_header(&mut Cursor::new(b"RIFX0000WAVE".to_vec())).is_err());
        assert!(read_header(&mut Cursor::new(Vec::new())).is_err());
        let mut no_data = build(FORMAT_PCM, 1, 8_000, 16, None, &[]);
        no_data.truncate(36);
        assert!(read_header(&mut Cursor::new(no_data)).is_err());
        assert!(read_header(&mut Cursor::new(build(FORMAT_PCM, 1, 8_000, 12, None, &[]))).is_err());
        assert!(read_header(&mut Cursor::new(build(FORMAT_PCM, 0, 8_000, 16, None, &[]))).is_err());
        assert!(read_header(&mut Cursor::new(build(2, 1, 8_000, 16, None, &[]))).is_err());
    }

    #[test]
    fn decodes_limits_of_every_format() {
        assert_eq!(decode(SampleFormat::Int(8), &[0]), Some(-1.0));
        assert_eq!(decode(SampleFormat::Int(8), &[128]), Some(0.0));
        assert_eq!(
            decode(SampleFormat::Int(16), &i16::MIN.to_le_bytes()),
            Some(-1.0)
        );
        assert_eq!(
            decode(SampleFormat::Int(16), &16_384i16.to_le_bytes()),
            Some(0.5)
        );
        assert_eq!(
            decode(SampleFormat::Int(24), &[0x00, 0x00, 0x80]),
            Some(-1.0)
        );
        assert_eq!(
            decode(SampleFormat::Int(24), &[0x00, 0x00, 0x40]),
            Some(0.5)
        );
        assert_eq!(
            decode(SampleFormat::Int(24), &[0xFF, 0xFF, 0xFF]),
            Some(-1.0 / 8_388_608.0)
        );
        assert_eq!(
            decode(SampleFormat::Int(32), &i32::MIN.to_le_bytes()),
            Some(-1.0)
        );
        assert_eq!(
            decode(SampleFormat::Float(32), &0.25f32.to_le_bytes()),
            Some(0.25)
        );
        assert_eq!(
            decode(SampleFormat::Float(64), &(-0.75f64).to_le_bytes()),
            Some(-0.75)
        );
        assert_eq!(decode(SampleFormat::Int(16), &[1]), None);
    }
}
