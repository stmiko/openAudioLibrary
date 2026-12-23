//! Information about the track in stored recordings.
//!
//! At the end of the file, WAV gets an `LIST` chunk of the type `INFO` and an `id3 ` chunk
//! with `ID3v2`.3 (all details and the cover). The audio data remains unchanged. FLAC gets
//! behind `STREAMINFO` an `VORBIS_COMMENT` and possibly an `PICTURE` block (RFC 9639,
//! sections 8.6 and 8.8). For the “Conversion” page, [`read`] reads this information about
//! the readers of the tag editor and writes it in MP3 (`ID3v2`.3 front), M4A
//! (`moov/udta/meta/ilst`), Ogg Opus (`OpusTags`) and Ogg Vorbis (Comment header); the cover
//! in Ogg as `METADATA_BLOCK_PICTURE`. [`verify`] reads back a written file and reports any
//! missing or different information.
//!
//! Field names and identifiers are the same as in the tag editor (`tag_editor::vorbis`,
//! `tag_editor::id3`, `tag_editor::wav`, `tag_editor::mp4`); [`verify`] reads with its
//! readers and thus reveals any deviation.

#![forbid(unsafe_code)]

use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

use crate::tag_editor::fields::{parse_track, Field, Fields, ImageKind, Picture};
use crate::{tr, trf};

/// What is known about a track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Year of publication or date as it is in the source.
    pub year: Option<String>,
    /// Track number, “n” or “n/total”.
    pub track: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    /// Cover image as JPEG or PNG.
    pub cover: Option<Vec<u8>>,
}

/// ID3 frame for the comment; it is written separately (language and description before the
/// text).
const COMMENT_FRAME: &[u8; 4] = b"COMM";

impl Tags {
    pub fn is_empty(&self) -> bool {
        self.text_fields().next().is_none() && self.cover.is_none()
    }

    /// Used text fields as (Vorbis name, RIFF identifier, ID3 identifier, value). There is
    /// no RIFF identifier for the track number; it is only in the `id3 ` chunk.
    fn text_fields(
        &self,
    ) -> impl Iterator<
        Item = (
            &'static str,
            Option<&'static [u8; 4]>,
            &'static [u8; 4],
            &str,
        ),
    > {
        [
            ("TITLE", Some(b"INAM"), b"TIT2", &self.title),
            ("ARTIST", Some(b"IART"), b"TPE1", &self.artist),
            ("ALBUM", Some(b"IPRD"), b"TALB", &self.album),
            ("DATE", Some(b"ICRD"), b"TYER", &self.year),
            ("TRACKNUMBER", None, b"TRCK", &self.track),
            ("GENRE", Some(b"IGNR"), b"TCON", &self.genre),
            ("DESCRIPTION", Some(b"ICMT"), COMMENT_FRAME, &self.comment),
        ]
        .into_iter()
        .filter_map(|(vorbis, riff, id3, value)| {
            let value = value.as_deref()?.trim();
            (!value.is_empty()).then_some((vorbis, riff, id3, value))
        })
    }

    /// The information as the tag editor reads it: blank space at the edge removed, blank
    /// fields `None`.
    fn fields(&self) -> io::Result<Fields> {
        let mut fields = Fields::default();
        for (field, value) in [
            (Field::Title, &self.title),
            (Field::Artist, &self.artist),
            (Field::Album, &self.album),
            (Field::Year, &self.year),
            (Field::Track, &self.track),
            (Field::Genre, &self.genre),
            (Field::Comment, &self.comment),
        ] {
            fields.set(field, value.clone());
        }
        fields.cover = match &self.cover {
            Some(bytes) => Some(cover_picture(bytes)?),
            None => None,
        };
        Ok(fields)
    }
}

impl From<Fields> for Tags {
    fn from(fields: Fields) -> Self {
        Tags {
            title: fields.title,
            artist: fields.artist,
            album: fields.album,
            year: fields.year,
            track: fields.track,
            genre: fields.genre,
            comment: fields.comment,
            cover: fields.cover.map(|picture| picture.data),
        }
    }
}

fn cover_picture(bytes: &[u8]) -> io::Result<Picture> {
    let kind = ImageKind::detect(bytes).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Cover ist weder JPEG noch PNG",
                "Cover is neither JPEG nor PNG"
            ),
        )
    })?;
    Ok(Picture {
        kind,
        data: bytes.to_vec(),
    })
}

/// Target format in which information is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Wav,
    Flac,
    Mp3,
    Mp4,
    Ogg,
}

impl Container {
    fn label(self) -> &'static str {
        match self {
            Container::Wav => "WAV",
            Container::Flac => "FLAC",
            Container::Mp3 => "MP3",
            Container::Mp4 => "M4A",
            Container::Ogg => "Ogg",
        }
    }
}

/// Before writing, check that each item in the target format has space without loss.
/// `ID3v2`.3 (MP3 and the `id3 ` chunk in WAV) requires four digits for `TYER` and “n” or
/// “n/total” for `TRCK` (`ID3v2`.3, Section 4.2.1); M4A stores the track number as two
/// 16-bit numbers (`trkn`, source code of mutagen).
///
/// # Errors
///
/// Names the first field that cannot be displayed in the target format.
pub fn check_representable(tags: &Tags, container: Container) -> io::Result<()> {
    let refuse = |field: &str, value: &str| {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            trf!(
                "{field} „{value}“ lässt sich in {} nicht ohne Verlust speichern",
                "{field} “{value}” cannot be stored in {} without loss",
                container.label()
            ),
        ))
    };
    let id3 = matches!(container, Container::Wav | Container::Mp3);
    if let Some(year) = tags
        .year
        .as_deref()
        .map(str::trim)
        .filter(|y| !y.is_empty())
    {
        if id3 && !(year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit())) {
            return refuse(tr!("Jahr", "Year"), year);
        }
    }
    if let Some(track) = tags
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if (id3 || container == Container::Mp4) && parse_track(track).is_none() {
            return refuse(tr!("Tracknummer", "Track number"), track);
        }
    }
    if let Some(cover) = &tags.cover {
        cover_picture(cover)?;
    }
    Ok(())
}

/// Read `path` back and compare with `tags`. The track number is considered the same if its
/// numbers are the same (M4A stores “03” as 3).
///
/// # Errors
///
/// Unreadable, or missing or deviating; the message specifies the fields, not their content.
pub fn verify(path: &Path, tags: &Tags) -> io::Result<()> {
    let expected = tags.fields()?;
    let found = crate::tag_editor::load(path)?.fields;
    let mut differing: Vec<&str> = Field::ALL
        .into_iter()
        .filter(|&field| {
            let (want, got) = (expected.get(field), found.get(field));
            if field == Field::Track {
                match (want.and_then(parse_track), got.and_then(parse_track)) {
                    (Some(a), Some(b)) => a != b,
                    _ => want != got,
                }
            } else {
                want != got
            }
        })
        .map(Field::label)
        .collect();
    if expected.cover != found.cover {
        differing.push("Cover");
    }
    if differing.is_empty() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            trf!(
                "Prüfung der Angaben fehlgeschlagen, abweichend: {}",
                "Check of the details failed, differing: {}",
                differing.join(", ")
            ),
        ))
    }
}

fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        tr!("Tag ist zu groß", "Tag is too large"),
    )
}

fn u32_len(length: usize) -> io::Result<u32> {
    u32::try_from(length).map_err(|_| too_large())
}

/// Hangs the tags as `LIST/INFO` and `id3 ` chunk to a WAV file and adjusts the RIFF length.
/// Without details, the file remains unchanged.
///
/// If the writing fails, the file is reset to its original length and header.
///
/// # Errors
///
/// No RIFF/WAVE file, too large tags, spelling errors; if the reset fails, the error calls
/// both.
pub fn append_to_wav(path: &Path, tags: &Tags) -> io::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    if header.get(0..4) != Some(b"RIFF") || header.get(8..12) != Some(b"WAVE") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!("Keine RIFF/WAVE-Datei", "Not a RIFF/WAVE file"),
        ));
    }
    let original_riff = [header[4], header[5], header[6], header[7]];
    let original_end = file.seek(SeekFrom::End(0))?;
    // Chunks start in straight positions.
    let mut chunks = if original_end % 2 == 1 {
        vec![0]
    } else {
        Vec::new()
    };
    if let Some(list) = info_chunk(tags)? {
        chunks.extend(list);
    }
    let id3 = id3_tag(tags)?;
    chunks.extend_from_slice(b"id3 ");
    chunks.extend_from_slice(&u32_len(id3.len())?.to_le_bytes());
    chunks.extend_from_slice(&id3);
    if id3.len() % 2 == 1 {
        chunks.push(0);
    }
    let riff_size =
        u32::try_from(original_end + chunks.len() as u64 - 8).map_err(|_| too_large())?;
    let written = (|| {
        file.write_all(&chunks)?;
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&riff_size.to_le_bytes())?;
        file.sync_all()
    })();
    let Err(error) = written else {
        return Ok(());
    };
    let restored = (|| {
        file.set_len(original_end)?;
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&original_riff)?;
        file.sync_all()
    })();
    Err(match restored {
        Ok(()) => error,
        Err(restore) => io::Error::new(
            error.kind(),
            trf!(
                "{error}; Datei konnte nicht zurückgesetzt werden: {restore}",
                "{error}; file could not be restored: {restore}"
            ),
        ),
    })
}

fn info_chunk(tags: &Tags) -> io::Result<Option<Vec<u8>>> {
    let mut body = b"INFO".to_vec();
    for (_, id, _, value) in tags.text_fields() {
        let Some(id) = id else {
            continue;
        };
        let mut text = value.as_bytes().to_vec();
        text.push(0);
        body.extend_from_slice(id);
        body.extend_from_slice(&u32_len(text.len())?.to_le_bytes());
        let odd = text.len() % 2 == 1;
        body.extend(text);
        if odd {
            body.push(0);
        }
    }
    if body.len() == 4 {
        return Ok(None);
    }
    let mut chunk = b"LIST".to_vec();
    chunk.extend_from_slice(&u32_len(body.len())?.to_le_bytes());
    chunk.extend(body);
    Ok(Some(chunk))
}

/// `ID3v2`.3 tag: Text frame in UTF-16 with BOM, comment as `COMM` with language "and" and
/// empty description (as in the tag editor), cover as `APIC` (image type 3, front).
fn id3_tag(tags: &Tags) -> io::Result<Vec<u8>> {
    id3_tag_with(tags, &[])
}

/// Like [`id3_tag`], with other finished `ID3v2`.3 frames behind it.
fn id3_tag_with(tags: &Tags, kept: &[u8]) -> io::Result<Vec<u8>> {
    let mut frames = Vec::new();
    let mut frame = |id: &[u8; 4], body: Vec<u8>| -> io::Result<()> {
        frames.extend_from_slice(id);
        frames.extend_from_slice(&u32_len(body.len())?.to_be_bytes());
        frames.extend_from_slice(&[0, 0]);
        frames.extend(body);
        Ok(())
    };
    for (_, _, id, value) in tags.text_fields() {
        let mut body = vec![1];
        if id == COMMENT_FRAME {
            body.extend_from_slice(b"und\xFF\xFE\0\0");
        }
        body.extend_from_slice(&[0xFF, 0xFE]);
        for unit in value.encode_utf16() {
            body.extend_from_slice(&unit.to_le_bytes());
        }
        frame(id, body)?;
    }
    if let Some(cover) = &tags.cover {
        let mut body = vec![0];
        body.extend_from_slice(cover_picture(cover)?.kind.mime().as_bytes());
        body.push(0);
        body.push(3);
        body.push(0);
        body.extend_from_slice(cover);
        frame(b"APIC", body)?;
    }
    frames.extend_from_slice(kept);
    // The size is “synchsafe”: 7 bits per byte.
    let size = u32_len(frames.len())?;
    if size >= 1 << 28 {
        return Err(too_large());
    }
    let mut tag = b"ID3\x03\x00\x00".to_vec();
    tag.extend(
        (0..4)
            .rev()
            .map(|shift| ((size >> (7 * shift)) & 0x7F) as u8),
    );
    tag.extend(frames);
    Ok(tag)
}

/// Manufacturer identifier in the comment block, e.g. ‘openAudioLibrary 0.2.7’.
fn vendor() -> String {
    format!("openAudioLibrary {}", crate::app_version())
}

/// Contents of a FLAC-`PICTURE` block (front, JPEG or PNG); in Ogg the same content is
/// base64 encoded as `METADATA_BLOCK_PICTURE`.
fn picture_body(cover: &[u8]) -> io::Result<Vec<u8>> {
    let picture_info = cover_picture(cover)?;
    let (width, height, depth) = picture_info.dimensions()?;
    let mime = picture_info.kind.mime().as_bytes();
    let mut picture = Vec::new();
    picture.extend_from_slice(&3u32.to_be_bytes());
    picture.extend_from_slice(&u32_len(mime.len())?.to_be_bytes());
    picture.extend_from_slice(mime);
    picture.extend_from_slice(&0u32.to_be_bytes());
    picture.extend_from_slice(&width.to_be_bytes());
    picture.extend_from_slice(&height.to_be_bytes());
    picture.extend_from_slice(&depth.to_be_bytes());
    picture.extend_from_slice(&0u32.to_be_bytes());
    picture.extend_from_slice(&u32_len(cover.len())?.to_be_bytes());
    picture.extend_from_slice(cover);
    Ok(picture)
}

/// Vorbis-style comments (`NAME`, value), with cover for Ogg.
pub fn vorbis_comments(tags: &Tags, with_picture: bool) -> io::Result<Vec<(String, String)>> {
    let mut comments: Vec<(String, String)> = tags
        .text_fields()
        .map(|(name, _, _, value)| (name.to_owned(), value.to_owned()))
        .collect();
    if let (true, Some(cover)) = (with_picture, &tags.cover) {
        comments.push((
            "METADATA_BLOCK_PICTURE".into(),
            base64(&picture_body(cover)?),
        ));
    }
    Ok(comments)
}

/// Comment block: Manufacturers and fields, lengths in Little Endian (Vorbis I
/// specification, Section 5; RFC 7845, Section 5.2).
fn comment_block(comments: &[(String, String)]) -> io::Result<Vec<u8>> {
    let mut block = Vec::new();
    let vendor = vendor();
    block.extend_from_slice(&u32_len(vendor.len())?.to_le_bytes());
    block.extend_from_slice(vendor.as_bytes());
    block.extend_from_slice(&u32_len(comments.len())?.to_le_bytes());
    for (name, value) in comments {
        let field = format!("{name}={value}");
        block.extend_from_slice(&u32_len(field.len())?.to_le_bytes());
        block.extend_from_slice(field.as_bytes());
    }
    Ok(block)
}

/// `OpusTags` packet (RFC 7845, Section 5.2).
pub fn opus_tags_packet(tags: &Tags) -> io::Result<Vec<u8>> {
    let mut packet = b"OpusTags".to_vec();
    packet.extend(comment_block(&vorbis_comments(tags, true)?)?);
    Ok(packet)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let value = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for index in 0..4 {
            let digit = ALPHABET.get((value >> (18 - 6 * index)) as usize & 63);
            if let (true, Some(&digit)) = (index <= chunk.len(), digit) {
                text.push(char::from(digit));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// Metadata blocks for FLAC behind `STREAMINFO`; the last one bears the end mark.
pub fn flac_blocks(tags: &Tags) -> io::Result<Vec<u8>> {
    let mut blocks: Vec<(u8, Vec<u8>)> = vec![(4, comment_block(&vorbis_comments(tags, false)?)?)];
    if let Some(cover) = &tags.cover {
        blocks.push((6, picture_body(cover)?));
    }
    let count = blocks.len();
    let mut bytes = Vec::new();
    for (index, (kind, body)) in blocks.into_iter().enumerate() {
        let length = u32_len(body.len())?;
        if length >= 1 << 24 {
            return Err(too_large());
        }
        let last = if index + 1 == count { 0x80 } else { 0 };
        bytes.push(last | kind);
        bytes.extend_from_slice(&length.to_be_bytes()[1..]);
        bytes.extend(body);
    }
    Ok(bytes)
}

/// Writes the tags as `ID3v2`.3 in front of an MP3 file (file is rewritten). Without
/// information, it remains unchanged. Measured: The Windows MP3 encoder itself creates an
/// `ID3v2`.3 tag (`TFLT` and `COMM` with `iTunSMPB`, the information on pre- and post-run).
/// Its framework is preserved; only the frameworks of the specifications and `COMM` without
/// description are replaced.
pub fn prepend_id3(path: &Path, tags: &Tags) -> io::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let (kept, audio) = if file.starts_with(b"ID3") {
        let unsupported = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                tr!(
                    "Vorhandener ID3-Tag ist nicht v2.3 ohne Zusatzkopf",
                    "Existing ID3 tag is not v2.3 without extended header"
                ),
            )
        };
        let Some([_, _, _, 3, _, 0, size @ ..]) = file.get(..10) else {
            return Err(unsupported());
        };
        let size = size
            .iter()
            .fold(0usize, |size, &byte| (size << 7) | usize::from(byte & 0x7F));
        let end = 10 + size;
        let frames = file.get(10..end).ok_or_else(unsupported)?;
        let audio = file.get(end..).unwrap_or_default();
        let mut kept = Vec::new();
        let mut at = 0;
        while let Some([id @ .., l0, l1, l2, l3, _, _]) = frames.get(at..at + 10) {
            if id.first() == Some(&0) {
                break;
            }
            let length = u32::from_be_bytes([*l0, *l1, *l2, *l3]) as usize;
            let frame = frames.get(at..at + 10 + length).ok_or_else(unsupported)?;
            let ours = matches!(
                id,
                b"TIT2" | b"TPE1" | b"TALB" | b"TYER" | b"TDRC" | b"TRCK" | b"TCON" | b"APIC"
            ) || (id == COMMENT_FRAME
                && frame.get(10..).is_some_and(comment_without_description));
            if !ours {
                kept.extend_from_slice(frame);
            }
            at += 10 + length;
        }
        (kept, audio)
    } else {
        (Vec::new(), file.as_slice())
    };
    let mut bytes = id3_tag_with(tags, &kept)?;
    bytes.extend_from_slice(audio);
    std::fs::write(path, bytes)
}

/// `COMM` with blank short description: coding, language (3 bytes), then immediately the end
/// character of the coding, in the case of UTF-16 also after a BOM (`ID3v2`.3, Section
/// 4.11).
fn comment_without_description(body: &[u8]) -> bool {
    let Some((&encoding, rest)) = body.split_first() else {
        return false;
    };
    let description = rest.get(3..).unwrap_or_default();
    if matches!(encoding, 1 | 2) {
        matches!(
            description,
            [0, 0, ..] | [0xFF, 0xFE, 0, 0, ..] | [0xFE, 0xFF, 0, 0, ..]
        )
    } else {
        description.first() == Some(&0)
    }
}

fn mp4_box(kind: [u8; 4], body: &[u8]) -> io::Result<Vec<u8>> {
    let mut bytes = u32_len(8 + body.len())?.to_be_bytes().to_vec();
    bytes.extend_from_slice(&kind);
    bytes.extend_from_slice(body);
    Ok(bytes)
}

/// Children of an MP4 container as (type, content).
fn mp4_children(mut body: &[u8]) -> io::Result<Vec<([u8; 4], Vec<u8>)>> {
    let mut children = Vec::new();
    while !body.is_empty() {
        let Some(&[s0, s1, s2, s3, k0, k1, k2, k3]) = body.get(..8) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                crate::tr!("MP4-Box abgeschnitten", "MP4 box cut off"),
            ));
        };
        let size = u32::from_be_bytes([s0, s1, s2, s3]) as usize;
        let (Some(child), Some(rest)) = (body.get(8..size), body.get(size..)) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("MP4-Box ungültig", "MP4 box invalid"),
            ));
        };
        children.push(([k0, k1, k2, k3], child.to_vec()));
        body = rest;
    }
    Ok(children)
}

fn mp4_join(children: &[([u8; 4], Vec<u8>)]) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for (kind, body) in children {
        bytes.extend(mp4_box(*kind, body)?);
    }
    Ok(bytes)
}

/// Replace the child `kind` or attach it; `change` gets the previous content (empty if it
/// was missing).
fn mp4_update(
    children: &mut Vec<([u8; 4], Vec<u8>)>,
    kind: [u8; 4],
    change: impl FnOnce(Vec<u8>) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    match children.iter_mut().find(|(found, _)| *found == kind) {
        Some((_, body)) => *body = change(std::mem::take(body))?,
        None => children.push((kind, change(Vec::new())?)),
    }
    Ok(())
}

/// The `ilst` entries for `tags`, each with an `data` box.
fn mp4_items(tags: &Tags) -> io::Result<Vec<([u8; 4], Vec<u8>)>> {
    let mut items: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for (name, value) in [
        (b"\xA9nam", &tags.title),
        (b"\xA9ART", &tags.artist),
        (b"\xA9alb", &tags.album),
        (b"\xA9day", &tags.year),
        (b"\xA9gen", &tags.genre),
        (b"\xA9cmt", &tags.comment),
    ] {
        let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
            continue;
        };
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(value.as_bytes());
        items.push((*name, mp4_box(*b"data", &data)?));
    }
    if let Some(track) = tags
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        // Type 0, then two null bytes, number, total number and two null bytes (mutagen:
        // `struct.pack(">4H", 0, track, total, 0)`).
        let Some((number, total)) = parse_track(track) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!(
                    "Tracknummer lässt sich in M4A nicht speichern",
                    "Track number cannot be stored in M4A"
                ),
            ));
        };
        let mut data = vec![0u8; 10];
        data.extend_from_slice(&number.to_be_bytes());
        data.extend_from_slice(&total.to_be_bytes());
        data.extend_from_slice(&[0, 0]);
        items.push((*b"trkn", mp4_box(*b"data", &data)?));
    }
    if let Some(cover) = &tags.cover {
        let kind: u8 = match cover_picture(cover)?.kind {
            ImageKind::Jpeg => 13,
            ImageKind::Png => 14,
        };
        let mut data = vec![0, 0, 0, kind, 0, 0, 0, 0];
        data.extend_from_slice(cover);
        items.push((*b"covr", mp4_box(*b"data", &data)?));
    }
    Ok(items)
}

/// iTunes data in `moov/udta/meta/ilst`; existing boxes will be added, other entries will
/// remain. Only possible if `moov` is the last box of the file: Then no media data position
/// (`stco`) is shifted. Measured: The Windows encoder writes `ftyp`, `uuid`, `mdat`, `moov`;
/// in `moov` is `udta` with `meta` (`hdlr` `mdir`, empty `ilst`) and `Xtra`.
pub fn append_to_mp4(path: &Path, tags: &Tags) -> io::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.seek(SeekFrom::End(0))?;
    let mut at = 0u64;
    let mut moov = None;
    while at + 8 <= length {
        let mut header = [0u8; 8];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut header)?;
        let size = u64::from(u32::from_be_bytes(
            header[..4].try_into().unwrap_or_default(),
        ));
        if size < 8 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!(
                    "MP4-Box mit 64-Bit- oder offener Größe wird nicht bearbeitet",
                    "MP4 box with 64-bit or open size is not edited"
                ),
            ));
        }
        if &header[4..] == b"moov" {
            moov = Some((at, size));
        }
        at += size;
    }
    let Some((start, size)) = moov.filter(|(start, size)| start + size == length && at == length)
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "moov ist nicht die letzte Box; Tags würden Datenpositionen verschieben",
                "moov is not the last box; tags would move data positions"
            ),
        ));
    };
    let mut body = vec![0u8; usize::try_from(size - 8).map_err(|_| too_large())?];
    file.seek(SeekFrom::Start(start + 8))?;
    file.read_exact(&mut body)?;

    let items = mp4_items(tags)?;

    let mut moov_children = mp4_children(&body)?;
    mp4_update(&mut moov_children, *b"udta", |udta| {
        let mut udta = mp4_children(&udta)?;
        mp4_update(&mut udta, *b"meta", |meta| {
            // `meta` is a full box: four bytes version and flags in advance.
            let (version, rest) = if meta.is_empty() {
                (vec![0u8; 4], Vec::new())
            } else if let Some((version, rest)) = meta.split_first_chunk::<4>() {
                (version.to_vec(), rest.to_vec())
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!("meta ungültig", "meta invalid"),
                ));
            };
            let mut meta = mp4_children(&rest)?;
            if !meta.iter().any(|(kind, _)| kind == b"hdlr") {
                let mut handler = vec![0u8; 8];
                handler.extend_from_slice(b"mdirappl");
                handler.extend_from_slice(&[0u8; 9]);
                meta.insert(0, (*b"hdlr", handler));
            }
            mp4_update(&mut meta, *b"ilst", |ilst| {
                let mut list: Vec<([u8; 4], Vec<u8>)> = mp4_children(&ilst)?
                    .into_iter()
                    .filter(|(kind, _)| {
                        // A genre as text also replaces the genre number.
                        let replaced_genre = kind == b"gnre" && tags.genre.is_some();
                        !replaced_genre && !items.iter().any(|(ours, _)| ours == kind)
                    })
                    .collect();
                list.extend(items.iter().cloned());
                mp4_join(&list)
            })?;
            let mut bytes = version;
            bytes.extend(mp4_join(&meta)?);
            Ok(bytes)
        })?;
        mp4_join(&udta)
    })?;
    let moov = mp4_box(*b"moov", &mp4_join(&moov_children)?)?;
    file.set_len(start)?;
    file.seek(SeekFrom::Start(start))?;
    file.write_all(&moov)?;
    file.sync_all()
}

/// Read the specifications of a WAV, FLAC, MP3, M4A or Ogg file with the readers of the tag
/// editor.
///
/// # Errors
///
/// File unreadable, format unknown or tags unreadable.
pub fn read(path: &Path) -> io::Result<Tags> {
    Ok(Tags::from(crate::tag_editor::load(path)?.fields))
}

pub(crate) fn jpeg_size(bytes: &[u8]) -> io::Result<(u32, u32)> {
    let reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    reader
        .into_dimensions()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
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

    fn tags(cover: Option<Vec<u8>>) -> Tags {
        Tags {
            title: Some("Club Bizarre".into()),
            artist: Some("Artist & Co".into()),
            album: Some(" An Album ".into()),
            year: Some("1998".into()),
            track: Some("3/12".into()),
            genre: Some("Pop".into()),
            comment: Some("A comment".into()),
            cover,
        }
    }

    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4]))
            .write_to(&mut io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn jpeg() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(3, 2, image::Rgb([10, 200, 30]))
            .write_to(&mut io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        bytes
    }

    fn wav(path: &Path, samples: &[i16]) {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for &sample in samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
    }

    /// Chunks behind the RIFF header as (identification, content).
    fn chunks(bytes: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
        let mut result = Vec::new();
        let mut at = 12;
        while at + 8 <= bytes.len() {
            let id: [u8; 4] = bytes[at..at + 4].try_into().unwrap();
            let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            result.push((id, bytes[at + 8..at + 8 + size].to_vec()));
            at += 8 + size + size % 2;
        }
        assert_eq!(at, bytes.len());
        result
    }

    #[test]
    fn wav_keeps_its_audio_and_gets_info_and_id3() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let samples: Vec<i16> = (0..2000).map(|i| (i as i16).wrapping_mul(331)).collect();
        wav(&path, &samples);
        let cover = jpeg();
        append_to_wav(&path, &tags(Some(cover.clone()))).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        let found = chunks(&bytes);
        let ids: Vec<&[u8; 4]> = found.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [b"fmt ", b"data", b"LIST", b"id3 "]);
        let info = &found[2].1;
        assert!(info.starts_with(b"INFO"));
        assert!(info.windows(13).any(|w| w == b"Club Bizarre\0"));
        assert!(info.windows(8).any(|w| w == b"An Album"));
        let id3 = &found[3].1;
        assert!(id3.starts_with(b"ID3\x03\x00"));
        assert!(id3.windows(4).any(|w| w == b"APIC"));
        assert!(id3.windows(cover.len()).any(|w| w == cover.as_slice()));
        // The audio data can be read unchanged.
        let decoded: Vec<i16> = hound::WavReader::open(&path)
            .unwrap()
            .samples::<i16>()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(decoded, samples);
    }

    #[test]
    fn empty_tags_leave_the_wav_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        wav(&path, &[1, 2, 3, 4]);
        let before = std::fs::read(&path).unwrap();
        append_to_wav(&path, &Tags::default()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let not_wav = dir.path().join("b.wav");
        std::fs::write(&not_wav, b"no RIFF and no WAVE either").unwrap();
        assert!(append_to_wav(&not_wav, &tags(None)).is_err());
    }

    #[test]
    fn flac_blocks_are_well_formed() {
        let cover = jpeg();
        let bytes = flac_blocks(&tags(Some(cover.clone()))).unwrap();
        // VORBIS_COMMENT, then PICTURE as the last block.
        assert_eq!(bytes[0], 4);
        let first = u32::from_be_bytes([0, bytes[1], bytes[2], bytes[3]]) as usize;
        let second = 4 + first;
        assert_eq!(bytes[second], 0x80 | 6);
        let length =
            u32::from_be_bytes([0, bytes[second + 1], bytes[second + 2], bytes[second + 3]])
                as usize;
        assert_eq!(second + 4 + length, bytes.len());
        let picture = &bytes[second + 4..];
        // Width and height from the JPEG.
        assert_eq!(&picture[22..26], &3u32.to_be_bytes());
        assert_eq!(&picture[26..30], &2u32.to_be_bytes());
        assert!(picture.ends_with(&cover));
        // Without cover only the comment block, marked last.
        let only = flac_blocks(&tags(None)).unwrap();
        assert_eq!(only[0], 0x80 | 4);
        let text = String::from_utf8_lossy(&only);
        assert!(text.contains("ARTIST=Artist & Co"));
        assert!(text.contains("ALBUM=An Album"));
        assert!(text.contains("DATE=1998"));
    }

    #[test]
    fn tags_written_to_wav_and_flac_are_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        wav(&path, &[1, 2, 3, 4]);
        assert_eq!(read(&path).unwrap(), Tags::default());
        let cover = jpeg();
        let mut written = tags(Some(cover.clone()));
        append_to_wav(&path, &written).unwrap();
        // It is read without the spaces on the edge.
        written.album = Some("An Album".into());
        assert_eq!(read(&path).unwrap(), written);
        let flac = dir.path().join("a.flac");
        crate::flac::convert_wav_tagged(&path, &flac, None, &written).unwrap();
        assert_eq!(read(&flac).unwrap(), written);
        verify(&flac, &written).unwrap();
        // A PNG cover comes back as well.
        let png_wav = dir.path().join("b.wav");
        wav(&png_wav, &[1, 2, 3, 4]);
        let with_png = Tags {
            cover: Some(png()),
            ..written.clone()
        };
        append_to_wav(&png_wav, &with_png).unwrap();
        assert_eq!(read(&png_wav).unwrap(), with_png);
        // A deviation is called the field.
        let mut other = written.clone();
        other.genre = Some("Jazz".into());
        let error = verify(&flac, &other).unwrap_err().to_string();
        assert!(error.contains("Genre"), "{error}");
        assert!(!error.contains("Jazz"), "{error}");
    }

    #[test]
    fn values_that_a_format_cannot_hold_are_refused() {
        let mut date = tags(None);
        date.year = Some("2001-05-03".into());
        for container in [Container::Mp3, Container::Wav] {
            assert!(check_representable(&date, container).is_err());
        }
        for container in [Container::Flac, Container::Ogg, Container::Mp4] {
            check_representable(&date, container).unwrap();
        }
        let mut track = tags(None);
        track.track = Some("A1".into());
        for container in [Container::Mp3, Container::Wav, Container::Mp4] {
            assert!(check_representable(&track, container).is_err());
        }
        check_representable(&track, Container::Ogg).unwrap();
        let mut gif = tags(None);
        gif.cover = Some(b"GIF89a".to_vec());
        assert!(check_representable(&gif, Container::Flac).is_err());
        check_representable(&tags(Some(png())), Container::Mp3).unwrap();
    }

    #[test]
    fn ogg_comments_carry_the_picture_in_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        let cover = jpeg();
        let comments = vorbis_comments(&tags(Some(cover.clone())), true).unwrap();
        let names: Vec<&str> = comments.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "TITLE",
                "ARTIST",
                "ALBUM",
                "DATE",
                "TRACKNUMBER",
                "GENRE",
                "DESCRIPTION",
                "METADATA_BLOCK_PICTURE"
            ]
        );
        assert_eq!(comments[7].1, base64(&picture_body(&cover).unwrap()));
        let packet = opus_tags_packet(&tags(None)).unwrap();
        assert!(packet.starts_with(b"OpusTags"));
        let text = String::from_utf8_lossy(&packet);
        assert!(text.contains("TITLE=Club Bizarre"));
        assert!(text.contains("ALBUM=An Album"));
        assert!(text.contains("TRACKNUMBER=3/12"));
    }

    #[test]
    fn mp3_and_mp4_tagging_refuses_unsafe_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let mp3 = dir.path().join("a.mp3");
        std::fs::write(&mp3, [0xFF, 0xFB, 0x90, 0x00]).unwrap();
        prepend_id3(&mp3, &tags(None)).unwrap();
        let bytes = std::fs::read(&mp3).unwrap();
        assert!(bytes.starts_with(b"ID3\x03"));
        assert!(bytes.ends_with(&[0xFF, 0xFB, 0x90, 0x00]));
        // An existing tag retains foreign frames; own ones are replaced.
        let mut other = tags(None);
        other.title = Some("New".into());
        let mut existing = b"COMM\x00\x00\x00\x04\x00\x00\x00eng".to_vec();
        existing.extend_from_slice(&[0; 6]);
        let mut file = id3_tag_with(&tags(None), &existing).unwrap();
        file.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        std::fs::write(&mp3, &file).unwrap();
        prepend_id3(&mp3, &other).unwrap();
        let bytes = std::fs::read(&mp3).unwrap();
        let read_back = read(&mp3).unwrap();
        assert_eq!(read_back.title.as_deref(), Some("New"));
        assert_eq!(read_back.comment.as_deref(), Some("A comment"));
        assert_eq!(read_back.track.as_deref(), Some("3/12"));
        assert_eq!(bytes.windows(4).filter(|w| w == b"TIT2").count(), 1);
        // The foreign COMM frame with description remains next to your own.
        assert_eq!(bytes.windows(4).filter(|w| w == b"COMM").count(), 2);
        assert!(bytes.ends_with(&[0xFF, 0xFB, 0x90, 0x00]));
        // ID3v2.4 is not touched.
        let mut v4 = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        v4.extend_from_slice(&[0xFF, 0xFB]);
        std::fs::write(&mp3, &v4).unwrap();
        assert!(prepend_id3(&mp3, &other).is_err());
        assert_eq!(std::fs::read(&mp3).unwrap(), v4);
        // moov before mdat: Tags would move data positions.
        let mp4 = dir.path().join("a.m4a");
        let mut layout = mp4_box(*b"ftyp", b"M4A ").unwrap();
        layout.extend(mp4_box(*b"moov", &mp4_box(*b"mvhd", &[0; 4]).unwrap()).unwrap());
        layout.extend(mp4_box(*b"mdat", &[1, 2, 3]).unwrap());
        std::fs::write(&mp4, &layout).unwrap();
        assert!(append_to_mp4(&mp4, &tags(None)).is_err());
        assert_eq!(std::fs::read(&mp4).unwrap(), layout);
        // moov at the end: udta is attached, the size of moov grows.
        let mut layout = mp4_box(*b"ftyp", b"M4A ").unwrap();
        layout.extend(mp4_box(*b"mdat", &[1, 2, 3]).unwrap());
        let moov_at = layout.len();
        layout.extend(mp4_box(*b"moov", &mp4_box(*b"mvhd", &[0; 4]).unwrap()).unwrap());
        std::fs::write(&mp4, &layout).unwrap();
        append_to_mp4(&mp4, &tags(None)).unwrap();
        let bytes = std::fs::read(&mp4).unwrap();
        assert_eq!(bytes[..moov_at], layout[..moov_at]);
        let moov_size = u32::from_be_bytes(bytes[moov_at..moov_at + 4].try_into().unwrap());
        assert_eq!(moov_at + moov_size as usize, bytes.len());
        assert!(bytes.windows(4).any(|w| w == b"udta"));
        assert!(bytes.windows(12).any(|w| w == b"Club Bizarre"));
        assert!(bytes.windows(4).any(|w| w == b"\xA9day"));
        // As measured: udta with meta, hdlr and empty ilst, plus Xtra.
        let mut handler = vec![0u8; 8];
        handler.extend_from_slice(b"mdir");
        handler.extend_from_slice(&[0u8; 13]);
        let mut meta = vec![0u8; 4];
        meta.extend(mp4_box(*b"hdlr", &handler).unwrap());
        meta.extend(mp4_box(*b"ilst", &[]).unwrap());
        let mut udta = mp4_box(*b"meta", &meta).unwrap();
        udta.extend(mp4_box(*b"Xtra", &[]).unwrap());
        let mut moov = mp4_box(*b"mvhd", &[0; 4]).unwrap();
        moov.extend(mp4_box(*b"udta", &udta).unwrap());
        let mut layout = mp4_box(*b"ftyp", b"M4A ").unwrap();
        layout.extend(mp4_box(*b"mdat", &[1, 2, 3]).unwrap());
        layout.extend(mp4_box(*b"moov", &moov).unwrap());
        std::fs::write(&mp4, &layout).unwrap();
        append_to_mp4(&mp4, &tags(None)).unwrap();
        let bytes = std::fs::read(&mp4).unwrap();
        assert_eq!(bytes.windows(4).filter(|w| w == b"udta").count(), 1);
        assert_eq!(bytes.windows(4).filter(|w| w == b"ilst").count(), 1);
        assert!(bytes.windows(4).any(|w| w == b"Xtra"));
        let children = mp4_children(&bytes).unwrap();
        let kinds: Vec<&[u8; 4]> = children.iter().map(|(kind, _)| kind).collect();
        assert_eq!(kinds, [b"ftyp", b"mdat", b"moov"]);
        // A second run replaces the entries instead of doubling them.
        append_to_mp4(&mp4, &tags(None)).unwrap();
        let again = std::fs::read(&mp4).unwrap();
        assert_eq!(again.len(), bytes.len());
    }
}
