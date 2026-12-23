//! `ID3v2`.3 and `ID3v2`.4, front in MP3 and as `id3 ` chunk in WAV.
//!
//! Structure according to id3.org (read about the copy at mutagen-specs.readthedocs.io):
//! header from `ID3`, version, license plate and a "synchsafe" size (each byte 7 bits, v2.3
//! section 3.1). Frames have ten bytes header; the size is a normal 32-bit number in v2.3
//! (section 3.3), in v2.4 synchsafe (v2.4 structure, section 4). Frames that the editor does
//! not change are preserved byte by byte.

#![forbid(unsafe_code)]

use std::io;

use super::fields::{
    clean, invalid, join_values, shown_cover, Changes, Field, Fields, Picture, FRONT_COVER,
};
use crate::tr;

/// Maximum tag size to read. The header stores the size in 28 bits.
pub const MAX_TAG_BYTES: usize = (1 << 28) - 1;

fn synchsafe(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .fold(0usize, |size, &byte| (size << 7) | usize::from(byte & 0x7F))
}

fn to_synchsafe(size: usize) -> io::Result<[u8; 4]> {
    if size > MAX_TAG_BYTES {
        return Err(invalid(tr!("ID3-Tag ist zu groß", "ID3 tag is too large")));
    }
    let size = u32::try_from(size)
        .map_err(|_| invalid(tr!("ID3-Tag ist zu groß", "ID3 tag is too large")))?;
    // The lowest byte of any 7-bit group; `& 0x7F` leaves only 7 bits.
    Ok([3, 2, 1, 0].map(|shift| (size >> (7 * shift)).to_le_bytes()[0] & 0x7F))
}

/// Size of a tag from the first ten bytes, including the header. `None` if no `ID3v2` tag
/// starts there.
pub fn tag_size(header: &[u8]) -> Option<usize> {
    let [b'I', b'D', b'3', _, _, _, size @ ..] = header.get(..10)? else {
        return None;
    };
    Some(10 + synchsafe(size))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
    id: [u8; 4],
    flags: [u8; 2],
    body: Vec<u8>,
}

/// `ID3v2` tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    version: u8,
    flags: u8,
    frames: Vec<Frame>,
}

/// The framework that the editor writes.
fn frame_ids(field: Field, version: u8) -> &'static [&'static [u8; 4]] {
    match field {
        Field::Title => &[b"TIT2"],
        Field::Artist => &[b"TPE1"],
        Field::Album => &[b"TALB"],
        // ID3v2.4 replaces `TYER` with `TDRC` (v2.4 frame, clause 4.2.5).
        Field::Year if version == 4 => &[b"TDRC", b"TYER"],
        Field::Year => &[b"TYER", b"TDRC"],
        Field::Track => &[b"TRCK"],
        Field::Genre => &[b"TCON"],
        Field::Comment => &[b"COMM"],
    }
}

/// Text after coding byte: 0 ISO-8859-1, 1 UTF-16 with BOM, 2 UTF-16BE, 3 UTF-8 (v2.4
/// structure, Section 4). Multiple values (v2.4) are separated by zero signs.
fn decode(encoding: u8, bytes: &[u8]) -> Option<Vec<String>> {
    let utf16 = |bytes: &[u8], big: bool| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| {
                if big {
                    u16::from_be_bytes(pair)
                } else {
                    u16::from_le_bytes(pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    let text: String = match encoding {
        0 => bytes.iter().map(|&b| char::from(b)).collect(),
        1 => match bytes {
            [0xFE, 0xFF, rest @ ..] => utf16(rest, true),
            [0xFF, 0xFE, rest @ ..] => utf16(rest, false),
            _ => utf16(bytes, false),
        },
        2 => utf16(bytes, true),
        3 => String::from_utf8_lossy(bytes).into_owned(),
        _ => return None,
    };
    Some(
        text.split('\0')
            .map(|part| part.replace('\u{feff}', ""))
            .collect(),
    )
}

/// Length of a null-terminated text in the coding, with end characters.
fn terminated(encoding: u8, bytes: &[u8]) -> Option<usize> {
    if matches!(encoding, 1 | 2) {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .position(|pair| pair == &[0, 0])
            .map(|index| index * 2 + 2)
    } else {
        bytes.iter().position(|&b| b == 0).map(|index| index + 1)
    }
}

impl Tag {
    /// Empty `ID3v2`.3 tag for files without a tag.
    pub fn new() -> Self {
        Tag {
            version: 3,
            flags: 0,
            frames: Vec::new(),
        }
    }

    /// # Errors
    ///
    /// Skip tags outside versions 2.3 and 2.4 and tags with unsynchronization, extended
    /// headers, footers or frames extending past the tag. Editing them would require
    /// re-encoding the frames.
    pub fn parse(tag: &[u8]) -> io::Result<Self> {
        let Some(&[b'I', b'D', b'3', version, _, flags, ..]) = tag.get(..10) else {
            return Err(invalid(tr!("Kein ID3v2-Tag", "Not an ID3v2 tag")));
        };
        if !matches!(version, 3 | 4) {
            return Err(invalid(tr!(
                "Nur ID3v2.3 und ID3v2.4 werden bearbeitet",
                "Only ID3v2.3 and ID3v2.4 are edited"
            )));
        }
        // a: unsynchronisation, b: extended header, d (v2.4): footer.
        if flags & 0xC0 != 0 || (version == 4 && flags & 0x10 != 0) {
            return Err(invalid(
                tr!("ID3-Tags mit Unsynchronisation, erweitertem Kopf oder Fußzeile werden nicht bearbeitet", "ID3 tags with unsynchronisation, extended header or footer are not edited"),
            ));
        }
        let end =
            tag_size(tag).ok_or_else(|| invalid(tr!("Kein ID3v2-Tag", "Not an ID3v2 tag")))?;
        let frames_bytes = tag.get(10..end).ok_or_else(|| {
            invalid(crate::tr!(
                "ID3-Tag ist abgeschnitten",
                "ID3 tag is cut off"
            ))
        })?;
        let mut frames = Vec::new();
        let mut at = 0;
        while let Some(&[i0, i1, i2, i3, s0, s1, s2, s3, f0, f1]) = frames_bytes.get(at..at + 10) {
            // Filling is made up of zero bytes (v2.3, section 3.0).
            if i0 == 0 {
                break;
            }
            let size = if version == 4 {
                synchsafe(&[s0, s1, s2, s3])
            } else {
                u32::from_be_bytes([s0, s1, s2, s3]) as usize
            };
            let body = frames_bytes.get(at + 10..at + 10 + size).ok_or_else(|| {
                invalid(tr!(
                    "Ein ID3-Rahmen reicht über das Tag hinaus",
                    "An ID3 frame extends past the tag"
                ))
            })?;
            frames.push(Frame {
                id: [i0, i1, i2, i3],
                flags: [f0, f1],
                body: body.to_vec(),
            });
            at += 10 + size;
        }
        Ok(Tag {
            version,
            flags,
            frames,
        })
    }

    /// Whether a frame is compressed, encrypted or otherwise recoded (second identifier
    /// byte; v2.3 Section 3.3.1, v2.4 Section 4.1).
    fn encoded(&self, frame: &Frame) -> bool {
        let mask = if self.version == 4 { 0x4F } else { 0xE0 };
        frame.flags[1] & mask != 0
    }

    fn texts(&self, ids: &[&[u8; 4]]) -> Vec<String> {
        let Some(id) = ids
            .iter()
            .find(|id| self.frames.iter().any(|frame| frame.id == ***id))
        else {
            return Vec::new();
        };
        self.frames
            .iter()
            .filter(|frame| &&frame.id == id && !self.encoded(frame))
            .filter_map(|frame| {
                let (&encoding, rest) = frame.body.split_first()?;
                decode(encoding, rest)
            })
            .flatten()
            .collect()
    }

    /// Comment is a `COMM` frame with blank short description (v2.3, Section 4.11: Coding,
    /// Language, Description, Text). Measured: The Windows encoder creates `COMM` with the
    /// description `iTunSMPB`; such frames remain unaffected.
    fn comment_text(&self, frame: &Frame) -> Option<String> {
        if frame.id != *b"COMM" || self.encoded(frame) {
            return None;
        }
        let (&encoding, rest) = frame.body.split_first()?;
        let rest = rest.get(3..)?;
        let description_end = terminated(encoding, rest)?;
        let description = decode(encoding, rest.get(..description_end)?)?;
        if description.iter().any(|part| !part.is_empty()) {
            return None;
        }
        join_values(decode(encoding, rest.get(description_end..)?)?)
    }

    fn picture(&self, frame: &Frame) -> Option<(u32, Picture)> {
        if frame.id != *b"APIC" || self.encoded(frame) {
            return None;
        }
        // Coding, MIME type with end characters, image type, description with end characters
        // of the coding, image data (v2.3, clause 4.15).
        let (&encoding, rest) = frame.body.split_first()?;
        let mime_end = rest.iter().position(|&b| b == 0)?;
        let mime = rest.get(..mime_end)?;
        let kind = *rest.get(mime_end + 1)?;
        let rest = rest.get(mime_end + 2..)?;
        let data = rest.get(terminated(encoding, rest)?..)?;
        Some((u32::from(kind), Picture::from_tag(mime, data)?))
    }

    /// Images in order as (frame, image type, image).
    fn pictures_indexed(&self) -> Vec<(usize, u32, Picture)> {
        self.frames
            .iter()
            .enumerate()
            .filter_map(|(index, frame)| {
                let (kind, picture) = self.picture(frame)?;
                Some((index, kind, picture))
            })
            .collect()
    }

    pub fn tags(&self) -> (Fields, Vec<(u32, Picture)>) {
        let mut fields = Fields::default();
        for field in Field::ALL {
            let value = if field == Field::Comment {
                self.frames
                    .iter()
                    .find_map(|frame| self.comment_text(frame))
            } else {
                join_values(self.texts(frame_ids(field, self.version)))
            };
            fields.set(field, value);
        }
        let pictures: Vec<(u32, Picture)> = self
            .pictures_indexed()
            .into_iter()
            .map(|(_, kind, picture)| (kind, picture))
            .collect();
        fields.cover = shown_cover(&pictures)
            .and_then(|index| pictures.get(index))
            .map(|(_, picture)| picture.clone());
        (fields, pictures)
    }

    /// Text in the coding of the version: v2.3 UTF-16 with BOM (coding 1), v2.4 UTF-8
    /// (coding 3).
    fn encode_text(&self, text: &str) -> (u8, Vec<u8>) {
        if self.version == 4 {
            (3, text.as_bytes().to_vec())
        } else {
            let mut bytes = vec![0xFF, 0xFE];
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            (1, bytes)
        }
    }

    fn terminator(&self) -> &'static [u8] {
        if self.version == 4 {
            &[0]
        } else {
            &[0xFF, 0xFE, 0, 0]
        }
    }

    /// Take over the changes. A modified field replaces all the frames of its identifiers
    /// (only those without description in the comment); new frames are at the end. A new
    /// cover replaces the displayed image.
    ///
    /// # Errors
    ///
    /// A frame to be changed is compressed or encrypted.
    pub fn apply(&mut self, changes: &Changes) -> io::Result<()> {
        for (field, value) in &changes.text {
            let ids = frame_ids(*field, self.version);
            let targets: Vec<usize> = self
                .frames
                .iter()
                .enumerate()
                .filter(|(_, frame)| {
                    if *field == Field::Comment {
                        self.comment_text(frame).is_some() || self.comment_is_empty(frame)
                    } else {
                        ids.contains(&&frame.id)
                    }
                })
                .map(|(index, _)| index)
                .collect();
            if targets
                .iter()
                .any(|&index| self.frames.get(index).is_some_and(|f| self.encoded(f)))
            {
                return Err(invalid(tr!(
                    "Ein ID3-Rahmen ist komprimiert oder verschlüsselt und wird nicht geändert",
                    "An ID3 frame is compressed or encrypted and is not changed"
                )));
            }
            for index in targets.into_iter().rev() {
                self.frames.remove(index);
            }
            let Some(value) = value.as_deref().and_then(clean) else {
                continue;
            };
            let (encoding, text) = self.encode_text(&value);
            let mut body = vec![encoding];
            let id = **ids.first().unwrap_or(&b"TXXX");
            if *field == Field::Comment {
                // Use language code “und” (undetermined, ISO 639-2) and an empty
                // description, as observed with ffmpeg.
                body.extend_from_slice(b"und");
                body.extend_from_slice(self.terminator());
            }
            body.extend(text);
            self.frames.push(Frame {
                id,
                flags: [0, 0],
                body,
            });
        }
        if let Some(cover) = &changes.cover {
            let indexed = self.pictures_indexed();
            let pictures: Vec<(u32, Picture)> =
                indexed.iter().map(|(_, k, p)| (*k, p.clone())).collect();
            let shown = shown_cover(&pictures)
                .and_then(|index| indexed.get(index))
                .map(|(frame, _, _)| *frame);
            let new = cover.as_ref().map(|picture| {
                let mut body = vec![0];
                body.extend_from_slice(picture.kind.mime().as_bytes());
                body.push(0);
                // Image type 3 (front) fits into one byte of the frame.
                let [front_cover, ..] = FRONT_COVER.to_le_bytes();
                body.push(front_cover);
                body.push(0);
                body.extend_from_slice(&picture.data);
                Frame {
                    id: *b"APIC",
                    flags: [0, 0],
                    body,
                }
            });
            match (shown, new) {
                (Some(index), Some(new)) => {
                    if let Some(frame) = self.frames.get_mut(index) {
                        *frame = new;
                    }
                }
                (Some(index), None) => {
                    self.frames.remove(index);
                }
                (None, Some(new)) => self.frames.push(new),
                (None, None) => {}
            }
        }
        Ok(())
    }

    /// `COMM` without description and without text.
    fn comment_is_empty(&self, frame: &Frame) -> bool {
        if frame.id != *b"COMM" || self.encoded(frame) {
            return false;
        }
        let Some((&encoding, rest)) = frame.body.split_first() else {
            return false;
        };
        let Some(rest) = rest.get(3..) else {
            return false;
        };
        let Some(end) = terminated(encoding, rest) else {
            return false;
        };
        let empty = |bytes: &[u8]| {
            decode(encoding, bytes).is_some_and(|parts| parts.iter().all(String::is_empty))
        };
        rest.get(..end).is_some_and(empty) && rest.get(end..).is_some_and(empty)
    }

    /// Complete tag without padding.
    ///
    /// # Errors
    ///
    /// Tag or frame too large.
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let mut frames = Vec::new();
        for frame in &self.frames {
            frames.extend_from_slice(&frame.id);
            if self.version == 4 {
                frames.extend_from_slice(&to_synchsafe(frame.body.len())?);
            } else {
                let size = u32::try_from(frame.body.len()).map_err(|_| {
                    invalid(tr!("ID3-Rahmen ist zu groß", "ID3 frame is too large"))
                })?;
                frames.extend_from_slice(&size.to_be_bytes());
            }
            frames.extend_from_slice(&frame.flags);
            frames.extend_from_slice(&frame.body);
        }
        let mut tag = vec![b'I', b'D', b'3', self.version, 0, self.flags];
        tag.extend_from_slice(&to_synchsafe(frames.len())?);
        tag.extend(frames);
        Ok(tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag_editor::testdata;

    /// Tag of an MP3 (`ID3v2`.4, UTF-8) generated with ffmpeg 9.1, frame as measured.
    fn ffmpeg_v4() -> Vec<u8> {
        let frames: [(&[u8; 4], &[u8]); 8] = [
            (b"COMM", b"\x03und\x00A comment\x00"),
            (b"TIT2", b"\x03Test track\x00"),
            (b"TPE1", "\u{3}Zoë Artist\0".as_bytes()),
            (b"TALB", b"\x03Album\x00"),
            (b"TDRC", b"\x032001\x00"),
            (b"TRCK", b"\x033/12\x00"),
            (b"TCON", b"\x03Pop\x00"),
            (b"TSSE", b"\x03Lavf63.16.100\x00"),
        ];
        let mut body = Vec::new();
        for (id, content) in frames {
            body.extend_from_slice(id);
            body.extend_from_slice(&to_synchsafe(content.len()).unwrap());
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(content);
        }
        body.extend_from_slice(&[0; 20]);
        let mut tag = b"ID3\x04\x00\x00".to_vec();
        tag.extend_from_slice(&to_synchsafe(body.len()).unwrap());
        tag.extend(body);
        tag
    }

    #[test]
    fn reads_the_fields_ffmpeg_writes() {
        let tag = Tag::parse(&ffmpeg_v4()).unwrap();
        let (fields, pictures) = tag.tags();
        assert_eq!(fields.title.as_deref(), Some("Test track"));
        assert_eq!(fields.artist.as_deref(), Some("Zoë Artist"));
        assert_eq!(fields.album.as_deref(), Some("Album"));
        assert_eq!(fields.year.as_deref(), Some("2001"));
        assert_eq!(fields.track.as_deref(), Some("3/12"));
        assert_eq!(fields.genre.as_deref(), Some("Pop"));
        assert_eq!(fields.comment.as_deref(), Some("A comment"));
        assert_eq!(pictures, Vec::<(u32, Picture)>::new());
        // Unchanged fields produce the same tag without padding.
        let again = Tag::parse(&tag.to_bytes().unwrap()).unwrap();
        assert_eq!(again, tag);
    }

    #[test]
    fn changes_replace_only_their_frames() {
        let mut tag = Tag::parse(&ffmpeg_v4()).unwrap();
        // A COMM with description remains as in the Windows encoder.
        tag.frames.push(Frame {
            id: *b"COMM",
            flags: [0, 0],
            body: b"\x00eng iTunSMPB\x00 00000000".to_vec(),
        });
        let cover = testdata::jpeg();
        let changes = Changes {
            text: vec![
                (Field::Title, Some("New title".into())),
                (Field::Year, Some("1999".into())),
                (Field::Comment, Some("New".into())),
                (Field::Genre, None),
            ],
            cover: Some(Some(cover.clone())),
        };
        tag.apply(&changes).unwrap();
        let again = Tag::parse(&tag.to_bytes().unwrap()).unwrap();
        let (fields, pictures) = again.tags();
        assert_eq!(fields.title.as_deref(), Some("New title"));
        assert_eq!(fields.year.as_deref(), Some("1999"));
        assert_eq!(fields.comment.as_deref(), Some("New"));
        assert_eq!(fields.genre, None);
        assert_eq!(fields.artist.as_deref(), Some("Zoë Artist"));
        assert_eq!(fields.cover, Some(cover));
        assert_eq!(pictures.len(), 1);
        let ids: Vec<&[u8; 4]> = again.frames.iter().map(|f| &f.id).collect();
        assert_eq!(ids.iter().filter(|id| ***id == *b"COMM").count(), 2);
        assert!(ids.contains(&b"TSSE"));
        assert!(!ids.contains(&b"TCON"));
        assert!(!ids.contains(&b"TYER"));
        // Removing the cover.
        let mut without = again.clone();
        without
            .apply(&Changes {
                text: Vec::new(),
                cover: Some(None),
            })
            .unwrap();
        assert_eq!(without.tags().0.cover, None);
    }

    #[test]
    fn version_2_3_writes_utf16_and_tyer() {
        let mut tag = Tag::new();
        tag.apply(&Changes {
            text: vec![
                (Field::Title, Some("Crème brûlée".into())),
                (Field::Year, Some("2001".into())),
                (Field::Comment, Some("É".into())),
            ],
            cover: None,
        })
        .unwrap();
        let bytes = tag.to_bytes().unwrap();
        assert!(bytes.starts_with(b"ID3\x03\x00\x00"));
        assert!(bytes.windows(4).any(|w| w == b"TYER"));
        let again = Tag::parse(&bytes).unwrap();
        let fields = again.tags().0;
        assert_eq!(fields.title.as_deref(), Some("Crème brûlée"));
        assert_eq!(fields.year.as_deref(), Some("2001"));
        assert_eq!(fields.comment.as_deref(), Some("É"));
    }

    #[test]
    fn unsupported_tags_are_rejected() {
        let mut unsync = ffmpeg_v4();
        unsync[5] = 0x80;
        assert!(Tag::parse(&unsync).is_err());
        let mut footer = ffmpeg_v4();
        footer[5] = 0x10;
        assert!(Tag::parse(&footer).is_err());
        let mut v2 = ffmpeg_v4();
        v2[3] = 2;
        assert!(Tag::parse(&v2).is_err());
        let mut cut = ffmpeg_v4();
        cut.truncate(40);
        assert!(Tag::parse(&cut).is_err());
        assert_eq!(tag_size(b"ID3\x04\x00\x00\x00\x00\x02\x01"), Some(10 + 257));
        assert_eq!(tag_size(b"\xFF\xFB\x90"), None);
        // A compressed track frame is read as if it did not exist and is not changed.
        let mut tag = Tag::parse(&ffmpeg_v4()).unwrap();
        tag.frames[1].flags = [0, 0x08];
        assert_eq!(tag.tags().0.title, None);
        assert!(tag
            .apply(&Changes {
                text: vec![(Field::Title, Some("x".into()))],
                cover: None,
            })
            .is_err());
    }

    #[test]
    fn utf16_and_latin1_texts_are_decoded() {
        assert_eq!(decode(0, b"Caf\xe9").unwrap(), ["Café"]);
        assert_eq!(decode(1, b"\xff\xfeA\x00").unwrap(), ["A"]);
        assert_eq!(decode(1, b"\xfe\xff\x00A").unwrap(), ["A"]);
        assert_eq!(decode(2, b"\x00A").unwrap(), ["A"]);
        assert_eq!(decode(3, b"a\0b").unwrap(), ["a", "b"]);
        assert_eq!(decode(9, b"a"), None);
        assert_eq!(terminated(1, b"\xff\xfe\x00\x00rest"), Some(4));
        assert_eq!(terminated(0, b"ab\0c"), Some(3));
        assert_eq!(terminated(0, b"abc"), None);
    }
}
