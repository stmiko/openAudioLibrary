//! M4A: data in `moov/udta/meta/ilst`.
//!
//! Box setup, data types of the `data` box (1 = UTF-8, 13 = JPEG, 14 = PNG, 0 = implicit),
//! `trkn` and adjusting the data positions in `stco` and `co64` according to the source code
//! of mutagen (`mutagen/mp4/__init__.py`, `mutagen/mp4/_atom.py`): A box has 32 bit size and
//! type; size 1 means a 64-bit size follows, size 0 extends to the file end (only at the top
//! level). `meta` has before its children four bytes version and number plates. Measured:
//! ffmpeg and the Windows encoder create the entries like this.
//!
//! If `moov` becomes longer or shorter and media data is behind it, all entries in
//! `stco`/`co64` are moved behind `moov` by the difference. Fragmented files (`moof`) are
//! not edited.

#![forbid(unsafe_code)]

use std::io::{self, Read, Seek, SeekFrom};

use super::fields::{
    clean, invalid, join_values, parse_track, Changes, Field, Fields, ImageKind, Picture,
};
use super::plan::Plan;
use crate::tr;

/// Largest `moov` that is read.
const MAX_MOOV: u64 = 64 * 1024 * 1024;

const TYPE_IMPLICIT: u32 = 0;
const TYPE_UTF8: u32 = 1;
const TYPE_JPEG: u32 = 13;
const TYPE_PNG: u32 = 14;

fn item_kind(field: Field) -> &'static [u8; 4] {
    match field {
        Field::Title => b"\xA9nam",
        Field::Artist => b"\xA9ART",
        Field::Album => b"\xA9alb",
        Field::Year => b"\xA9day",
        Field::Track => b"trkn",
        Field::Genre => b"\xA9gen",
        Field::Comment => b"\xA9cmt",
    }
}

/// Box with its contents. The original header will be preserved as long as the contents are
/// not changed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Atom {
    kind: [u8; 4],
    header: Option<Vec<u8>>,
    body: Vec<u8>,
}

impl Atom {
    fn new(kind: [u8; 4], body: Vec<u8>) -> Self {
        Atom {
            kind,
            header: None,
            body,
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = match &self.header {
            Some(header) => header.clone(),
            None => {
                if let Ok(size) = u32::try_from(8 + self.body.len()) {
                    let mut header = size.to_be_bytes().to_vec();
                    header.extend_from_slice(&self.kind);
                    header
                } else {
                    let mut header = 1u32.to_be_bytes().to_vec();
                    header.extend_from_slice(&self.kind);
                    header.extend_from_slice(&(16 + self.body.len() as u64).to_be_bytes());
                    header
                }
            }
        };
        bytes.extend_from_slice(&self.body);
        bytes
    }

    fn set_body(&mut self, body: Vec<u8>) {
        if body != self.body {
            self.body = body;
            self.header = None;
        }
    }
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Children of a box.
fn children(mut body: &[u8]) -> io::Result<Vec<Atom>> {
    let broken = || invalid(tr!("Eine MP4-Box ist beschädigt", "An MP4 box is damaged"));
    let mut atoms = Vec::new();
    while !body.is_empty() {
        let size = be32(body, 0).ok_or_else(broken)?;
        let kind: [u8; 4] = body
            .get(4..8)
            .and_then(|k| k.try_into().ok())
            .ok_or_else(broken)?;
        let (header_len, size) = match size {
            1 => (
                16,
                usize::try_from(be64(body, 8).ok_or_else(broken)?).map_err(|_| broken())?,
            ),
            0 => {
                return Err(invalid(tr!(
                    "MP4-Box mit offener Größe innerhalb von moov",
                    "MP4 box with open size inside moov"
                )))
            }
            size => (8, size as usize),
        };
        if size < header_len {
            return Err(broken());
        }
        let header = body.get(..header_len).ok_or_else(broken)?;
        let content = body.get(header_len..size).ok_or_else(broken)?;
        atoms.push(Atom {
            kind,
            header: Some(header.to_vec()),
            body: content.to_vec(),
        });
        body = body.get(size..).unwrap_or_default();
    }
    Ok(atoms)
}

fn join(atoms: &[Atom]) -> Vec<u8> {
    atoms.iter().flat_map(Atom::to_bytes).collect()
}

/// `data` boxes of an entry as (type, content).
fn data_boxes(item: &Atom) -> Vec<(u32, Vec<u8>)> {
    children(&item.body)
        .unwrap_or_default()
        .into_iter()
        .filter(|atom| &atom.kind == b"data")
        .filter_map(|atom| {
            let flags = be32(&atom.body, 0)? & 0x00FF_FFFF;
            Some((flags, atom.body.get(8..)?.to_vec()))
        })
        .collect()
}

fn data_box(kind: u32, payload: &[u8]) -> Atom {
    let mut body = kind.to_be_bytes().to_vec();
    body.extend_from_slice(&[0; 4]);
    body.extend_from_slice(payload);
    Atom::new(*b"data", body)
}

#[derive(Debug)]
pub struct Parsed {
    moov_start: u64,
    moov_len: u64,
    moov: Vec<Atom>,
    length: u64,
}

impl Parsed {
    /// # Errors
    ///
    /// No or more `moov`, fragmented file, damaged boxes.
    pub fn read<R: Read + Seek>(source: &mut R) -> io::Result<Self> {
        let length = source.seek(SeekFrom::End(0))?;
        let mut at = 0u64;
        let mut moov = None;
        let mut first = true;
        while at < length {
            let mut head = [0u8; 16];
            source.seek(SeekFrom::Start(at))?;
            let available = (length - at).min(16) as usize;
            source.read_exact(head.get_mut(..available).unwrap_or_default())?;
            let size = u64::from(be32(&head, 0).unwrap_or(0));
            let kind = head.get(4..8).unwrap_or_default();
            if first && kind != b"ftyp" {
                return Err(invalid(tr!("Keine MP4-Datei", "Not an MP4 file")));
            }
            first = false;
            let (header_len, size) = match size {
                0 => (8, length - at),
                1 => (16, be64(&head, 8).unwrap_or(0)),
                size => (8, size),
            };
            if size < header_len || at + size > length {
                return Err(invalid(tr!(
                    "Eine MP4-Box reicht über das Dateiende",
                    "An MP4 box extends past the end of the file"
                )));
            }
            match kind {
                b"moof" => {
                    return Err(invalid(tr!(
                        "Fragmentierte MP4-Dateien werden nicht bearbeitet",
                        "Fragmented MP4 files are not edited"
                    )));
                }
                b"moov" => {
                    if moov.is_some() {
                        return Err(invalid(crate::tr!(
                            "MP4 mit mehreren moov-Boxen",
                            "MP4 with several moov boxes"
                        )));
                    }
                    moov = Some((at, size, header_len));
                }
                _ => {}
            }
            at += size;
        }
        let Some((moov_start, moov_len, header_len)) = moov else {
            return Err(invalid(tr!(
                "Die MP4-Datei hat keine moov-Box",
                "The MP4 file has no moov box"
            )));
        };
        if moov_len > MAX_MOOV {
            return Err(invalid(tr!(
                "Die moov-Box ist größer als 64 MB",
                "The moov box is larger than 64 MB"
            )));
        }
        let mut body = vec![
            0u8;
            usize::try_from(moov_len - header_len).map_err(|_| invalid(tr!(
                "Die moov-Box ist größer als 64 MB",
                "The moov box is larger than 64 MB"
            )))?
        ];
        source.seek(SeekFrom::Start(moov_start + header_len))?;
        source.read_exact(&mut body)?;
        Ok(Parsed {
            moov_start,
            moov_len,
            moov: children(&body)?,
            length,
        })
    }

    fn ilst(&self) -> Vec<Atom> {
        let find = |atoms: &[Atom], kind: &[u8; 4]| atoms.iter().find(|a| &a.kind == kind).cloned();
        let Some(udta) = find(&self.moov, b"udta") else {
            return Vec::new();
        };
        let Some(meta) = children(&udta.body)
            .ok()
            .and_then(|atoms| find(&atoms, b"meta"))
        else {
            return Vec::new();
        };
        let Some(ilst) = meta
            .body
            .get(4..)
            .and_then(|body| children(body).ok())
            .and_then(|atoms| find(&atoms, b"ilst"))
        else {
            return Vec::new();
        };
        children(&ilst.body).unwrap_or_default()
    }

    /// Images from `covr`; image type does not exist there (0).
    fn pictures(items: &[Atom]) -> Vec<(u32, Picture)> {
        items
            .iter()
            .filter(|item| &item.kind == b"covr")
            .flat_map(data_boxes)
            .filter_map(|(kind, data)| {
                let mime: &[u8] = match kind {
                    TYPE_JPEG => b"image/jpeg",
                    TYPE_PNG => b"image/png",
                    _ => return None,
                };
                Some((0, Picture::from_tag(mime, &data)?))
            })
            .collect()
    }

    pub fn tags(&self) -> (Fields, Vec<(u32, Picture)>) {
        let items = self.ilst();
        let mut fields = Fields::default();
        for field in Field::ALL {
            let kind = item_kind(field);
            let datas: Vec<(u32, Vec<u8>)> = items
                .iter()
                .filter(|item| &item.kind == kind)
                .flat_map(data_boxes)
                .collect();
            let value = if field == Field::Track {
                // mutagenic: `struct.unpack(">2H", d[2:6])`.
                datas.iter().find_map(|(_, data)| {
                    let track = u16::from_be_bytes(data.get(2..4)?.try_into().ok()?);
                    let total = u16::from_be_bytes(data.get(4..6)?.try_into().ok()?);
                    match (track, total) {
                        (0, _) => None,
                        (track, 0) => Some(track.to_string()),
                        (track, total) => Some(format!("{track}/{total}")),
                    }
                })
            } else {
                join_values(
                    datas
                        .into_iter()
                        .filter(|(kind, _)| matches!(*kind, TYPE_UTF8 | TYPE_IMPLICIT))
                        .map(|(_, data)| String::from_utf8_lossy(&data).into_owned()),
                )
            };
            fields.set(field, value);
        }
        let pictures = Self::pictures(&items);
        fields.cover = pictures.first().map(|(_, picture)| picture.clone());
        (fields, pictures)
    }

    fn apply_items(items: &mut Vec<Atom>, changes: &Changes) {
        for (field, value) in &changes.text {
            let kind = item_kind(*field);
            items.retain(|item| {
                // A new genre also replaces the genre number `gnre`.
                &item.kind != kind && !(*field == Field::Genre && &item.kind == b"gnre")
            });
            let Some(value) = value.as_deref().and_then(clean) else {
                continue;
            };
            let data = if *field == Field::Track {
                let Some((track, total)) = parse_track(&value) else {
                    continue;
                };
                let mut payload = vec![0, 0];
                payload.extend_from_slice(&track.to_be_bytes());
                payload.extend_from_slice(&total.to_be_bytes());
                payload.extend_from_slice(&[0, 0]);
                data_box(TYPE_IMPLICIT, &payload)
            } else {
                data_box(TYPE_UTF8, value.as_bytes())
            };
            items.push(Atom::new(*kind, data.to_bytes()));
        }
        let Some(cover) = &changes.cover else {
            return;
        };
        let new = cover.as_ref().map(|picture| {
            let kind = match picture.kind {
                ImageKind::Jpeg => TYPE_JPEG,
                ImageKind::Png => TYPE_PNG,
            };
            data_box(kind, &picture.data)
        });
        let shown = items.iter().position(|item| {
            &item.kind == b"covr" && !Self::pictures(std::slice::from_ref(item)).is_empty()
        });
        match shown {
            Some(index) => {
                let Some(item) = items.get_mut(index) else {
                    return;
                };
                let mut datas = children(&item.body).unwrap_or_default();
                let first = datas.iter().position(|atom| {
                    &atom.kind == b"data"
                        && !Self::pictures(&[Atom::new(*b"covr", atom.to_bytes())]).is_empty()
                });
                match (first, new) {
                    (Some(at), Some(new)) => {
                        if let Some(slot) = datas.get_mut(at) {
                            *slot = new;
                        }
                    }
                    (Some(at), None) => {
                        datas.remove(at);
                    }
                    (None, _) => {}
                }
                if datas.iter().any(|atom| &atom.kind == b"data") {
                    item.set_body(join(&datas));
                } else {
                    items.remove(index);
                }
            }
            None => {
                if let Some(new) = new {
                    items.push(Atom::new(*b"covr", new.to_bytes()));
                }
            }
        }
    }

    /// Replace the child `kind` or attach it.
    fn update(
        atoms: &mut Vec<Atom>,
        kind: [u8; 4],
        change: impl FnOnce(Vec<u8>) -> io::Result<Vec<u8>>,
    ) -> io::Result<()> {
        match atoms.iter_mut().find(|atom| atom.kind == kind) {
            Some(atom) => {
                let body = change(atom.body.clone())?;
                atom.set_body(body);
            }
            None => atoms.push(Atom::new(kind, change(Vec::new())?)),
        }
        Ok(())
    }

    /// Moves entries into `stco`/`co64` that show behind `from`.
    fn shift_offsets(atoms: &mut [Atom], from: u64, delta: i64) -> io::Result<()> {
        for atom in atoms {
            match &atom.kind {
                b"trak" | b"mdia" | b"minf" | b"stbl" => {
                    let mut inner = children(&atom.body)?;
                    Self::shift_offsets(&mut inner, from, delta)?;
                    atom.set_body(join(&inner));
                }
                b"stco" | b"co64" => {
                    let wide = &atom.kind == b"co64";
                    let width = if wide { 8 } else { 4 };
                    let count = be32(&atom.body, 4).unwrap_or(0) as usize;
                    let mut body = atom.body.clone();
                    for index in 0..count {
                        let at = 8 + index * width;
                        let broken = || {
                            invalid(tr!(
                                "Eine Offset-Tabelle in MP4 ist beschädigt",
                                "An offset table in MP4 is damaged"
                            ))
                        };
                        let old = if wide {
                            be64(&body, at).ok_or_else(broken)?
                        } else {
                            u64::from(be32(&body, at).ok_or_else(broken)?)
                        };
                        if old <= from {
                            continue;
                        }
                        let new = u64::try_from(i64::try_from(old).map_err(|_| broken())? + delta)
                            .map_err(|_| broken())?;
                        let slot = body.get_mut(at..at + width).ok_or_else(broken)?;
                        if wide {
                            slot.copy_from_slice(&new.to_be_bytes());
                        } else {
                            let new = u32::try_from(new).map_err(|_| {
                                invalid(tr!(
                                    "Datenposition passt nicht mehr in stco (32 Bit)",
                                    "Data position no longer fits into stco (32 bit)"
                                ))
                            })?;
                            slot.copy_from_slice(&new.to_be_bytes());
                        }
                    }
                    atom.set_body(body);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// All data items from `stco`/`co64` in file order of the boxes.
    pub fn chunk_offsets(&self) -> io::Result<Vec<u64>> {
        fn collect(atoms: &[Atom], out: &mut Vec<u64>) -> io::Result<()> {
            for atom in atoms {
                match &atom.kind {
                    b"trak" | b"mdia" | b"minf" | b"stbl" => collect(&children(&atom.body)?, out)?,
                    b"stco" | b"co64" => {
                        let wide = &atom.kind == b"co64";
                        let count = be32(&atom.body, 4).unwrap_or(0) as usize;
                        for index in 0..count {
                            let broken = || {
                                invalid(tr!(
                                    "Eine Offset-Tabelle in MP4 ist beschädigt",
                                    "An offset table in MP4 is damaged"
                                ))
                            };
                            out.push(if wide {
                                be64(&atom.body, 8 + index * 8).ok_or_else(broken)?
                            } else {
                                u64::from(be32(&atom.body, 8 + index * 4).ok_or_else(broken)?)
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        collect(&self.moov, &mut out)?;
        Ok(out)
    }

    /// # Errors
    ///
    /// Damaged boxes or data positions that no longer fit.
    pub fn plan(&self, changes: &Changes) -> io::Result<Plan> {
        let mut moov = self.moov.clone();
        Self::update(&mut moov, *b"udta", |udta| {
            let mut udta = children(&udta)?;
            Self::update(&mut udta, *b"meta", |meta| {
                let (version, rest) = match meta.split_first_chunk::<4>() {
                    Some((version, rest)) => (version.to_vec(), rest.to_vec()),
                    None if meta.is_empty() => (vec![0; 4], Vec::new()),
                    None => {
                        return Err(invalid(tr!(
                            "Die meta-Box ist beschädigt",
                            "The meta box is damaged"
                        )))
                    }
                };
                let mut meta = children(&rest)?;
                if !meta.iter().any(|atom| &atom.kind == b"hdlr") {
                    // As in `audio_tags::append_to_mp4` and for mutagen: Handler `mdir`,
                    // manufacturer `appl`.
                    let mut handler = vec![0u8; 8];
                    handler.extend_from_slice(b"mdirappl");
                    handler.extend_from_slice(&[0u8; 9]);
                    meta.insert(0, Atom::new(*b"hdlr", handler));
                }
                Self::update(&mut meta, *b"ilst", |ilst| {
                    let mut items = children(&ilst)?;
                    Self::apply_items(&mut items, changes);
                    Ok(join(&items))
                })?;
                let mut bytes = version;
                bytes.extend(join(&meta));
                Ok(bytes)
            })?;
            Ok(join(&udta))
        })?;
        let new_len = 8 + join(&moov).len() as u64;
        let delta = i64::try_from(new_len).unwrap_or(i64::MAX)
            - i64::try_from(self.moov_len).unwrap_or(i64::MAX);
        if delta != 0 {
            Self::shift_offsets(&mut moov, self.moov_start, delta)?;
        }
        let moov = Atom::new(*b"moov", join(&moov)).to_bytes();
        let moov_end = self.moov_start + self.moov_len;
        let mut plan = Plan::default();
        plan.copy(0, self.moov_start);
        plan.bytes(moov);
        plan.copy(moov_end, self.length - moov_end);
        Ok(plan)
    }
}

/// Body of a `moov` box with every entry in `stco`/`co64` moved by `delta`. The macOS
/// conversion uses it when it moves the media data of an AAC file in front of `moov`.
///
/// # Errors
///
/// Damaged boxes or data positions that no longer fit.
#[cfg(target_os = "macos")]
pub(crate) fn shift_all_chunk_offsets(moov_body: &[u8], delta: i64) -> io::Result<Vec<u8>> {
    let mut atoms = children(moov_body)?;
    // Positions are never 0 (`ftyp` is there), so `from = 0` moves all of them.
    Parsed::shift_offsets(&mut atoms, 0, delta)?;
    Ok(join(&atoms))
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Test data with small values fixed in the tests"
)]
mod tests {
    use super::*;
    use crate::tag_editor::testdata;
    use std::io::Cursor;

    fn atom(kind: [u8; 4], body: &[u8]) -> Vec<u8> {
        Atom::new(kind, body.to_vec()).to_bytes()
    }

    fn stco(offsets: &[u32]) -> Vec<u8> {
        let mut body = vec![0; 4];
        body.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for offset in offsets {
            body.extend_from_slice(&offset.to_be_bytes());
        }
        atom(*b"stco", &body)
    }

    fn moov(offsets: &[u32], ilst: Option<&[u8]>) -> Vec<u8> {
        let stbl = atom(*b"stbl", &stco(offsets));
        let trak = atom(*b"trak", &atom(*b"mdia", &atom(*b"minf", &stbl)));
        let mut body = atom(*b"mvhd", &[0; 8]);
        body.extend(trak);
        if let Some(ilst) = ilst {
            let mut meta = vec![0; 4];
            meta.extend(atom(
                *b"hdlr",
                b"\0\0\0\0\0\0\0\0mdirappl\0\0\0\0\0\0\0\0\0",
            ));
            meta.extend(atom(*b"ilst", ilst));
            body.extend(atom(*b"udta", &atom(*b"meta", &meta)));
        }
        atom(*b"moov", &body)
    }

    fn save(original: &[u8], changes: &Changes) -> Vec<u8> {
        let parsed = Parsed::read(&mut Cursor::new(original)).unwrap();
        let plan = parsed.plan(changes).unwrap();
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(original), &mut out).unwrap();
        plan.check(&mut Cursor::new(original), &mut Cursor::new(&out))
            .unwrap();
        let again = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let moved: Vec<u64> = parsed
            .chunk_offsets()
            .unwrap()
            .into_iter()
            .map(|offset| plan.moved(offset).unwrap())
            .collect();
        assert_eq!(again.chunk_offsets().unwrap(), moved);
        out
    }

    /// Entries as measured by ffmpeg 9.1.
    fn ffmpeg_items() -> Vec<u8> {
        let mut items = Vec::new();
        for (kind, text) in [
            (b"\xA9nam", "Test track"),
            (b"\xA9ART", "Artist"),
            (b"\xA9too", "Lavf63.16.100"),
            (b"\xA9gen", "Pop"),
        ] {
            items.extend(atom(
                *kind,
                &data_box(TYPE_UTF8, text.as_bytes()).to_bytes(),
            ));
        }
        items.extend(atom(
            *b"trkn",
            &data_box(TYPE_IMPLICIT, &[0, 0, 0, 3, 0, 12, 0, 0]).to_bytes(),
        ));
        items
    }

    #[test]
    fn moov_at_the_end_keeps_all_offsets() {
        let mdat = atom(*b"mdat", &[9; 100]);
        let mut file = atom(*b"ftyp", b"M4A \0\0\0\0");
        let mdat_at = file.len() as u32;
        file.extend(mdat);
        file.extend(moov(&[mdat_at + 8, mdat_at + 58], Some(&ffmpeg_items())));
        let (fields, _) = Parsed::read(&mut Cursor::new(&file)).unwrap().tags();
        assert_eq!(fields.title.as_deref(), Some("Test track"));
        assert_eq!(fields.artist.as_deref(), Some("Artist"));
        assert_eq!(fields.genre.as_deref(), Some("Pop"));
        assert_eq!(fields.track.as_deref(), Some("3/12"));

        let out = save(
            &file,
            &Changes {
                text: vec![
                    (Field::Title, Some("A much longer title".into())),
                    (Field::Track, Some("4".into())),
                    (Field::Genre, None),
                    (Field::Comment, Some("Comment".into())),
                ],
                cover: Some(Some(testdata::jpeg())),
            },
        );
        let again = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let (fields, pictures) = again.tags();
        assert_eq!(fields.title.as_deref(), Some("A much longer title"));
        assert_eq!(fields.track.as_deref(), Some("4"));
        assert_eq!(fields.genre, None);
        assert_eq!(fields.comment.as_deref(), Some("Comment"));
        assert_eq!(pictures.len(), 1);
        assert_eq!(
            again.chunk_offsets().unwrap(),
            [u64::from(mdat_at) + 8, u64::from(mdat_at) + 58]
        );
        assert!(again.ilst().iter().any(|item| &item.kind == b"\xA9too"));
    }

    #[test]
    fn moov_before_mdat_moves_the_offsets() {
        let mut file = atom(*b"ftyp", b"M4A \0\0\0\0");
        let ftyp_len = file.len() as u32;
        // moov in front, without udta; the offsets point in mdat behind it.
        let probe = moov(&[0, 0], None);
        let mdat_at = ftyp_len + probe.len() as u32;
        file.extend(moov(&[mdat_at + 8, mdat_at + 20], None));
        file.extend(atom(*b"mdat", &(0..64u8).collect::<Vec<_>>()));
        let out = save(
            &file,
            &Changes {
                text: vec![(Field::Album, Some("Album".into()))],
                cover: None,
            },
        );
        let again = Parsed::read(&mut Cursor::new(&out)).unwrap();
        let offsets = again.chunk_offsets().unwrap();
        // The bytes at the new positions are the same as before.
        for (old, new) in [mdat_at + 8, mdat_at + 20].into_iter().zip(offsets) {
            assert_eq!(out[new as usize], file[old as usize]);
        }
        assert_eq!(again.tags().0.album.as_deref(), Some("Album"));
    }

    #[test]
    fn unsupported_files_are_rejected() {
        let mut fragmented = atom(*b"ftyp", b"M4A ");
        fragmented.extend(moov(&[], None));
        fragmented.extend(atom(*b"moof", &[]));
        assert!(Parsed::read(&mut Cursor::new(&fragmented)).is_err());
        let mut no_moov = atom(*b"ftyp", b"M4A ");
        no_moov.extend(atom(*b"mdat", &[1]));
        assert!(Parsed::read(&mut Cursor::new(&no_moov)).is_err());
        assert!(Parsed::read(&mut Cursor::new(atom(*b"mdat", &[1]))).is_err());
        let mut cut = atom(*b"ftyp", b"M4A ");
        cut.extend(moov(&[1], None));
        cut.truncate(cut.len() - 3);
        assert!(Parsed::read(&mut Cursor::new(&cut)).is_err());
    }

    #[test]
    fn largesize_boxes_are_read() {
        let mut file = atom(*b"ftyp", b"M4A ");
        let mut mdat = 1u32.to_be_bytes().to_vec();
        mdat.extend_from_slice(b"mdat");
        mdat.extend_from_slice(&(16u64 + 4).to_be_bytes());
        mdat.extend_from_slice(&[1, 2, 3, 4]);
        file.extend(mdat);
        file.extend(moov(&[], Some(&[])));
        let out = save(
            &file,
            &Changes {
                text: vec![(Field::Title, Some("T".into()))],
                cover: None,
            },
        );
        assert_eq!(
            Parsed::read(&mut Cursor::new(&out))
                .unwrap()
                .tags()
                .0
                .title
                .as_deref(),
            Some("T")
        );
    }
}
