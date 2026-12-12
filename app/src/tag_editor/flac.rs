//! FLAC: `VORBIS_COMMENT` and `PICTURE` blocks.
//!
//! Metadata blocks according to RFC 9639, Section 8.1: one byte with the label “last block”
//! and the type, then 24 bit length Big Endian. `STREAMINFO` must be the first block
//! (section 8.2). All other blocks and the audio frames are copied unchanged; only the “last
//! block” flag is reset as needed.

#![forbid(unsafe_code)]

use std::io::{self, Read, Seek, SeekFrom};

use super::{
    fields::{invalid, shown_cover, Changes, Fields, Picture, FRONT_COVER},
    plan::Plan,
    vorbis::{parse_picture, picture_block, Comments},
};
use crate::tr;

const STREAMINFO: u8 = 0;
const VORBIS_COMMENT: u8 = 4;
const PICTURE: u8 = 6;
const MAX_BLOCK: usize = (1 << 24) - 1;

#[derive(Debug)]
struct Block {
    kind: u8,
    /// Start of content behind the header.
    start: u64,
    len: u64,
    /// Content, read only for comment and image blocks.
    body: Option<Vec<u8>>,
}

#[derive(Debug)]
pub struct Parsed {
    blocks: Vec<Block>,
    audio_start: u64,
    length: u64,
}

fn header(last: bool, kind: u8, len: usize) -> io::Result<Vec<u8>> {
    if len > MAX_BLOCK {
        return Err(invalid(tr!(
            "Ein FLAC-Metadatenblock wäre größer als 16 MB",
            "A FLAC metadata block would be larger than 16 MB"
        )));
    }
    let len = u32::try_from(len)
        .map_err(|_| {
            invalid(tr!(
                "Ein FLAC-Metadatenblock wäre größer als 16 MB",
                "A FLAC metadata block would be larger than 16 MB"
            ))
        })?
        .to_be_bytes();
    let flag = if last { 0x80 } else { 0 };
    Ok(vec![flag | kind, len[1], len[2], len[3]])
}

enum Out {
    Copy(u8, u64, u64),
    New(u8, Vec<u8>),
}

impl Parsed {
    /// # Errors
    ///
    /// No FLAC file, `STREAMINFO` missing at the beginning, banned block type 127, multiple
    /// comment blocks, block beyond the file end.
    pub fn read<R: Read + Seek>(source: &mut R) -> io::Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        let mut magic = [0u8; 4];
        source.read_exact(&mut magic)?;
        if &magic != b"fLaC" {
            return Err(invalid(tr!("Keine FLAC-Datei", "Not a FLAC file")));
        }
        let mut blocks: Vec<Block> = Vec::new();
        let mut at = 4u64;
        loop {
            let mut head = [0u8; 4];
            source.seek(SeekFrom::Start(at))?;
            source.read_exact(&mut head).map_err(|_| {
                invalid(tr!(
                    "Die FLAC-Metadaten sind abgeschnitten",
                    "The FLAC metadata is truncated"
                ))
            })?;
            let [flags, l0, l1, l2] = head;
            let kind = flags & 0x7F;
            let len = u64::from(u32::from_be_bytes([0, l0, l1, l2]));
            if kind == 127 {
                return Err(invalid(tr!(
                    "Ungültiger FLAC-Blocktyp 127",
                    "Invalid FLAC block type 127"
                )));
            }
            if blocks.is_empty() && kind != STREAMINFO {
                return Err(invalid(tr!(
                    "FLAC beginnt nicht mit STREAMINFO",
                    "FLAC does not start with STREAMINFO"
                )));
            }
            if at + 4 + len > length {
                return Err(invalid(tr!(
                    "Ein FLAC-Block reicht über das Dateiende",
                    "A FLAC block extends past the end of the file"
                )));
            }
            let body = if matches!(kind, VORBIS_COMMENT | PICTURE) {
                let mut body = vec![
                    0u8;
                    usize::try_from(len).map_err(|_| invalid(tr!(
                        "Ein FLAC-Block ist zu groß",
                        "A FLAC block is too large"
                    )))?
                ];
                source.read_exact(&mut body)?;
                Some(body)
            } else {
                None
            };
            if kind == VORBIS_COMMENT && blocks.iter().any(|b| b.kind == VORBIS_COMMENT) {
                return Err(invalid(tr!(
                    "FLAC mit mehreren Kommentarblöcken wird nicht bearbeitet",
                    "FLAC with several comment blocks is not edited"
                )));
            }
            blocks.push(Block {
                kind,
                start: at + 4,
                len,
                body,
            });
            at += 4 + len;
            if flags & 0x80 != 0 {
                break;
            }
        }
        Ok(Parsed {
            blocks,
            audio_start: at,
            length,
        })
    }

    fn comments(&self) -> io::Result<Option<Comments>> {
        self.blocks
            .iter()
            .find(|block| block.kind == VORBIS_COMMENT)
            .and_then(|block| block.body.as_deref())
            .map(Comments::parse)
            .transpose()
    }

    /// Images as (block, image type, image).
    fn pictures_indexed(&self) -> Vec<(usize, u32, Picture)> {
        self.blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| block.kind == PICTURE)
            .filter_map(|(index, block)| {
                let (kind, picture) = parse_picture(block.body.as_deref()?)?;
                Some((index, kind, picture))
            })
            .collect()
    }

    /// # Errors
    ///
    /// The comment block is damaged.
    pub fn tags(&self) -> io::Result<(Fields, Vec<(u32, Picture)>)> {
        let mut fields = self
            .comments()?
            .map(|comments| comments.fields())
            .unwrap_or_default();
        let pictures: Vec<(u32, Picture)> = self
            .pictures_indexed()
            .into_iter()
            .map(|(_, kind, picture)| (kind, picture))
            .collect();
        fields.cover = shown_cover(&pictures)
            .and_then(|index| pictures.get(index))
            .map(|(_, picture)| picture.clone());
        Ok((fields, pictures))
    }

    /// # Errors
    ///
    /// Damaged comment block, too large block, unreadable cover.
    pub fn plan(&self, changes: &Changes) -> io::Result<Plan> {
        let mut out: Vec<Out> = self
            .blocks
            .iter()
            .map(|block| match &block.body {
                Some(body) => Out::New(block.kind, body.clone()),
                None => Out::Copy(block.kind, block.start, block.len),
            })
            .collect();

        if !changes.text.is_empty() {
            let index = self.blocks.iter().position(|b| b.kind == VORBIS_COMMENT);
            let mut comments = match self.comments()? {
                Some(comments) => comments,
                None => Comments::empty(
                    &format!("openAudioLibrary {}", crate::app_version()),
                    Vec::new(),
                ),
            };
            comments.apply_text(changes);
            let body = comments.to_bytes()?;
            match index.and_then(|index| out.get_mut(index)) {
                Some(slot) => *slot = Out::New(VORBIS_COMMENT, body),
                None => out.insert(1.min(out.len()), Out::New(VORBIS_COMMENT, body)),
            }
        }

        if let Some(cover) = &changes.cover {
            let indexed = self.pictures_indexed();
            let pictures: Vec<(u32, Picture)> =
                indexed.iter().map(|(_, k, p)| (*k, p.clone())).collect();
            let shown = shown_cover(&pictures)
                .and_then(|index| indexed.get(index))
                .map(|(block, _, _)| *block);
            let new = match cover {
                Some(picture) => Some(Out::New(PICTURE, picture_block(FRONT_COVER, picture)?)),
                None => None,
            };
            // A new comment block in front moves the block numbers.
            let shift = usize::from(
                !changes.text.is_empty() && !self.blocks.iter().any(|b| b.kind == VORBIS_COMMENT),
            );
            match (shown.map(|index| index + shift), new) {
                (Some(index), Some(new)) => {
                    if let Some(slot) = out.get_mut(index) {
                        *slot = new;
                    }
                }
                (Some(index), None) => {
                    if index < out.len() {
                        out.remove(index);
                    }
                }
                (None, Some(new)) => out.push(new),
                (None, None) => {}
            }
        }

        let mut plan = Plan::default();
        plan.bytes(b"fLaC".to_vec());
        let count = out.len();
        for (index, block) in out.into_iter().enumerate() {
            let last = index + 1 == count;
            match block {
                Out::Copy(kind, start, len) => {
                    plan.bytes(header(
                        last,
                        kind,
                        usize::try_from(len).map_err(|_| {
                            invalid(tr!(
                                "Ein FLAC-Block ist zu groß",
                                "A FLAC block is too large"
                            ))
                        })?,
                    )?);
                    plan.copy(start, len);
                }
                Out::New(kind, body) => {
                    plan.bytes(header(last, kind, body.len())?);
                    plan.bytes(body);
                }
            }
        }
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
    use crate::tag_editor::{fields::Field, testdata};
    use std::io::Cursor;

    fn flac(blocks: &[(u8, Vec<u8>)], frames: &[u8]) -> Vec<u8> {
        let mut bytes = b"fLaC".to_vec();
        for (index, (kind, body)) in blocks.iter().enumerate() {
            bytes.extend(header(index + 1 == blocks.len(), *kind, body.len()).unwrap());
            bytes.extend_from_slice(body);
        }
        bytes.extend_from_slice(frames);
        bytes
    }

    fn save(original: &[u8], changes: &Changes) -> Vec<u8> {
        let parsed = Parsed::read(&mut Cursor::new(original)).unwrap();
        let plan = parsed.plan(changes).unwrap();
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(original), &mut out).unwrap();
        plan.check(&mut Cursor::new(original), &mut Cursor::new(&out))
            .unwrap();
        out
    }

    #[test]
    fn comment_and_cover_are_replaced_and_other_blocks_kept() {
        let frames: Vec<u8> = (0..500u32).map(|n| (n * 13) as u8).collect();
        let mut comments = Comments::empty("Lavf", Vec::new());
        comments.apply_text(&Changes {
            text: vec![(Field::Title, Some("Alt".into()))],
            cover: None,
        });
        let back = picture_block(4, &testdata::jpeg()).unwrap();
        let original = flac(
            &[
                (STREAMINFO, vec![0; 34]),
                (VORBIS_COMMENT, comments.to_bytes().unwrap()),
                (PICTURE, back.clone()),
                (1, vec![0; 100]),
            ],
            &frames,
        );
        // Just a back image: It is shown as a cover.
        let (fields, pictures) = Parsed::read(&mut Cursor::new(&original))
            .unwrap()
            .tags()
            .unwrap();
        assert_eq!(fields.title.as_deref(), Some("Alt"));
        assert_eq!(pictures.len(), 1);
        assert!(fields.cover.is_some());

        let out = save(
            &original,
            &Changes {
                text: vec![(Field::Title, Some("Neu".into()))],
                cover: Some(Some(testdata::jpeg())),
            },
        );
        assert!(out.ends_with(&frames));
        let parsed = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let kinds: Vec<u8> = parsed.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [STREAMINFO, VORBIS_COMMENT, PICTURE, 1]);
        let (fields, pictures) = parsed.tags().unwrap();
        assert_eq!(fields.title.as_deref(), Some("Neu"));
        assert_eq!(pictures, [(FRONT_COVER, testdata::jpeg())]);

        // Remove cover: The image block is removed, padding remains last block.
        let out = save(
            &out,
            &Changes {
                text: Vec::new(),
                cover: Some(None),
            },
        );
        let parsed = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let kinds: Vec<u8> = parsed.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [STREAMINFO, VORBIS_COMMENT, 1]);
        assert!(out.ends_with(&frames));
    }

    #[test]
    fn a_flac_without_comments_gets_a_block_after_streaminfo() {
        let original = flac(&[(STREAMINFO, vec![0; 34])], &[1, 2, 3]);
        let out = save(
            &original,
            &Changes {
                text: vec![(Field::Artist, Some("A".into()))],
                cover: Some(Some(testdata::jpeg())),
            },
        );
        let parsed = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let kinds: Vec<u8> = parsed.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [STREAMINFO, VORBIS_COMMENT, PICTURE]);
        let (fields, _) = parsed.tags().unwrap();
        assert_eq!(fields.artist.as_deref(), Some("A"));
        assert_eq!(fields.cover, Some(testdata::jpeg()));
        // The old STREAMINFO was the last block; now no more.
        assert_eq!(out[4], STREAMINFO);
    }

    #[test]
    fn invalid_files_are_rejected() {
        assert!(Parsed::read(&mut Cursor::new(b"OggS0000")).is_err());
        let no_streaminfo = flac(&[(1, vec![0; 4])], &[]);
        assert!(Parsed::read(&mut Cursor::new(&no_streaminfo)).is_err());
        let forbidden = flac(&[(STREAMINFO, vec![0; 34]), (127, vec![])], &[]);
        assert!(Parsed::read(&mut Cursor::new(&forbidden)).is_err());
        let comment = Comments::empty("x", Vec::new()).to_bytes().unwrap();
        let twice = flac(
            &[
                (STREAMINFO, vec![0; 34]),
                (VORBIS_COMMENT, comment.clone()),
                (VORBIS_COMMENT, comment),
            ],
            &[],
        );
        assert!(Parsed::read(&mut Cursor::new(&twice)).is_err());
        let mut cut = flac(&[(STREAMINFO, vec![0; 34])], &[]);
        cut.truncate(20);
        assert!(Parsed::read(&mut Cursor::new(&cut)).is_err());
    }
}
