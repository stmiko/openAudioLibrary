//! MP3: `ID3v2` tag at the beginning of the file. Everything behind it (audio data and any
//! `ID3v1` block at the end) is copied unchanged.

#![forbid(unsafe_code)]

use std::io::{self, Read, Seek, SeekFrom};

use super::{
    fields::{invalid, Changes, Fields, Picture},
    id3::{self, Tag},
    plan::Plan,
};
use crate::tr;

#[derive(Debug)]
pub struct Parsed {
    tag: Tag,
    /// First byte after the old tag.
    audio_start: u64,
    length: u64,
}

impl Parsed {
    /// # Errors
    ///
    /// Reading error, a cropped or unsupported ID3 tag.
    pub fn read<R: Read + Seek>(source: &mut R) -> io::Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; 10];
        let found = if length >= 10 {
            source.read_exact(&mut header)?;
            id3::tag_size(&header)
        } else {
            None
        };
        let Some(size) = found else {
            return Ok(Parsed {
                tag: Tag::new(),
                audio_start: 0,
                length,
            });
        };
        if size as u64 > length {
            return Err(invalid(tr!(
                "Das ID3-Tag ist länger als die Datei",
                "The ID3 tag is longer than the file"
            )));
        }
        let mut tag = vec![0u8; size];
        source.seek(SeekFrom::Start(0))?;
        source.read_exact(&mut tag)?;
        Ok(Parsed {
            tag: Tag::parse(&tag)?,
            audio_start: size as u64,
            length,
        })
    }

    pub fn tags(&self) -> (Fields, Vec<(u32, Picture)>) {
        self.tag.tags()
    }

    /// # Errors
    ///
    /// See [`Tag::apply`] and [`Tag::to_bytes`].
    pub fn plan(&self, changes: &Changes) -> io::Result<Plan> {
        let mut tag = self.tag.clone();
        tag.apply(changes)?;
        let mut plan = Plan::default();
        plan.bytes(tag.to_bytes()?);
        plan.copy(self.audio_start, self.length - self.audio_start);
        Ok(plan)
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Testdaten mit im Test festgelegten, kleinen Werten"
)]
mod tests {
    use super::*;
    use crate::tag_editor::fields::Field;
    use std::io::Cursor;

    #[test]
    fn a_file_without_tag_gets_one_and_keeps_its_audio() {
        let audio = vec![0xFF, 0xFB, 0x90, 0x00, 1, 2, 3];
        let parsed = Parsed::read(&mut Cursor::new(&audio)).unwrap();
        assert_eq!(parsed.tags().0, Fields::default());
        let changes = Changes {
            text: vec![(Field::Title, Some("Titel".into()))],
            cover: None,
        };
        let plan = parsed.plan(&changes).unwrap();
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(&audio), &mut out).unwrap();
        plan.check(&mut Cursor::new(&audio), &mut Cursor::new(&out))
            .unwrap();
        assert!(out.starts_with(b"ID3\x03"));
        assert!(out.ends_with(&audio));
        let again = Parsed::read(&mut Cursor::new(&out)).unwrap();
        assert_eq!(again.tags().0.title.as_deref(), Some("Titel"));
        assert_eq!(again.audio_start as usize, out.len() - audio.len());

        // A second save replaces the tag instead of adding another one to the front.
        let plan = again
            .plan(&Changes {
                text: vec![(Field::Title, None)],
                cover: None,
            })
            .unwrap();
        let mut second = Vec::new();
        plan.write(&mut Cursor::new(&out), &mut second).unwrap();
        assert_eq!(second.len(), 10 + audio.len());
        assert!(second.ends_with(&audio));
    }

    #[test]
    fn a_tag_longer_than_the_file_is_rejected() {
        let bytes = b"ID3\x03\x00\x00\x00\x00\x7f\x7f\xFF\xFB".to_vec();
        assert!(Parsed::read(&mut Cursor::new(&bytes)).is_err());
    }
}
