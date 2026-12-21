//! Vorbis comments (FLAC `VORBIS_COMMENT`, Ogg Vorbis, Ogg Opus) and the image block in FLAC
//! format.
//!
//! Structure of the comment block according to <https://xiph.org/vorbis/doc/v-comment.html>,
//! section “Structure”: length and text of the manufacturer, number, then per comment length
//! and “NAME=value”; all numbers 32 bit Little Endian (RFC 9639, section 5). Field names are
//! without distinction of upper and lower case and may occur several times (ibid., “Field
//! names”). Bytes behind the list (frame bit at Vorbis, additional data at Opus according to
//! RFC 7845, Section 5.2) remain unchanged.

#![forbid(unsafe_code)]

use std::io;

use super::fields::{clean, invalid, join_values, Changes, Field, Fields, Picture, FRONT_COVER};
use crate::tr;

/// Field names from the list under <https://xiph.org/vorbis/doc/v-comment.html>. Measured:
/// ffmpeg writes the comment as `DESCRIPTION` and the track number as `TRACKNUMBER=3/12`.
fn name(field: Field) -> &'static str {
    match field {
        Field::Title => "TITLE",
        Field::Artist => "ARTIST",
        Field::Album => "ALBUM",
        Field::Year => "DATE",
        Field::Track => "TRACKNUMBER",
        Field::Genre => "GENRE",
        Field::Comment => "DESCRIPTION",
    }
}

/// Cover in Ogg comments: a base64-encoded FLAC-`PICTURE` block
/// (<https://wiki.xiph.org/VorbisComment>, “cover art”).
const PICTURE_FIELD: &str = "METADATA_BLOCK_PICTURE";

fn le32(bytes: &[u8], at: usize) -> Option<usize> {
    let word: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
    usize::try_from(u32::from_le_bytes(word)).ok()
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let word: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(word))
}

fn len32(length: usize) -> io::Result<[u8; 4]> {
    u32::try_from(length)
        .map(u32::to_le_bytes)
        .map_err(|_| invalid(tr!("Kommentar ist zu groß", "Comment is too large")))
}

/// Comment block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comments {
    vendor: Vec<u8>,
    entries: Vec<Vec<u8>>,
    /// Bytes behind the list.
    rest: Vec<u8>,
}

impl Comments {
    /// # Errors
    ///
    /// Length indications point behind the end of the block.
    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        let broken = || {
            invalid(tr!(
                "Kommentarblock ist beschädigt",
                "Comment block is damaged"
            ))
        };
        let vendor_len = le32(bytes, 0).ok_or_else(broken)?;
        let vendor = bytes.get(4..4 + vendor_len).ok_or_else(broken)?.to_vec();
        let mut at = 4 + vendor_len;
        let count = le32(bytes, at).ok_or_else(broken)?;
        at += 4;
        let mut entries = Vec::new();
        for _ in 0..count {
            let length = le32(bytes, at).ok_or_else(broken)?;
            let entry = bytes.get(at + 4..at + 4 + length).ok_or_else(broken)?;
            entries.push(entry.to_vec());
            at += 4 + length;
        }
        let rest = bytes.get(at..).unwrap_or_default().to_vec();
        Ok(Comments {
            vendor,
            entries,
            rest,
        })
    }

    /// Empty block for files without comments.
    pub fn empty(vendor: &str, rest: Vec<u8>) -> Self {
        Comments {
            vendor: vendor.as_bytes().to_vec(),
            entries: Vec::new(),
            rest,
        }
    }

    /// # Errors
    ///
    /// An entry is longer than 2^32 - 1 byte.
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&len32(self.vendor.len())?);
        bytes.extend_from_slice(&self.vendor);
        bytes.extend_from_slice(&len32(self.entries.len())?);
        for entry in &self.entries {
            bytes.extend_from_slice(&len32(entry.len())?);
            bytes.extend_from_slice(entry);
        }
        bytes.extend_from_slice(&self.rest);
        Ok(bytes)
    }

    fn named<'a>(entry: &'a [u8], wanted: &str) -> Option<&'a [u8]> {
        let split = entry.iter().position(|&b| b == b'=')?;
        let (key, value) = entry.split_at_checked(split)?;
        key.eq_ignore_ascii_case(wanted.as_bytes())
            .then(|| value.get(1..))
            .flatten()
    }

    fn values(&self, wanted: &str) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|entry| Self::named(entry, wanted))
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .collect()
    }

    /// Text fields; the cover sets the caller.
    pub fn fields(&self) -> Fields {
        let mut fields = Fields::default();
        for field in Field::ALL {
            fields.set(field, join_values(self.values(name(field))));
        }
        fields
    }

    /// Images from `METADATA_BLOCK_PICTURE` as (entry, image type, image).
    pub fn pictures(&self) -> Vec<(usize, u32, Picture)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let value = Self::named(entry, PICTURE_FIELD)?;
                let body = base64_decode(value)?;
                let (kind, picture) = parse_picture(&body)?;
                Some((index, kind, picture))
            })
            .collect()
    }

    fn set_value(&mut self, wanted: &str, value: Option<&str>) {
        self.entries
            .retain(|entry| Self::named(entry, wanted).is_none());
        if let Some(value) = value.and_then(clean) {
            self.entries.push(format!("{wanted}={value}").into_bytes());
        }
    }

    /// Take over the text changes. Each modified field replaces all entries with its name.
    pub fn apply_text(&mut self, changes: &Changes) {
        for (field, value) in &changes.text {
            self.set_value(name(*field), value.as_deref());
        }
    }

    /// Replace or remove the displayed cover in Ogg comments. `shown` is the entry of the
    /// displayed image.
    ///
    /// # Errors
    ///
    /// Cannot write the new image.
    pub fn apply_cover(&mut self, shown: Option<usize>, cover: Option<&Picture>) -> io::Result<()> {
        let new = match cover {
            Some(picture) => Some(
                format!(
                    "{PICTURE_FIELD}={}",
                    base64_encode(&picture_block(FRONT_COVER, picture)?)
                )
                .into_bytes(),
            ),
            None => None,
        };
        match (shown.filter(|&index| index < self.entries.len()), new) {
            (Some(index), Some(new)) => {
                if let Some(entry) = self.entries.get_mut(index) {
                    *entry = new;
                }
            }
            (Some(index), None) => {
                self.entries.remove(index);
            }
            (None, Some(new)) => self.entries.push(new),
            (None, None) => {}
        }
        Ok(())
    }
}

/// FLAC-`PICTURE` block (RFC 9639, Section 8.8): image type, MIME type, description, width,
/// height, color depth, palette size, image data; all numbers 32 bit Big Endian.
pub fn parse_picture(body: &[u8]) -> Option<(u32, Picture)> {
    let kind = be32(body, 0)?;
    let mime_len = usize::try_from(be32(body, 4)?).ok()?;
    let mime = body.get(8..8 + mime_len)?;
    let description_at = 8 + mime_len;
    let description_len = usize::try_from(be32(body, description_at)?).ok()?;
    let data_at = description_at + 4 + description_len + 16;
    let data_len = usize::try_from(be32(body, data_at)?).ok()?;
    let data = body.get(data_at + 4..data_at + 4 + data_len)?;
    Some((kind, Picture::from_tag(mime, data)?))
}

/// # Errors
///
/// The image header is not readable or the image is too large.
pub fn picture_block(kind: u32, picture: &Picture) -> io::Result<Vec<u8>> {
    let (width, height, depth) = picture.dimensions()?;
    let mime = picture.kind.mime().as_bytes();
    let length = u32::try_from(picture.data.len())
        .map_err(|_| invalid(tr!("Das Bild ist zu groß", "The image is too large")))?;
    let mut body = Vec::with_capacity(picture.data.len() + 64);
    body.extend_from_slice(&kind.to_be_bytes());
    let mime_length = u32::try_from(mime.len())
        .map_err(|_| invalid(crate::tr!("MIME-Typ zu lang", "MIME type too long")))?;
    body.extend_from_slice(&mime_length.to_be_bytes());
    body.extend_from_slice(mime);
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&width.to_be_bytes());
    body.extend_from_slice(&height.to_be_bytes());
    body.extend_from_slice(&depth.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(&length.to_be_bytes());
    body.extend_from_slice(&picture.data);
    Ok(body)
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 according to RFC 4648, Section 4, with `=` as a top-up and without line breaks as
/// <https://wiki.xiph.org/VorbisComment> requires.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let value = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for index in 0..4 {
            let digit = ALPHABET.get((value >> (18 - 6 * index)) as usize & 63);
            match (index <= chunk.len(), digit) {
                (true, Some(&digit)) => text.push(char::from(digit)),
                _ => text.push('='),
            }
        }
    }
    text
}

/// Counter to [`base64_encode`]; `None` for invalid text.
pub fn base64_decode(text: &[u8]) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let quads = text.len() / 4;
    for (number, quad) in text.chunks(4).enumerate() {
        let last = number + 1 == quads;
        let mut value = 0u32;
        let mut padding = 0;
        for &symbol in quad {
            let digit = if symbol == b'=' {
                padding += 1;
                0
            } else if padding > 0 {
                return None;
            } else {
                u32::try_from(ALPHABET.iter().position(|&a| a == symbol)?).ok()?
            };
            value = (value << 6) | digit;
        }
        if padding > 2 || (padding > 0 && !last) {
            return None;
        }
        let decoded = value.to_be_bytes();
        bytes.extend_from_slice(decoded.get(1..4 - padding)?);
    }
    Some(bytes)
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Test data with small values fixed in the tests"
)]
mod tests {
    use super::*;
    use crate::tag_editor::testdata::jpeg;

    fn block(entries: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(b"Lavf6");
        bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for entry in entries {
            bytes.extend_from_slice(&(entry.len() as u32).to_le_bytes());
            bytes.extend_from_slice(entry.as_bytes());
        }
        bytes
    }

    #[test]
    fn base64_matches_rfc_4648_examples() {
        // RFC 4648, Section 10.
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(plain.as_bytes()), coded);
            assert_eq!(base64_decode(coded.as_bytes()).unwrap(), plain.as_bytes());
        }
        for wrong in ["Zg=", "Z===", "Zg==Zg==", "Z!==", "Zm=v"] {
            assert_eq!(base64_decode(wrong.as_bytes()), None, "{wrong}");
        }
    }

    #[test]
    fn fields_are_read_case_insensitively_and_kept_otherwise() {
        // Field names as measured by ffmpeg.
        let bytes = block(&[
            "DESCRIPTION=A comment",
            "title=Test track",
            "artist=Artist",
            "artist=Second",
            "date=2001",
            "TRACKNUMBER=3/12",
            "genre=Pop",
            "encoder=Lavf63.16.100",
            "broken",
        ]);
        let mut with_rest = bytes.clone();
        with_rest.push(1);
        let comments = Comments::parse(&with_rest).unwrap();
        let fields = comments.fields();
        assert_eq!(fields.title.as_deref(), Some("Test track"));
        assert_eq!(fields.artist.as_deref(), Some("Artist; Second"));
        assert_eq!(fields.album, None);
        assert_eq!(fields.year.as_deref(), Some("2001"));
        assert_eq!(fields.track.as_deref(), Some("3/12"));
        assert_eq!(fields.genre.as_deref(), Some("Pop"));
        assert_eq!(fields.comment.as_deref(), Some("A comment"));
        assert_eq!(comments.to_bytes().unwrap(), with_rest);

        let mut changed = comments.clone();
        changed.apply_text(&Changes {
            text: vec![(Field::Artist, Some("New".into())), (Field::Genre, None)],
            cover: None,
        });
        let fields = changed.fields();
        assert_eq!(fields.artist.as_deref(), Some("New"));
        assert_eq!(fields.genre, None);
        assert_eq!(fields.title.as_deref(), Some("Test track"));
        let text = String::from_utf8_lossy(&changed.to_bytes().unwrap()).into_owned();
        assert!(text.contains("encoder=Lavf63.16.100"));
        assert!(text.contains("broken"));
        assert!(text.ends_with("ARTIST=New\u{1}"));
        assert!(!text.contains("Second"));
    }

    #[test]
    fn damaged_blocks_are_rejected() {
        let bytes = block(&["TITLE=a"]);
        for cut in [0, 3, 8, 12, bytes.len() - 1] {
            assert!(Comments::parse(&bytes[..cut]).is_err(), "{cut}");
        }
        let mut huge = bytes.clone();
        huge[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Comments::parse(&huge).is_err());
    }

    #[test]
    fn pictures_round_trip_through_comments() {
        let cover = jpeg();
        let mut comments = Comments::parse(&block(&["TITLE=a"])).unwrap();
        assert_eq!(comments.pictures(), Vec::<(usize, u32, Picture)>::new());
        comments.apply_cover(None, Some(&cover)).unwrap();
        let pictures = comments.pictures();
        assert_eq!(pictures.len(), 1);
        assert_eq!(pictures[0].0, 1);
        assert_eq!(pictures[0].1, FRONT_COVER);
        assert_eq!(pictures[0].2, cover);
        let block = picture_block(FRONT_COVER, &cover).unwrap();
        assert_eq!(&block[22..26], &3u32.to_be_bytes());
        assert_eq!(&block[26..30], &2u32.to_be_bytes());
        assert_eq!(&block[30..34], &24u32.to_be_bytes());
        comments.apply_cover(Some(1), None).unwrap();
        assert_eq!(comments.pictures(), Vec::<(usize, u32, Picture)>::new());
        assert_eq!(comments.fields().title.as_deref(), Some("a"));
    }
}
