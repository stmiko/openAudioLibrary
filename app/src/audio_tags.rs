//! Angaben zum Titel in gespeicherten Aufnahmen.
//!
//! WAV bekommt am Dateiende einen `LIST`-Chunk vom Typ `INFO` (Titel,
//! Künstler, Album) und einen `id3 `-Chunk mit ID3v2.3 (dieselben Angaben und
//! das Cover). Die Audiodaten bleiben unverändert. FLAC bekommt hinter
//! `STREAMINFO` einen `VORBIS_COMMENT`- und gegebenenfalls einen
//! `PICTURE`-Block (RFC 9639, Abschnitte 8.6 und 8.8). Für die Seite
//! „Konvertierung“ liest [`read`] diese Angaben wieder und schreibt sie in
//! MP3 (ID3v2.3 vorn), M4A (`moov/udta/meta/ilst`), Ogg Opus (`OpusTags`) und
//! Ogg Vorbis (Kommentarkopf); das Cover in Ogg als
//! `METADATA_BLOCK_PICTURE`.

#![forbid(unsafe_code)]

use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

/// Was über einen Titel bekannt ist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Erscheinungsjahr, vier Ziffern.
    pub year: Option<String>,
    /// Coverbild als JPEG.
    pub cover: Option<Vec<u8>>,
}

impl Tags {
    pub fn is_empty(&self) -> bool {
        self.text_fields().next().is_none() && self.cover.is_none()
    }

    /// Belegte Textfelder als (Vorbis-Name, RIFF-Kennung, ID3-Kennung, Wert).
    fn text_fields(&self) -> impl Iterator<Item = (&'static str, &[u8; 4], &[u8; 4], &str)> {
        [
            ("TITLE", b"INAM", b"TIT2", &self.title),
            ("ARTIST", b"IART", b"TPE1", &self.artist),
            ("ALBUM", b"IPRD", b"TALB", &self.album),
            ("DATE", b"ICRD", b"TYER", &self.year),
        ]
        .into_iter()
        .filter_map(|(vorbis, riff, id3, value)| {
            let value = value.as_deref()?.trim();
            (!value.is_empty()).then_some((vorbis, riff, id3, value))
        })
    }
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Tag ist zu groß")
}

fn u32_len(length: usize) -> io::Result<u32> {
    u32::try_from(length).map_err(|_| too_large())
}

/// Hängt die Tags als `LIST/INFO`- und `id3 `-Chunk an eine WAV-Datei an und
/// passt die RIFF-Länge an. Ohne Angaben bleibt die Datei unverändert.
///
/// Scheitert das Schreiben, wird die Datei auf ihre alte Länge und ihren
/// alten Kopf zurückgesetzt.
///
/// # Errors
///
/// Keine RIFF/WAVE-Datei, zu große Tags, Schreibfehler; scheitert auch das
/// Zurücksetzen, nennt der Fehler beides.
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
            "Keine RIFF/WAVE-Datei",
        ));
    }
    let original_riff = [header[4], header[5], header[6], header[7]];
    let original_end = file.seek(SeekFrom::End(0))?;
    // Chunks beginnen auf geraden Positionen.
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
            format!("{error}; Datei konnte nicht zurückgesetzt werden: {restore}"),
        ),
    })
}

fn info_chunk(tags: &Tags) -> io::Result<Option<Vec<u8>>> {
    let mut body = b"INFO".to_vec();
    for (_, id, _, value) in tags.text_fields() {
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

/// ID3v2.3-Tag: Textrahmen in UTF-16 mit BOM, Cover als `APIC`
/// (Bildtyp 3, Vorderseite).
fn id3_tag(tags: &Tags) -> io::Result<Vec<u8>> {
    id3_tag_with(tags, &[])
}

/// Wie [`id3_tag`], mit weiteren fertigen ID3v2.3-Rahmen dahinter.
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
        let mut body = vec![1, 0xFF, 0xFE];
        for unit in value.encode_utf16() {
            body.extend_from_slice(&unit.to_le_bytes());
        }
        frame(id, body)?;
    }
    if let Some(cover) = &tags.cover {
        let mut body = vec![0];
        body.extend_from_slice(b"image/jpeg\0");
        body.push(3);
        body.push(0);
        body.extend_from_slice(cover);
        frame(b"APIC", body)?;
    }
    frames.extend_from_slice(kept);
    // Die Größe steht „synchsafe“: je Byte 7 Bit.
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

/// Herstellerkennung im Kommentarblock, z. B. „openAudioLibrary 0.2.7“.
fn vendor() -> String {
    format!("openAudioLibrary {}", crate::app_version())
}

/// Inhalt eines FLAC-`PICTURE`-Blocks (Vorderseite, JPEG); in Ogg derselbe
/// Inhalt base64-kodiert als `METADATA_BLOCK_PICTURE`.
fn picture_body(cover: &[u8]) -> io::Result<Vec<u8>> {
    let (width, height) = jpeg_size(cover)?;
    let mut picture = Vec::new();
    picture.extend_from_slice(&3u32.to_be_bytes());
    picture.extend_from_slice(&10u32.to_be_bytes());
    picture.extend_from_slice(b"image/jpeg");
    picture.extend_from_slice(&0u32.to_be_bytes());
    picture.extend_from_slice(&width.to_be_bytes());
    picture.extend_from_slice(&height.to_be_bytes());
    picture.extend_from_slice(&24u32.to_be_bytes());
    picture.extend_from_slice(&0u32.to_be_bytes());
    picture.extend_from_slice(&u32_len(cover.len())?.to_be_bytes());
    picture.extend_from_slice(cover);
    Ok(picture)
}

/// Kommentare im Vorbis-Stil (`NAME`, Wert), mit Cover für Ogg.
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

/// Kommentarblock: Hersteller und Felder, Längen in Little Endian
/// (Vorbis-I-Spezifikation, Abschnitt 5; RFC 7845, Abschnitt 5.2).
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

/// `OpusTags`-Paket (RFC 7845, Abschnitt 5.2).
pub fn opus_tags_packet(tags: &Tags) -> io::Result<Vec<u8>> {
    let mut packet = b"OpusTags".to_vec();
    packet.extend(comment_block(&vorbis_comments(tags, true)?)?);
    Ok(packet)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 {
            if index <= chunk.len() {
                text.push(char::from(
                    ALPHABET[(value >> (18 - 6 * index)) as usize & 63],
                ));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// Metadatenblöcke für FLAC hinter `STREAMINFO`; der letzte trägt das
/// Endkennzeichen.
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

/// Schreibt die Tags als ID3v2.3 vor eine MP3-Datei (Datei wird neu
/// geschrieben). Ohne Angaben bleibt sie unverändert. Gemessen: Der
/// Windows-MP3-Encoder legt selbst einen ID3v2.3-Tag an (`TFLT` und `COMM`
/// mit `iTunSMPB`, den Angaben zu Vor- und Nachlauf). Dessen Rahmen bleiben
/// erhalten, nur Titel, Künstler, Album, Jahr und Cover werden ersetzt.
pub fn prepend_id3(path: &Path, tags: &Tags) -> io::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let (kept, audio) = if file.starts_with(b"ID3") {
        let unsupported = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Vorhandener ID3-Tag ist nicht v2.3 ohne Zusatzkopf",
            )
        };
        if file.len() < 10 || file[3] != 3 || file[5] != 0 {
            return Err(unsupported());
        }
        let size = file[6..10]
            .iter()
            .fold(0usize, |size, &byte| (size << 7) | usize::from(byte & 0x7F));
        let end = 10 + size;
        let frames = file.get(10..end).ok_or_else(unsupported)?;
        let mut kept = Vec::new();
        let mut at = 0;
        while at + 10 <= frames.len() && frames[at] != 0 {
            let length =
                u32::from_be_bytes(frames[at + 4..at + 8].try_into().unwrap_or_default()) as usize;
            let frame = frames.get(at..at + 10 + length).ok_or_else(unsupported)?;
            if !matches!(&frame[..4], b"TIT2" | b"TPE1" | b"TALB" | b"TYER" | b"APIC") {
                kept.extend_from_slice(frame);
            }
            at += 10 + length;
        }
        (kept, &file[end..])
    } else {
        (Vec::new(), &file[..])
    };
    let mut bytes = id3_tag_with(tags, &kept)?;
    bytes.extend_from_slice(audio);
    std::fs::write(path, bytes)
}

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> io::Result<Vec<u8>> {
    let mut bytes = u32_len(8 + body.len())?.to_be_bytes().to_vec();
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(body);
    Ok(bytes)
}

/// Kinder eines MP4-Containers als (Art, Inhalt).
fn mp4_children(mut body: &[u8]) -> io::Result<Vec<([u8; 4], Vec<u8>)>> {
    let mut children = Vec::new();
    while !body.is_empty() {
        let header = body
            .get(..8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MP4-Box abgeschnitten"))?;
        let size = u32::from_be_bytes(header[..4].try_into().unwrap_or_default()) as usize;
        let child = body
            .get(8..size)
            .filter(|_| size >= 8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MP4-Box ungültig"))?;
        children.push((header[4..8].try_into().unwrap_or_default(), child.to_vec()));
        body = &body[size..];
    }
    Ok(children)
}

fn mp4_join(children: &[([u8; 4], Vec<u8>)]) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for (kind, body) in children {
        bytes.extend(mp4_box(kind, body)?);
    }
    Ok(bytes)
}

/// Ersetzt das Kind `kind` oder hängt es an; `change` bekommt den bisherigen
/// Inhalt (leer, wenn es fehlte).
fn mp4_update(
    children: &mut Vec<([u8; 4], Vec<u8>)>,
    kind: &[u8; 4],
    change: impl FnOnce(Vec<u8>) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    match children.iter_mut().find(|(found, _)| found == kind) {
        Some((_, body)) => *body = change(std::mem::take(body))?,
        None => children.push((*kind, change(Vec::new())?)),
    }
    Ok(())
}

/// iTunes-Angaben in `moov/udta/meta/ilst`; vorhandene Boxen werden
/// ergänzt, andere Einträge bleiben. Nur möglich, wenn `moov` die letzte Box
/// der Datei ist: Dann verschiebt sich keine Mediendaten-Position (`stco`).
/// Gemessen: Der Windows-Encoder schreibt `ftyp`, `uuid`, `mdat`, `moov`;
/// in `moov` steht `udta` mit `meta` (`hdlr` `mdir`, leere `ilst`) und `Xtra`.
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
                "MP4-Box mit 64-Bit- oder offener Größe wird nicht bearbeitet",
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
            "moov ist nicht die letzte Box; Tags würden Datenpositionen verschieben",
        ));
    };
    let mut body = vec![0u8; usize::try_from(size - 8).map_err(|_| too_large())?];
    file.seek(SeekFrom::Start(start + 8))?;
    file.read_exact(&mut body)?;

    let mut items: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for (name, value) in [
        (b"\xA9nam", &tags.title),
        (b"\xA9ART", &tags.artist),
        (b"\xA9alb", &tags.album),
        (b"\xA9day", &tags.year),
    ] {
        let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
            continue;
        };
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(value.as_bytes());
        items.push((*name, mp4_box(b"data", &data)?));
    }
    if let Some(cover) = &tags.cover {
        let mut data = vec![0, 0, 0, 13, 0, 0, 0, 0];
        data.extend_from_slice(cover);
        items.push((*b"covr", mp4_box(b"data", &data)?));
    }

    let mut moov_children = mp4_children(&body)?;
    mp4_update(&mut moov_children, b"udta", |udta| {
        let mut udta = mp4_children(&udta)?;
        mp4_update(&mut udta, b"meta", |meta| {
            // `meta` ist eine Full Box: vier Bytes Version und Flags vorweg.
            let (version, rest) = if meta.is_empty() {
                (vec![0u8; 4], Vec::new())
            } else if meta.len() >= 4 {
                (meta[..4].to_vec(), meta[4..].to_vec())
            } else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "meta ungültig"));
            };
            let mut meta = mp4_children(&rest)?;
            if !meta.iter().any(|(kind, _)| kind == b"hdlr") {
                let mut handler = vec![0u8; 8];
                handler.extend_from_slice(b"mdirappl");
                handler.extend_from_slice(&[0u8; 9]);
                meta.insert(0, (*b"hdlr", handler));
            }
            mp4_update(&mut meta, b"ilst", |ilst| {
                let mut list: Vec<([u8; 4], Vec<u8>)> = mp4_children(&ilst)?
                    .into_iter()
                    .filter(|(kind, _)| !items.iter().any(|(ours, _)| ours == kind))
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
    let moov = mp4_box(b"moov", &mp4_join(&moov_children)?)?;
    file.set_len(start)?;
    file.seek(SeekFrom::Start(start))?;
    file.write_all(&moov)?;
    file.sync_all()
}

/// Liest Titel, Künstler, Album, Jahr und Cover aus einer WAV (`LIST/INFO`,
/// `id3 `) oder FLAC (`VORBIS_COMMENT`, `PICTURE`). Andere Dateien und
/// Dateien ohne Angaben ergeben leere Tags.
pub fn read(path: &Path) -> io::Result<Tags> {
    let mut file = std::fs::File::open(path)?;
    let mut magic = [0u8; 12];
    if file.read(&mut magic)? < 12 {
        return Ok(Tags::default());
    }
    if &magic[..4] == b"RIFF" && &magic[8..] == b"WAVE" {
        read_wav(&mut file)
    } else if &magic[..4] == b"fLaC" {
        read_flac(&mut file)
    } else {
        Ok(Tags::default())
    }
}

/// Größter Chunk oder Block, der für Tags gelesen wird.
const MAX_TAG_BYTES: u64 = 16 * 1024 * 1024;

fn read_wav(file: &mut std::fs::File) -> io::Result<Tags> {
    let length = file.seek(SeekFrom::End(0))?;
    let mut tags = Tags::default();
    let mut id3 = None;
    let mut at = 12u64;
    while at + 8 <= length {
        let mut header = [0u8; 8];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut header)?;
        let size = u64::from(u32::from_le_bytes(
            header[4..].try_into().unwrap_or_default(),
        ));
        let kind = &header[..4];
        if (kind == b"LIST" || kind == b"id3 " || kind == b"ID3 ") && size <= MAX_TAG_BYTES {
            let mut body = vec![0u8; size as usize];
            file.read_exact(&mut body)?;
            if kind == b"LIST" && body.starts_with(b"INFO") {
                read_info(&body[4..], &mut tags);
            } else if kind != b"LIST" {
                id3 = Some(body);
            }
        }
        at += 8 + size + size % 2;
    }
    if let Some(body) = id3 {
        let found = read_id3(&body);
        tags.title = tags.title.or(found.title);
        tags.artist = tags.artist.or(found.artist);
        tags.album = tags.album.or(found.album);
        tags.year = tags.year.or(found.year);
        tags.cover = found.cover;
    }
    Ok(tags)
}

fn clean(text: String) -> Option<String> {
    let text = text.trim_matches(char::from(0)).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn read_info(mut body: &[u8], tags: &mut Tags) {
    while body.len() >= 8 {
        let size = u32::from_le_bytes(body[4..8].try_into().unwrap_or_default()) as usize;
        let Some(value) = body.get(8..8 + size) else {
            return;
        };
        let text = clean(String::from_utf8_lossy(value).into_owned());
        match &body[..4] {
            b"INAM" => tags.title = text,
            b"IART" => tags.artist = text,
            b"IPRD" => tags.album = text,
            b"ICRD" => tags.year = text,
            _ => {}
        }
        body = body.get(8 + size + size % 2..).unwrap_or_default();
    }
}

/// Text eines ID3-Rahmens nach seinem Kodierungsbyte.
fn id3_text(encoding: u8, bytes: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], big: bool| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                if big {
                    u16::from_be_bytes([pair[0], pair[1]])
                } else {
                    u16::from_le_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    let text = match encoding {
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
    clean(text.replace('\u{feff}', ""))
}

fn read_id3(tag: &[u8]) -> Tags {
    let mut tags = Tags::default();
    // Nur v2.3 und v2.4 ohne Unsynchronisation und erweiterten Kopf.
    if tag.len() < 10 || &tag[..3] != b"ID3" || !matches!(tag[3], 3 | 4) || tag[5] & 0xC0 != 0 {
        return tags;
    }
    let synchsafe = |b: &[u8]| {
        b.iter()
            .fold(0usize, |size, &byte| (size << 7) | usize::from(byte & 0x7F))
    };
    let end = (10 + synchsafe(&tag[6..10])).min(tag.len());
    let mut at = 10;
    while at + 10 <= end {
        let id = &tag[at..at + 4];
        if id == [0, 0, 0, 0] {
            break;
        }
        let size = if tag[3] == 4 {
            synchsafe(&tag[at + 4..at + 8])
        } else {
            u32::from_be_bytes(tag[at + 4..at + 8].try_into().unwrap_or_default()) as usize
        };
        let Some(body) = tag.get(at + 10..at + 10 + size) else {
            break;
        };
        if let Some((&encoding, rest)) = body.split_first() {
            match id {
                b"TIT2" => tags.title = id3_text(encoding, rest),
                b"TPE1" => tags.artist = id3_text(encoding, rest),
                b"TALB" => tags.album = id3_text(encoding, rest),
                // ID3v2.4 nennt den Zeitpunkt statt des Jahres.
                b"TYER" | b"TDRC" => tags.year = id3_text(encoding, rest),
                b"APIC" if tags.cover.is_none() => tags.cover = apic_jpeg(encoding, rest),
                _ => {}
            }
        }
        at += 10 + size;
    }
    tags
}

/// Bilddaten eines `APIC`-Rahmens, wenn es ein JPEG ist.
fn apic_jpeg(encoding: u8, body: &[u8]) -> Option<Vec<u8>> {
    let mime_end = body.iter().position(|&b| b == 0)?;
    let mime = &body[..mime_end];
    // Bildtyp, dann die Beschreibung bis zum Endzeichen der Kodierung.
    let rest = body.get(mime_end + 2..)?;
    let description_end = if matches!(encoding, 1 | 2) {
        rest.as_chunks::<2>()
            .0
            .iter()
            .position(|pair| pair == &[0, 0])?
            * 2
            + 2
    } else {
        rest.iter().position(|&b| b == 0)? + 1
    };
    let data = rest.get(description_end..)?;
    let jpeg = mime.eq_ignore_ascii_case(b"image/jpeg") || mime.eq_ignore_ascii_case(b"image/jpg");
    (jpeg && data.starts_with(&[0xFF, 0xD8])).then(|| data.to_vec())
}

fn read_flac(file: &mut std::fs::File) -> io::Result<Tags> {
    let mut tags = Tags::default();
    let mut at = 4u64;
    loop {
        let mut header = [0u8; 4];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut header)?;
        let size = u64::from(u32::from_be_bytes([0, header[1], header[2], header[3]]));
        let kind = header[0] & 0x7F;
        if matches!(kind, 4 | 6) && size <= MAX_TAG_BYTES {
            let mut body = vec![0u8; size as usize];
            file.read_exact(&mut body)?;
            if kind == 4 {
                read_comments(&body, &mut tags);
            } else if tags.cover.is_none() {
                tags.cover = picture_jpeg(&body);
            }
        }
        at += 4 + size;
        if header[0] & 0x80 != 0 {
            return Ok(tags);
        }
    }
}

fn read_comments(body: &[u8], tags: &mut Tags) {
    let number = |at: usize| {
        body.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default()) as usize)
    };
    let Some(vendor) = number(0) else {
        return;
    };
    let mut at = 4 + vendor;
    let Some(count) = number(at) else {
        return;
    };
    at += 4;
    for _ in 0..count {
        let Some(length) = number(at) else {
            return;
        };
        let Some(field) = body.get(at + 4..at + 4 + length) else {
            return;
        };
        at += 4 + length;
        let field = String::from_utf8_lossy(field);
        let Some((name, value)) = field.split_once('=') else {
            continue;
        };
        let value = clean(value.to_owned());
        match name.to_ascii_uppercase().as_str() {
            "TITLE" if tags.title.is_none() => tags.title = value,
            "ARTIST" if tags.artist.is_none() => tags.artist = value,
            "ALBUM" if tags.album.is_none() => tags.album = value,
            "DATE" if tags.year.is_none() => tags.year = value,
            _ => {}
        }
    }
}

fn picture_jpeg(body: &[u8]) -> Option<Vec<u8>> {
    let number = |at: usize| {
        body.get(at..at + 4)
            .map(|b| u32::from_be_bytes(b.try_into().unwrap_or_default()) as usize)
    };
    let mime_length = number(4)?;
    let mime = body.get(8..8 + mime_length)?;
    let description_at = 8 + mime_length;
    let description_length = number(description_at)?;
    let data_at = description_at + 4 + description_length + 16;
    let data_length = number(data_at)?;
    let data = body.get(data_at + 4..data_at + 4 + data_length)?;
    let jpeg = mime.eq_ignore_ascii_case(b"image/jpeg") || mime.eq_ignore_ascii_case(b"image/jpg");
    (jpeg && data.starts_with(&[0xFF, 0xD8])).then(|| data.to_vec())
}

pub(crate) fn jpeg_size(bytes: &[u8]) -> io::Result<(u32, u32)> {
    let reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    reader
        .into_dimensions()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(cover: Option<Vec<u8>>) -> Tags {
        Tags {
            title: Some("Club Bizarre".into()),
            artist: Some("Künstler & Co".into()),
            album: Some(" Ein Album ".into()),
            year: Some("1998".into()),
            cover,
        }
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

    /// Chunks hinter dem RIFF-Kopf als (Kennung, Inhalt).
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
        assert!(info.windows(9).any(|w| w == b"Ein Album"));
        let id3 = &found[3].1;
        assert!(id3.starts_with(b"ID3\x03\x00"));
        assert!(id3.windows(4).any(|w| w == b"APIC"));
        assert!(id3.windows(cover.len()).any(|w| w == cover.as_slice()));
        // Die Audiodaten sind unverändert lesbar.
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
        std::fs::write(&not_wav, b"kein RIFF und auch kein WAVE").unwrap();
        assert!(append_to_wav(&not_wav, &tags(None)).is_err());
    }

    #[test]
    fn flac_blocks_are_well_formed() {
        let cover = jpeg();
        let bytes = flac_blocks(&tags(Some(cover.clone()))).unwrap();
        // VORBIS_COMMENT, dann PICTURE als letzter Block.
        assert_eq!(bytes[0], 4);
        let first = u32::from_be_bytes([0, bytes[1], bytes[2], bytes[3]]) as usize;
        let second = 4 + first;
        assert_eq!(bytes[second], 0x80 | 6);
        let length =
            u32::from_be_bytes([0, bytes[second + 1], bytes[second + 2], bytes[second + 3]])
                as usize;
        assert_eq!(second + 4 + length, bytes.len());
        let picture = &bytes[second + 4..];
        // Breite und Höhe aus dem JPEG.
        assert_eq!(&picture[22..26], &3u32.to_be_bytes());
        assert_eq!(&picture[26..30], &2u32.to_be_bytes());
        assert!(picture.ends_with(&cover));
        // Ohne Cover nur der Kommentarblock, als letzter markiert.
        let only = flac_blocks(&tags(None)).unwrap();
        assert_eq!(only[0], 0x80 | 4);
        let text = String::from_utf8_lossy(&only);
        assert!(text.contains("ARTIST=Künstler & Co"));
        assert!(text.contains("ALBUM=Ein Album"));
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
        // Gelesen wird ohne die Leerzeichen am Rand.
        written.album = Some("Ein Album".into());
        assert_eq!(read(&path).unwrap(), written);
        let flac = dir.path().join("a.flac");
        crate::flac::convert_wav_tagged(&path, &flac, None, &written).unwrap();
        assert_eq!(read(&flac).unwrap(), written);
        // Nur der ID3-Teil (z. B. aus einer fremden WAV) genügt auch.
        assert_eq!(read_id3(&id3_tag(&written).unwrap()), written);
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
            ["TITLE", "ARTIST", "ALBUM", "DATE", "METADATA_BLOCK_PICTURE"]
        );
        assert_eq!(comments[4].1, base64(&picture_body(&cover).unwrap()));
        let packet = opus_tags_packet(&tags(None)).unwrap();
        assert!(packet.starts_with(b"OpusTags"));
        let mut parsed = Tags::default();
        read_comments(&packet[8..], &mut parsed);
        assert_eq!(parsed.title.as_deref(), Some("Club Bizarre"));
        assert_eq!(parsed.album.as_deref(), Some("Ein Album"));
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
        // Ein vorhandener Tag behält fremde Rahmen; eigene werden ersetzt.
        let mut other = tags(None);
        other.title = Some("Neu".into());
        let mut existing = b"COMM\x00\x00\x00\x04\x00\x00\x00eng".to_vec();
        existing.extend_from_slice(&[0; 6]);
        let mut file = id3_tag_with(&tags(None), &existing).unwrap();
        file.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        std::fs::write(&mp3, &file).unwrap();
        prepend_id3(&mp3, &other).unwrap();
        let bytes = std::fs::read(&mp3).unwrap();
        let read_back = read_id3(&bytes);
        assert_eq!(read_back.title.as_deref(), Some("Neu"));
        assert_eq!(bytes.windows(4).filter(|w| w == b"TIT2").count(), 1);
        assert!(bytes.windows(4).any(|w| w == b"COMM"));
        assert!(bytes.ends_with(&[0xFF, 0xFB, 0x90, 0x00]));
        // ID3v2.4 wird nicht angefasst.
        let mut v4 = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        v4.extend_from_slice(&[0xFF, 0xFB]);
        std::fs::write(&mp3, &v4).unwrap();
        assert!(prepend_id3(&mp3, &other).is_err());
        assert_eq!(std::fs::read(&mp3).unwrap(), v4);
        // moov vor mdat: Tags würden Datenpositionen verschieben.
        let mp4 = dir.path().join("a.m4a");
        let mut layout = mp4_box(b"ftyp", b"M4A ").unwrap();
        layout.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &[0; 4]).unwrap()).unwrap());
        layout.extend(mp4_box(b"mdat", &[1, 2, 3]).unwrap());
        std::fs::write(&mp4, &layout).unwrap();
        assert!(append_to_mp4(&mp4, &tags(None)).is_err());
        assert_eq!(std::fs::read(&mp4).unwrap(), layout);
        // moov am Ende: udta wird angehängt, die Größe von moov wächst.
        let mut layout = mp4_box(b"ftyp", b"M4A ").unwrap();
        layout.extend(mp4_box(b"mdat", &[1, 2, 3]).unwrap());
        let moov_at = layout.len();
        layout.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &[0; 4]).unwrap()).unwrap());
        std::fs::write(&mp4, &layout).unwrap();
        append_to_mp4(&mp4, &tags(None)).unwrap();
        let bytes = std::fs::read(&mp4).unwrap();
        assert_eq!(bytes[..moov_at], layout[..moov_at]);
        let moov_size = u32::from_be_bytes(bytes[moov_at..moov_at + 4].try_into().unwrap());
        assert_eq!(moov_at + moov_size as usize, bytes.len());
        assert!(bytes.windows(4).any(|w| w == b"udta"));
        assert!(bytes.windows(12).any(|w| w == b"Club Bizarre"));
        assert!(bytes.windows(4).any(|w| w == b"\xA9day"));
        // Wie gemessen: udta mit meta, hdlr und leerer ilst, dazu Xtra.
        let mut handler = vec![0u8; 8];
        handler.extend_from_slice(b"mdir");
        handler.extend_from_slice(&[0u8; 13]);
        let mut meta = vec![0u8; 4];
        meta.extend(mp4_box(b"hdlr", &handler).unwrap());
        meta.extend(mp4_box(b"ilst", &[]).unwrap());
        let mut udta = mp4_box(b"meta", &meta).unwrap();
        udta.extend(mp4_box(b"Xtra", &[]).unwrap());
        let mut moov = mp4_box(b"mvhd", &[0; 4]).unwrap();
        moov.extend(mp4_box(b"udta", &udta).unwrap());
        let mut layout = mp4_box(b"ftyp", b"M4A ").unwrap();
        layout.extend(mp4_box(b"mdat", &[1, 2, 3]).unwrap());
        layout.extend(mp4_box(b"moov", &moov).unwrap());
        std::fs::write(&mp4, &layout).unwrap();
        append_to_mp4(&mp4, &tags(None)).unwrap();
        let bytes = std::fs::read(&mp4).unwrap();
        assert_eq!(bytes.windows(4).filter(|w| w == b"udta").count(), 1);
        assert_eq!(bytes.windows(4).filter(|w| w == b"ilst").count(), 1);
        assert!(bytes.windows(4).any(|w| w == b"Xtra"));
        let children = mp4_children(&bytes).unwrap();
        let kinds: Vec<&[u8; 4]> = children.iter().map(|(kind, _)| kind).collect();
        assert_eq!(kinds, [b"ftyp", b"mdat", b"moov"]);
        // Ein zweiter Lauf ersetzt die Einträge statt sie zu verdoppeln.
        append_to_mp4(&mp4, &tags(None)).unwrap();
        let again = std::fs::read(&mp4).unwrap();
        assert_eq!(again.len(), bytes.len());
    }
}
