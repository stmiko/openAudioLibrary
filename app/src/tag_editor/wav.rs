//! WAV: Details in the `LIST` chunk of type `INFO` and in the `id3 ` chunk.
//!
//! RIFF chunks have eight bytes of header (identification, size Little Endian) and are
//! refilled to even length. Names of the INFO identifiers according to
//! <https://exiftool.org/TagNames/RIFF.html#Info>. Text writes the app as UTF-8 with zero
//! characters at the end, as already `audio_tags`. Read `INFO` counts before `id3 `, as in
//! `audio_tags::read`.
//!
//! All other chunks, including `data`, are copied unchanged.

#![forbid(unsafe_code)]

use std::io::{self, Read, Seek, SeekFrom};

use super::{
    fields::{clean, invalid, Changes, Field, Fields, Picture},
    id3::{self, Tag},
    plan::Plan,
};
use crate::tr;

/// Biggest tag chunk to read.
const MAX_TAG_CHUNK: u64 = id3::MAX_TAG_BYTES as u64;

/// field INFO identifier. There is none for the track number; it is only in the `id3 `
/// chunk.
fn info_id(field: Field) -> Option<&'static [u8; 4]> {
    match field {
        Field::Title => Some(b"INAM"),
        Field::Artist => Some(b"IART"),
        Field::Album => Some(b"IPRD"),
        Field::Year => Some(b"ICRD"),
        Field::Genre => Some(b"IGNR"),
        Field::Comment => Some(b"ICMT"),
        Field::Track => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Info,
    Id3,
    Other,
}

#[derive(Debug)]
struct Chunk {
    role: Role,
    start: u64,
    size: u64,
    /// The fill byte is missing because the file ends immediately after the chunk.
    pad_missing: bool,
}

#[derive(Debug)]
pub struct Parsed {
    chunks: Vec<Chunk>,
    info: Option<Vec<([u8; 4], Vec<u8>)>>,
    id3: Option<Tag>,
}

fn info_entries(mut body: &[u8]) -> io::Result<Vec<([u8; 4], Vec<u8>)>> {
    let mut entries = Vec::new();
    while !body.is_empty() {
        let Some(&[k0, k1, k2, k3, s0, s1, s2, s3]) = body.get(..8) else {
            return Err(invalid(tr!(
                "INFO-Liste ist beschädigt",
                "INFO list is damaged"
            )));
        };
        let size = u32::from_le_bytes([s0, s1, s2, s3]) as usize;
        let value = body
            .get(8..8 + size)
            .ok_or_else(|| invalid(tr!("INFO-Liste ist beschädigt", "INFO list is damaged")))?;
        entries.push(([k0, k1, k2, k3], value.to_vec()));
        body = body.get(8 + size + size % 2..).unwrap_or_default();
    }
    Ok(entries)
}

fn read_body<R: Read>(source: &mut R, size: u64) -> io::Result<Vec<u8>> {
    if size > MAX_TAG_CHUNK {
        return Err(invalid(tr!(
            "Ein Tag-Chunk ist zu groß",
            "A tag chunk is too large"
        )));
    }
    let mut body = vec![
        0u8;
        usize::try_from(size).map_err(|_| invalid(tr!(
            "Ein Tag-Chunk ist zu groß",
            "A tag chunk is too large"
        )))?
    ];
    source.read_exact(&mut body)?;
    Ok(body)
}

fn chunk(id: [u8; 4], body: &[u8]) -> io::Result<Vec<u8>> {
    let size = u32::try_from(body.len())
        .map_err(|_| invalid(tr!("Chunk ist zu groß", "Chunk is too large")))?;
    let mut bytes = id.to_vec();
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(body);
    if body.len() % 2 == 1 {
        bytes.push(0);
    }
    Ok(bytes)
}

impl Parsed {
    /// # Errors
    ///
    /// No RIFF/WAVE file, a chunk reaches over the file end, multiple INFO lists or `id3 `
    /// chunks, an unsupported ID3 tag.
    pub fn read<R: Read + Seek>(source: &mut R) -> io::Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; 12];
        source.read_exact(&mut header)?;
        let [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E'] = header else {
            return Err(invalid(tr!(
                "Keine RIFF/WAVE-Datei",
                "Not a RIFF/WAVE file"
            )));
        };
        let mut chunks = Vec::new();
        let mut info = None;
        let mut id3 = None;
        let mut at = 12u64;
        while at < length {
            let mut head = [0u8; 8];
            source.seek(SeekFrom::Start(at))?;
            source.read_exact(&mut head).map_err(|_| {
                invalid(tr!(
                    "Der letzte WAV-Chunk ist abgeschnitten",
                    "The last WAV chunk is truncated"
                ))
            })?;
            let [i0, i1, i2, i3, s0, s1, s2, s3] = head;
            let id = [i0, i1, i2, i3];
            let size = u64::from(u32::from_le_bytes([s0, s1, s2, s3]));
            let end = at + 8 + size;
            if end > length {
                return Err(invalid(tr!(
                    "Ein WAV-Chunk reicht über das Dateiende",
                    "A WAV chunk extends past the end of the file"
                )));
            }
            let pad_missing = size % 2 == 1 && end == length;
            let role = match &id {
                b"LIST" if size >= 4 => {
                    let mut kind = [0u8; 4];
                    source.read_exact(&mut kind)?;
                    if &kind == b"INFO" {
                        source.seek(SeekFrom::Start(at + 8))?;
                        let body = read_body(source, size)?;
                        if info.is_some() {
                            return Err(invalid(tr!(
                                "WAV mit mehreren INFO-Listen wird nicht bearbeitet",
                                "WAV with several INFO lists is not edited"
                            )));
                        }
                        info = Some(info_entries(body.get(4..).unwrap_or_default())?);
                        Role::Info
                    } else {
                        Role::Other
                    }
                }
                // Capitalized, the identifier appears in foreign files; `audio_tags` reads
                // both.
                b"id3 " | b"ID3 " => {
                    if id3.is_some() {
                        return Err(invalid(tr!(
                            "WAV mit mehreren ID3-Chunks wird nicht bearbeitet",
                            "WAV with several ID3 chunks is not edited"
                        )));
                    }
                    id3 = Some(Tag::parse(&read_body(source, size)?)?);
                    Role::Id3
                }
                _ => Role::Other,
            };
            chunks.push(Chunk {
                role,
                start: at,
                size,
                pad_missing,
            });
            at = end + size % 2;
        }
        Ok(Parsed { chunks, info, id3 })
    }

    pub fn tags(&self) -> (Fields, Vec<(u32, Picture)>) {
        let (mut fields, pictures) = self.id3.as_ref().map(Tag::tags).unwrap_or_default();
        for field in Field::ALL {
            let Some(id) = info_id(field) else {
                continue;
            };
            let value = self
                .info
                .iter()
                .flatten()
                .find(|(entry, _)| entry == id)
                .and_then(|(_, value)| clean(&String::from_utf8_lossy(value)));
            if value.is_some() {
                fields.set(field, value);
            }
        }
        (fields, pictures)
    }

    /// # Errors
    ///
    /// Too big chunks or an ID3 error.
    pub fn plan(&self, changes: &Changes) -> io::Result<Plan> {
        let adds = changes.text.iter().any(|(_, value)| value.is_some())
            || matches!(changes.cover, Some(Some(_)));
        let mut info = self.info.clone();
        let info_adds = changes
            .text
            .iter()
            .any(|(field, value)| info_id(*field).is_some() && value.is_some());
        if info.is_none() && info_adds {
            info = Some(Vec::new());
        }
        if let Some(entries) = info.as_mut() {
            for (field, value) in &changes.text {
                let Some(id) = info_id(*field) else {
                    continue;
                };
                entries.retain(|(entry, _)| entry != id);
                if let Some(value) = value.as_deref().and_then(clean) {
                    let mut text = value.into_bytes();
                    text.push(0);
                    entries.push((*id, text));
                }
            }
        }
        let info_chunk = match &info {
            Some(entries) if !entries.is_empty() => {
                let mut body = b"INFO".to_vec();
                for (id, value) in entries {
                    body.extend(chunk(*id, value)?);
                }
                Some(chunk(*b"LIST", &body)?)
            }
            _ => None,
        };
        let mut id3 = self.id3.clone();
        if id3.is_none() && adds {
            id3 = Some(Tag::new());
        }
        let id3_chunk = match id3.as_mut() {
            Some(tag) => {
                tag.apply(changes)?;
                Some(chunk(*b"id3 ", &tag.to_bytes()?)?)
            }
            None => None,
        };

        let mut body = Plan::default();
        let mut info_chunk = info_chunk;
        let mut id3_chunk = id3_chunk;
        for chunk in &self.chunks {
            match chunk.role {
                Role::Info => body.bytes(info_chunk.take().unwrap_or_default()),
                Role::Id3 => body.bytes(id3_chunk.take().unwrap_or_default()),
                Role::Other => {
                    let padded = chunk.size % 2 == 1 && !chunk.pad_missing;
                    body.copy(chunk.start, 8 + chunk.size + u64::from(padded));
                    if chunk.pad_missing {
                        body.bytes(vec![0]);
                    }
                }
            }
        }
        body.bytes(info_chunk.unwrap_or_default());
        body.bytes(id3_chunk.unwrap_or_default());
        let riff_size = u32::try_from(4 + body.output_len()).map_err(|_| {
            invalid(tr!(
                "Die WAV-Datei würde größer als 4 GB",
                "The WAV file would be larger than 4 GB"
            ))
        })?;
        let mut plan = Plan::default();
        let mut header = b"RIFF".to_vec();
        header.extend_from_slice(&riff_size.to_le_bytes());
        header.extend_from_slice(b"WAVE");
        plan.bytes(header);
        plan.pieces.extend(body.pieces);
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
    use crate::tag_editor::testdata;
    use std::io::Cursor;

    fn wav_with(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = b"WAVE".to_vec();
        for (id, content) in chunks {
            body.extend(chunk(**id, content).unwrap());
        }
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend(body);
        bytes
    }

    fn fmt() -> Vec<u8> {
        let mut fmt = vec![1, 0, 2, 0];
        fmt.extend_from_slice(&48_000u32.to_le_bytes());
        fmt.extend_from_slice(&192_000u32.to_le_bytes());
        fmt.extend_from_slice(&[4, 0, 16, 0]);
        fmt
    }

    fn save(original: &[u8], changes: &Changes) -> Vec<u8> {
        let parsed = Parsed::read(&mut Cursor::new(original)).unwrap();
        let plan = parsed.plan(changes).unwrap();
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(original), &mut out).unwrap();
        plan.check(&mut Cursor::new(original), &mut Cursor::new(&out))
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize,
            out.len() - 8
        );
        out
    }

    #[test]
    fn a_recording_as_the_app_writes_it_is_edited_in_place() {
        // Set up a recording of the app: fmt, data, LIST/INFO, id3.
        let data: Vec<u8> = (0..400u32).map(|n| (n * 7) as u8).collect();
        let mut info = b"INFO".to_vec();
        info.extend(chunk(*b"INAM", b"Alter Titel\0").unwrap());
        info.extend(chunk(*b"ISFT", b"Fremd\0").unwrap());
        let mut tag = Tag::new();
        tag.apply(&Changes {
            text: vec![
                (Field::Title, Some("Alter Titel".into())),
                (Field::Track, Some("1".into())),
            ],
            cover: Some(Some(testdata::jpeg())),
        })
        .unwrap();
        let original = wav_with(&[
            (b"fmt ", &fmt()),
            (b"data", &data),
            (b"LIST", &info),
            (b"id3 ", &tag.to_bytes().unwrap()),
        ]);
        let (fields, pictures) = Parsed::read(&mut Cursor::new(&original)).unwrap().tags();
        assert_eq!(fields.title.as_deref(), Some("Alter Titel"));
        assert_eq!(fields.track.as_deref(), Some("1"));
        assert_eq!(pictures.len(), 1);

        let changes = Changes {
            text: vec![
                (Field::Title, Some("Neuer Titel".into())),
                (Field::Genre, Some("Jazz".into())),
                (Field::Track, None),
            ],
            cover: Some(None),
        };
        let out = save(&original, &changes);
        let parsed = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let (fields, pictures) = parsed.tags();
        assert_eq!(fields.title.as_deref(), Some("Neuer Titel"));
        assert_eq!(fields.genre.as_deref(), Some("Jazz"));
        assert_eq!(fields.track, None);
        assert_eq!(pictures, Vec::<(u32, Picture)>::new());
        // Foreign INFO entries remain, the audio data remains unchanged in the same place.
        let info = parsed.info.unwrap();
        assert!(info
            .iter()
            .any(|(id, value)| id == b"ISFT" && value == b"Fremd\0"));
        let at = original.windows(4).position(|w| w == b"data").unwrap();
        assert_eq!(
            out[at..at + 8 + data.len()],
            original[at..at + 8 + data.len()]
        );
        // Track is in both chunks.
        let tag = parsed.id3.unwrap();
        assert_eq!(tag.tags().0.title.as_deref(), Some("Neuer Titel"));
    }

    #[test]
    fn a_wav_without_tags_gets_both_chunks() {
        let original = wav_with(&[(b"fmt ", &fmt()), (b"data", &[1, 2, 3, 4])]);
        let out = save(
            &original,
            &Changes {
                text: vec![(Field::Album, Some("Album".into()))],
                cover: Some(Some(testdata::jpeg())),
            },
        );
        let parsed = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let roles: Vec<Role> = parsed.chunks.iter().map(|c| c.role).collect();
        assert_eq!(roles, [Role::Other, Role::Other, Role::Info, Role::Id3]);
        let (fields, _) = parsed.tags();
        assert_eq!(fields.album.as_deref(), Some("Album"));
        assert_eq!(fields.cover, Some(testdata::jpeg()));
        assert_eq!(&out[8..12], b"WAVE");
    }

    #[test]
    fn an_odd_last_chunk_without_padding_gets_its_padding() {
        let mut original = wav_with(&[(b"fmt ", &fmt()), (b"data", &[1, 2, 3])]);
        original.pop();
        let riff = (original.len() - 8) as u32;
        original[4..8].copy_from_slice(&riff.to_le_bytes());
        let out = save(
            &original,
            &Changes {
                text: vec![(Field::Title, Some("T".into()))],
                cover: None,
            },
        );
        assert_eq!(out[original.len()], 0);
        let parsed = Parsed::read(&mut Cursor::new(&out)).unwrap();
        assert_eq!(parsed.tags().0.title.as_deref(), Some("T"));
    }

    #[test]
    fn damaged_files_are_rejected() {
        let good = wav_with(&[(b"fmt ", &fmt()), (b"data", &[1, 2, 3, 4])]);
        let mut cut = good.clone();
        cut.truncate(good.len() - 2);
        assert!(Parsed::read(&mut Cursor::new(&cut)).is_err());
        let mut not_wave = good.clone();
        not_wave[8..12].copy_from_slice(b"AVI ");
        assert!(Parsed::read(&mut Cursor::new(&not_wave)).is_err());
        let twice = wav_with(&[
            (b"data", &[1, 2]),
            (b"id3 ", &Tag::new().to_bytes().unwrap()),
            (b"ID3 ", &Tag::new().to_bytes().unwrap()),
        ]);
        assert!(Parsed::read(&mut Cursor::new(&twice)).is_err());
    }
}
