//! Ogg Opus and Ogg Vorbis.
//!
//! Page structure according to RFC 3533, Section 6: 27 bytes header (`OggS`, version,
//! identifier, granule position, serial number, page number, CRC, number of segments), then
//! the segment table and the data; numbers Little Endian. A packet ends with the first
//! segment below 255 bytes (section 5).
//!
//! Opus (RFC 7845, Section 3) and Vorbis (Vorbis I specification, Annex A.2) place the
//! identifier packet on the first page alone. The remaining header packs (Opus: Comment;
//! Vorbis: Comment and Setup) follow from the second page, the last one finishes its page,
//! and the first audio packet starts on a new page. Therefore, the header pages can be
//! rebuilt, while the audio pages only get a new page number and CRC.

#![forbid(unsafe_code)]

use std::io::{self, Read, Seek, SeekFrom, Write};

use super::{
    fields::{invalid, shown_cover, Changes, Fields, Picture},
    plan::{Piece, Plan},
    vorbis::Comments,
};
use crate::tr;

const HEADER: usize = 27;
/// Maximum header size to read.
const MAX_HEADER_BYTES: u64 = 64 * 1024 * 1024;

/// CRC-32 of the page. RFC 3533 only calls the polynomial 0x04C11DB7. Measured on all sides
/// of opus and Vorbis files generated with ffmpeg: calculation without bit reversal,
/// starting value 0, no final XOR, the CRC field when computing to zero.
fn crc(page: &[u8]) -> u32 {
    // The index remains below 256; an error would already be noticed when translating,
    // because the table is created at translation time.
    #[allow(
        clippy::indexing_slicing,
        clippy::cast_possible_truncation,
        reason = "Index only runs up to 255"
    )]
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut index = 0;
        while index < 256 {
            let mut value = (index as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 0x8000_0000 != 0 {
                    (value << 1) ^ 0x04C1_1DB7
                } else {
                    value << 1
                };
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    let mut crc = 0u32;
    for (index, &byte) in page.iter().enumerate() {
        let byte = if (22..26).contains(&index) { 0 } else { byte };
        let slot = ((crc >> 24) as u8 ^ byte) as usize;
        crc = (crc << 8) ^ TABLE.get(slot).copied().unwrap_or(0);
    }
    crc
}

/// A complete page including the header.
struct Page(Vec<u8>);

impl Page {
    fn read<R: Read>(source: &mut R) -> io::Result<Self> {
        let mut head = [0u8; HEADER];
        source.read_exact(&mut head)?;
        let [b'O', b'g', b'g', b'S', 0, ..] = head else {
            return Err(invalid(tr!(
                "Keine gültige Ogg-Seite",
                "Not a valid Ogg page"
            )));
        };
        let segments = usize::from(head.get(26).copied().unwrap_or(0));
        let mut table = vec![0u8; segments];
        source.read_exact(&mut table)?;
        let body: usize = table.iter().map(|&b| usize::from(b)).sum();
        let mut bytes = Vec::with_capacity(HEADER + segments + body);
        bytes.extend_from_slice(&head);
        bytes.extend_from_slice(&table);
        bytes.resize(HEADER + segments + body, 0);
        source.read_exact(bytes.get_mut(HEADER + segments..).unwrap_or_default())?;
        let page = Page(bytes);
        if crc(&page.0) != page.u32_at(22) {
            return Err(invalid(tr!(
                "Ogg-Seite mit falscher Prüfsumme",
                "Ogg page with wrong checksum"
            )));
        }
        Ok(page)
    }

    fn u32_at(&self, at: usize) -> u32 {
        self.0
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    }

    fn flags(&self) -> u8 {
        self.0.get(5).copied().unwrap_or(0)
    }

    fn serial(&self) -> u32 {
        self.u32_at(14)
    }

    fn sequence(&self) -> u32 {
        self.u32_at(18)
    }

    fn table(&self) -> &[u8] {
        let segments = usize::from(self.0.get(26).copied().unwrap_or(0));
        self.0.get(HEADER..HEADER + segments).unwrap_or_default()
    }

    fn body(&self) -> &[u8] {
        self.0
            .get(HEADER + self.table().len()..)
            .unwrap_or_default()
    }

    fn renumbered(mut self, sequence: u32) -> Self {
        if let Some(field) = self.0.get_mut(18..22) {
            field.copy_from_slice(&sequence.to_le_bytes());
        }
        let checksum = crc(&self.0);
        if let Some(field) = self.0.get_mut(22..26) {
            field.copy_from_slice(&checksum.to_le_bytes());
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codec {
    Opus,
    Vorbis,
}

impl Codec {
    /// Identifier in front of the comment block (RFC 7845, Section 5.2; Vorbis I, Section
    /// 5.2.1 with packet type 3).
    fn comment_magic(self) -> &'static [u8] {
        match self {
            Codec::Opus => b"OpusTags",
            Codec::Vorbis => b"\x03vorbis",
        }
    }

    /// header packet after the identifier packet.
    fn header_packets(self) -> usize {
        match self {
            Codec::Opus => 1,
            Codec::Vorbis => 2,
        }
    }
}

/// Header area of an Ogg file.
#[derive(Debug)]
pub struct Parsed {
    codec: Codec,
    serial: u32,
    first_page: Vec<u8>,
    first_sequence: u32,
    comments: Comments,
    /// Setup packet at Vorbis.
    setup: Option<Vec<u8>>,
    header_pages: u32,
    audio_start: u64,
    length: u64,
}

impl Parsed {
    /// # Errors
    ///
    /// No opus or vorbis, damaged pages, multiple data streams, audio data on one header
    /// page.
    pub fn read<R: Read + Seek>(source: &mut R) -> io::Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        let first = Page::read(source)?;
        let id_packet = first.body();
        let codec = if id_packet.starts_with(b"OpusHead") {
            Codec::Opus
        } else if id_packet.starts_with(b"\x01vorbis") {
            Codec::Vorbis
        } else {
            return Err(invalid(tr!(
                "Die Ogg-Datei enthält weder Opus noch Vorbis",
                "The Ogg file contains neither Opus nor Vorbis"
            )));
        };
        let alone = first
            .table()
            .split_last()
            .is_some_and(|(&last, rest)| last < 255 && rest.iter().all(|&b| b == 255));
        if first.flags() & 0x02 == 0 || !alone {
            return Err(invalid(tr!(
                "Die erste Ogg-Seite enthält nicht genau das Kennungspaket",
                "The first Ogg page does not contain exactly the identification packet"
            )));
        }
        let serial = first.serial();
        let mut packets: Vec<Vec<u8>> = Vec::new();
        let mut partial: Vec<u8> = Vec::new();
        let mut open = false;
        let mut pages = 1u32;
        let mut position = first.0.len() as u64;
        while packets.len() < codec.header_packets() {
            if position > MAX_HEADER_BYTES {
                return Err(invalid(tr!(
                    "Der Ogg-Kopf ist größer als 64 MB",
                    "The Ogg header is larger than 64 MB"
                )));
            }
            let page = Page::read(source)?;
            if page.serial() != serial || page.flags() & 0x02 != 0 {
                return Err(invalid(tr!(
                    "Ogg-Dateien mit mehreren Datenströmen werden nicht bearbeitet",
                    "Ogg files with several streams are not edited"
                )));
            }
            if page.sequence() != first.sequence().wrapping_add(pages)
                || (page.flags() & 0x01 != 0) != open
            {
                return Err(invalid(tr!(
                    "Die Ogg-Kopfseiten sind nicht lückenlos",
                    "The Ogg header pages are not contiguous"
                )));
            }
            let mut at = 0usize;
            let table = page.table();
            for (index, &lace) in table.iter().enumerate() {
                let end = at + usize::from(lace);
                partial.extend_from_slice(page.body().get(at..end).unwrap_or_default());
                at = end;
                open = lace == 255;
                if !open {
                    packets.push(std::mem::take(&mut partial));
                    if packets.len() == codec.header_packets() && index + 1 != table.len() {
                        return Err(invalid(tr!(
                            "Audiodaten beginnen auf der letzten Ogg-Kopfseite",
                            "Audio data starts on the last Ogg header page"
                        )));
                    }
                }
            }
            position += page.0.len() as u64;
            pages += 1;
        }
        let mut packets = packets.into_iter();
        let comment_packet = packets.next().unwrap_or_default();
        let Some(block) = comment_packet.strip_prefix(codec.comment_magic()) else {
            return Err(invalid(tr!(
                "Das zweite Ogg-Paket ist kein Kommentarkopf",
                "The second Ogg packet is not a comment header"
            )));
        };
        Ok(Parsed {
            codec,
            serial,
            first_sequence: first.sequence(),
            first_page: first.0,
            comments: Comments::parse(block)?,
            setup: packets.next(),
            header_pages: pages,
            audio_start: position,
            length,
        })
    }

    pub fn tags(&self) -> (Fields, Vec<(u32, Picture)>) {
        let mut fields = self.comments.fields();
        let pictures: Vec<(u32, Picture)> = self
            .comments
            .pictures()
            .into_iter()
            .map(|(_, kind, picture)| (kind, picture))
            .collect();
        fields.cover = shown_cover(&pictures)
            .and_then(|index| pictures.get(index))
            .map(|(_, picture)| picture.clone());
        (fields, pictures)
    }

    /// # Errors
    ///
    /// Oversized header packets or unreadable cover art.
    pub fn plan(&self, changes: &Changes) -> io::Result<Plan> {
        let mut comments = self.comments.clone();
        comments.apply_text(changes);
        if let Some(cover) = &changes.cover {
            let entries = comments.pictures();
            let pictures: Vec<(u32, Picture)> =
                entries.iter().map(|(_, k, p)| (*k, p.clone())).collect();
            let shown = shown_cover(&pictures)
                .and_then(|index| entries.get(index))
                .map(|(entry, _, _)| *entry);
            comments.apply_cover(shown, cover.as_ref())?;
        }
        let mut comment_packet = self.codec.comment_magic().to_vec();
        comment_packet.extend(comments.to_bytes()?);
        let mut header_packets = vec![comment_packet];
        header_packets.extend(self.setup.clone());
        let (pages, count) = header_pages(
            self.serial,
            &header_packets,
            self.first_sequence.wrapping_add(1),
        )?;
        let mut plan = Plan::default();
        plan.bytes(self.first_page.clone());
        plan.bytes(pages);
        let shift = i64::from(count + 1) - i64::from(self.header_pages);
        let len = self.length - self.audio_start;
        if len > 0 {
            plan.pieces.push(Piece::OggPages {
                start: self.audio_start,
                len,
                shift,
            });
        }
        Ok(plan)
    }
}

/// Builds headers from page number `first`. Provides the bytes and the number of pages.
/// Pages are filled up to 255 segments as measured at ffmpeg; a page on which no packet ends
/// gets the granule position -1 (RFC 3533, Section 6), otherwise 0 (RFC 7845, Section 4;
/// Vorbis I, Appendix A.2).
fn header_pages(serial: u32, packets: &[Vec<u8>], first: u32) -> io::Result<(Vec<u8>, u32)> {
    // Segments as (length, packet ends here).
    let mut segments: Vec<(&[u8], bool)> = Vec::new();
    for packet in packets {
        let mut rest = packet.as_slice();
        loop {
            let (segment, tail) = rest.split_at(rest.len().min(255));
            let ends = segment.len() < 255;
            segments.push((segment, ends));
            rest = tail;
            if ends {
                break;
            }
        }
    }
    let mut bytes = Vec::new();
    let mut count = 0u32;
    let mut continued = false;
    for page in segments.chunks(255) {
        let completes = page.iter().any(|(_, ends)| *ends);
        let granule: i64 = if completes { 0 } else { -1 };
        let mut header = b"OggS\0".to_vec();
        header.push(u8::from(continued));
        header.extend_from_slice(&granule.to_le_bytes());
        header.extend_from_slice(&serial.to_le_bytes());
        header.extend_from_slice(&(first + count).to_le_bytes());
        header.extend_from_slice(&[0; 4]);
        // Not more than 255 segments per side and 255 bytes per segment, see `chunks(255)`
        // and `split_at` above.
        header.push(
            u8::try_from(page.len())
                .map_err(|_| invalid(tr!("Zu viele Ogg-Segmente", "Too many Ogg segments")))?,
        );
        for (segment, _) in page {
            header.push(
                u8::try_from(segment.len()).map_err(|_| {
                    invalid(crate::tr!("Ogg-Segment zu lang", "Ogg segment too long"))
                })?,
            );
        }
        for (segment, _) in page {
            header.extend_from_slice(segment);
        }
        let checksum = crc(&header);
        if let Some(field) = header.get_mut(22..26) {
            field.copy_from_slice(&checksum.to_le_bytes());
        }
        bytes.extend(header);
        continued = page.last().is_some_and(|(_, ends)| !ends);
        count = count
            .checked_add(1)
            .ok_or_else(|| invalid(tr!("Zu viele Ogg-Kopfseiten", "Too many Ogg header pages")))?;
    }
    Ok((bytes, count))
}

fn shifted(sequence: u32, shift: i64) -> io::Result<u32> {
    u32::try_from(i64::from(sequence) + shift).map_err(|_| {
        invalid(tr!(
            "Ogg-Seitennummer außerhalb des gültigen Bereichs",
            "Ogg page number out of range"
        ))
    })
}

/// Copies audio pages with moved page number and new CRC.
///
/// # Errors
///
/// Damaged page, new data stream, gap in page numbers.
pub fn rewrite_pages<R: Read + Seek, W: Write>(
    source: &mut R,
    start: u64,
    len: u64,
    shift: i64,
    out: &mut W,
) -> io::Result<()> {
    source.seek(SeekFrom::Start(start))?;
    let mut done = 0u64;
    let mut serial = None;
    let mut expected = None;
    while done < len {
        let page = Page::read(source)?;
        if *serial.get_or_insert(page.serial()) != page.serial() || page.flags() & 0x02 != 0 {
            return Err(invalid(tr!(
                "Ogg-Dateien mit mehreren Datenströmen werden nicht bearbeitet",
                "Ogg files with several streams are not edited"
            )));
        }
        if expected.is_some_and(|expected| expected != page.sequence()) {
            return Err(invalid(tr!(
                "Die Ogg-Seitennummern sind nicht lückenlos",
                "The Ogg page numbers are not contiguous"
            )));
        }
        expected = page.sequence().checked_add(1);
        done += page.0.len() as u64;
        let sequence = shifted(page.sequence(), shift)?;
        out.write_all(&page.renumbered(sequence).0)?;
    }
    if done != len {
        return Err(invalid(tr!(
            "Die letzte Ogg-Seite ist abgeschnitten",
            "The last Ogg page is truncated"
        )));
    }
    Ok(())
}

/// Compare audio pages: everything except page number and CRC must be the same, the new page
/// number moved and the new CRC valid.
///
/// # Errors
///
/// Every deviation and every reading error.
pub fn compare_pages<R: Read + Seek, W: Read + Seek>(
    source: &mut R,
    start: u64,
    len: u64,
    shift: i64,
    written: &mut W,
) -> io::Result<()> {
    source.seek(SeekFrom::Start(start))?;
    let mut done = 0u64;
    while done < len {
        let old = Page::read(source)?;
        // `Page::read` is also testing the new CRC.
        let new = Page::read(written)?;
        let same = old.0.len() == new.0.len()
            && old.0.get(..18) == new.0.get(..18)
            && old.0.get(26..) == new.0.get(26..)
            && new.sequence() == shifted(old.sequence(), shift)?;
        if !same {
            return Err(invalid(tr!(
                "Prüfung fehlgeschlagen: Eine Ogg-Audioseite weicht vom Original ab",
                "Check failed: an Ogg audio page differs from the original"
            )));
        }
        done += old.0.len() as u64;
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Test data with small values fixed in the tests"
)]
mod tests {
    use super::*;
    use crate::tag_editor::fields::Field;
    use crate::tag_editor::testdata;
    use std::io::Cursor;

    /// Packs packets on pages, one page per group.
    fn stream(groups: &[&[&[u8]]], serial: u32) -> Vec<u8> {
        stream_from(groups, serial, 0)
    }

    fn stream_from(groups: &[&[&[u8]]], serial: u32, first: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (index, packets) in groups.iter().enumerate() {
            let sequence = first + index;
            let mut page = b"OggS\0".to_vec();
            page.push(if sequence == 0 { 2 } else { 0 });
            page.extend_from_slice(&(sequence as i64 * 960).to_le_bytes());
            page.extend_from_slice(&serial.to_le_bytes());
            page.extend_from_slice(&(sequence as u32).to_le_bytes());
            page.extend_from_slice(&[0; 4]);
            let mut table = Vec::new();
            let mut body = Vec::new();
            for packet in *packets {
                let mut rest = *packet;
                loop {
                    let (segment, tail) = rest.split_at(rest.len().min(255));
                    table.push(segment.len() as u8);
                    body.extend_from_slice(segment);
                    rest = tail;
                    if segment.len() < 255 {
                        break;
                    }
                }
            }
            page.push(table.len() as u8);
            page.extend(table);
            page.extend(body);
            let checksum = crc(&page);
            page[22..26].copy_from_slice(&checksum.to_le_bytes());
            bytes.extend(page);
        }
        bytes
    }

    fn opus_tags(entries: &[&str]) -> Vec<u8> {
        let mut packet = b"OpusTags".to_vec();
        packet.extend_from_slice(&4u32.to_le_bytes());
        packet.extend_from_slice(b"test");
        packet.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for entry in entries {
            packet.extend_from_slice(&(entry.len() as u32).to_le_bytes());
            packet.extend_from_slice(entry.as_bytes());
        }
        packet
    }

    #[test]
    fn crc_matches_every_page_written_by_ffmpeg() {
        // `Page::read` compares the stored with the calculated CRC.
        for name in ["sine.opus", "sine.ogg"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/tag_editor")
                .join(name);
            let bytes = std::fs::read(path).unwrap();
            let mut cursor = Cursor::new(&bytes);
            let mut pages = 0;
            while (cursor.position() as usize) < bytes.len() {
                Page::read(&mut cursor).unwrap();
                pages += 1;
            }
            assert!(pages > 2, "{name}");
        }
        let mut page = stream(&[&[b"OpusHead"]], 1);
        let last = page.len() - 1;
        page[last] ^= 1;
        assert!(Page::read(&mut Cursor::new(&page)).is_err());
    }

    #[test]
    fn opus_comment_header_is_rebuilt_and_audio_pages_renumbered() {
        // As with ffmpeg, a comment header of 70 kB extends over two pages.
        let big = "x".repeat(70_000);
        let comment = format!("DESCRIPTION={big}");
        let tags = opus_tags(&["TITLE=Old", comment.as_str()]);
        let mut original = stream(&[&[b"OpusHead\x01\x02"]], 77);
        let (headers, count) = header_pages(77, &[tags], 1).unwrap();
        assert_eq!(count, 2);
        original.extend(headers);
        let audio: Vec<Vec<u8>> = (0..5u8).map(|n| vec![n; 300 + n as usize]).collect();
        let groups: Vec<Vec<&[u8]>> = audio
            .chunks(2)
            .map(|pair| pair.iter().map(Vec::as_slice).collect())
            .collect();
        let groups: Vec<&[&[u8]]> = groups.iter().map(Vec::as_slice).collect();
        original.extend(stream_from(&groups, 77, 3));
        let parsed = Parsed::read(&mut Cursor::new(&original)).unwrap();
        assert_eq!(parsed.codec, Codec::Opus);
        assert_eq!(parsed.header_pages, 3);
        let (fields, pictures) = parsed.tags();
        assert_eq!(fields.title.as_deref(), Some("Old"));
        assert_eq!(pictures, Vec::<(u32, Picture)>::new());

        // The new comment is short: a header page with 70 kB becomes fewer pages, the audio
        // pages move up.
        let changes = Changes {
            text: vec![(Field::Title, Some("New".into())), (Field::Comment, None)],
            cover: Some(Some(testdata::jpeg())),
        };
        let plan = parsed.plan(&changes).unwrap();
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(&original), &mut out).unwrap();
        plan.check(&mut Cursor::new(&original), &mut Cursor::new(&out))
            .unwrap();
        let again = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let (fields, pictures) = again.tags();
        assert_eq!(fields.title.as_deref(), Some("New"));
        assert_eq!(fields.comment, None);
        assert_eq!(fields.cover, Some(testdata::jpeg()));
        assert_eq!(pictures.len(), 1);
        // All pages can be read, the numbers run seamlessly.
        let mut cursor = Cursor::new(&out);
        let mut sequence = 0;
        while (cursor.position() as usize) < out.len() {
            let page = Page::read(&mut cursor).unwrap();
            assert_eq!(page.sequence(), sequence);
            sequence += 1;
        }
        // A changed audio page is noticeable during the examination.
        let last = out.len() - 1;
        let mut broken = out.clone();
        broken[last] ^= 1;
        assert!(plan
            .check(&mut Cursor::new(&original), &mut Cursor::new(&broken))
            .is_err());
    }

    #[test]
    fn long_header_packets_span_pages_like_ffmpeg() {
        let packet = vec![7u8; 255 * 300];
        let (bytes, count) = header_pages(5, &[packet.clone(), vec![1, 2, 3]], 1).unwrap();
        assert_eq!(count, 2);
        let mut cursor = Cursor::new(&bytes);
        let first = Page::read(&mut cursor).unwrap();
        let second = Page::read(&mut cursor).unwrap();
        // First page: 255 full segments, no packet ends, Granule -1.
        assert_eq!(first.table().len(), 255);
        assert_eq!(&first.0[6..14], &(-1i64).to_le_bytes());
        assert_eq!(first.flags(), 0);
        // Second page: continued, 45 full segments, closing with 0, then the short packet.
        assert_eq!(second.flags(), 1);
        assert_eq!(&second.0[6..14], &0i64.to_le_bytes());
        assert_eq!(second.table().len(), 47);
        assert_eq!(second.table()[45], 0);
        assert_eq!(second.table()[46], 3);
        assert_eq!(second.sequence(), 2);
    }

    #[test]
    fn unsupported_streams_are_rejected() {
        let tags = opus_tags(&[]);
        // Audio on the header page.
        let mixed = stream(&[&[b"OpusHead"], &[&tags, b"audio"]], 1);
        assert!(Parsed::read(&mut Cursor::new(&mixed)).is_err());
        // No opus and no Vorbis.
        let other = stream(&[&[b"Speex   "], &[&tags]], 1);
        assert!(Parsed::read(&mut Cursor::new(&other)).is_err());
        // Second data stream in the middle of the file.
        let mut chained = stream(&[&[b"OpusHead"], &[&tags], &[b"a"]], 1);
        let good = chained.clone();
        chained.extend(stream(&[&[b"OpusHead"]], 2));
        let parsed = Parsed::read(&mut Cursor::new(&chained)).unwrap();
        let plan = parsed.plan(&Changes::default()).unwrap();
        assert!(plan
            .write(&mut Cursor::new(&chained), &mut Vec::new())
            .is_err());
        // A wrong checksum.
        let mut damaged = good.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        let parsed = Parsed::read(&mut Cursor::new(&damaged)).unwrap();
        let plan = parsed.plan(&Changes::default()).unwrap();
        assert!(plan
            .write(&mut Cursor::new(&damaged), &mut Vec::new())
            .is_err());
    }

    #[test]
    fn vorbis_keeps_its_setup_packet_and_framing_bit() {
        let mut comment = b"\x03vorbis".to_vec();
        comment.extend_from_slice(&0u32.to_le_bytes());
        comment.extend_from_slice(&0u32.to_le_bytes());
        comment.push(1);
        let setup = b"\x05vorbis-setup".to_vec();
        let original = stream(&[&[b"\x01vorbis-id"], &[&comment, &setup], &[b"audio"]], 9);
        let parsed = Parsed::read(&mut Cursor::new(&original)).unwrap();
        assert_eq!(parsed.codec, Codec::Vorbis);
        let changes = Changes {
            text: vec![(Field::Album, Some("Album".into()))],
            cover: None,
        };
        let plan = parsed.plan(&changes).unwrap();
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(&original), &mut out).unwrap();
        plan.check(&mut Cursor::new(&original), &mut Cursor::new(&out))
            .unwrap();
        let again = Parsed::read(&mut Cursor::new(&out)).unwrap();
        assert_eq!(again.setup.as_deref(), Some(setup.as_slice()));
        assert_eq!(again.tags().0.album.as_deref(), Some("Album"));
        let packet = again.comments.to_bytes().unwrap();
        assert_eq!(packet.last(), Some(&1));
    }
}
