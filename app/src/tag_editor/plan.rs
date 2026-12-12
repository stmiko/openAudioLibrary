//! New file blueprint: new bytes for the tags, everything else is copied from the old file.
//! After writing, [`Plan::check`] compares each copied area with the original.

#![forbid(unsafe_code)]

use std::io::{self, Read, Seek, SeekFrom, Write};

use super::{fields::invalid, ogg};
use crate::tr;

/// Part of the new file.
#[derive(Debug)]
pub enum Piece {
    Bytes(Vec<u8>),
    /// Unchanged area of the old file.
    Copy {
        start: u64,
        len: u64,
    },
    /// Ogg pages of the old file whose page number is moved by `shift`; for this purpose,
    /// the CRC is recalculated. Everything else remains the same.
    OggPages {
        start: u64,
        len: u64,
        shift: i64,
    },
}

#[derive(Debug, Default)]
pub struct Plan {
    pub pieces: Vec<Piece>,
}

const BUFFER: usize = 64 * 1024;

impl Plan {
    pub fn bytes(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.pieces.push(Piece::Bytes(bytes));
        }
    }

    pub fn copy(&mut self, start: u64, len: u64) {
        if len > 0 {
            self.pieces.push(Piece::Copy { start, len });
        }
    }

    fn piece_len(piece: &Piece) -> u64 {
        match piece {
            Piece::Bytes(bytes) => bytes.len() as u64,
            Piece::Copy { len, .. } | Piece::OggPages { len, .. } => *len,
        }
    }

    pub fn output_len(&self) -> u64 {
        self.pieces.iter().map(Self::piece_len).sum()
    }

    /// Where a byte of the old file is in the new one, if it is in an unchanged copied area.
    pub fn moved(&self, old: u64) -> Option<u64> {
        let mut at = 0u64;
        for piece in &self.pieces {
            if let Piece::Copy { start, len } = piece {
                if (*start..start + len).contains(&old) {
                    return Some(at + (old - start));
                }
            }
            at += Self::piece_len(piece);
        }
        None
    }

    /// Write the new file to `out`.
    ///
    /// # Errors
    ///
    /// Read and write errors; the old file is shorter than planned; an Ogg page is faulty.
    pub fn write<R: Read + Seek, W: Write>(&self, source: &mut R, out: &mut W) -> io::Result<()> {
        for piece in &self.pieces {
            match piece {
                Piece::Bytes(bytes) => out.write_all(bytes)?,
                Piece::Copy { start, len } => {
                    source.seek(SeekFrom::Start(*start))?;
                    let copied = io::copy(&mut source.by_ref().take(*len), out)?;
                    if copied != *len {
                        return Err(invalid(tr!(
                            "Die Datei ist kürzer als erwartet",
                            "The file is shorter than expected"
                        )));
                    }
                }
                Piece::OggPages { start, len, shift } => {
                    ogg::rewrite_pages(source, *start, *len, *shift, out)?;
                }
            }
        }
        Ok(())
    }

    /// Compare the written file with the plan: new bytes as planned, copied areas byte by
    /// byte as in the original, Ogg pages up to page number and CRC the same. The length
    /// must also be right.
    ///
    /// # Errors
    ///
    /// Every deviation and every reading error.
    pub fn check<R: Read + Seek, W: Read + Seek>(
        &self,
        source: &mut R,
        written: &mut W,
    ) -> io::Result<()> {
        let mismatch = || {
            invalid(tr!(
                "Prüfung fehlgeschlagen: Die neue Datei weicht vom Original ab",
                "Check failed: the new file differs from the original"
            ))
        };
        if written.seek(SeekFrom::End(0))? != self.output_len() {
            return Err(invalid(tr!(
                "Prüfung fehlgeschlagen: Die neue Datei hat nicht die erwartete Länge",
                "Check failed: the new file does not have the expected length"
            )));
        }
        let mut at = 0u64;
        let mut left = vec![0u8; BUFFER];
        let mut right = vec![0u8; BUFFER];
        for piece in &self.pieces {
            written.seek(SeekFrom::Start(at))?;
            match piece {
                Piece::Bytes(bytes) => {
                    let mut found = vec![0u8; bytes.len()];
                    written.read_exact(&mut found)?;
                    if &found != bytes {
                        return Err(mismatch());
                    }
                }
                Piece::Copy { start, len } => {
                    source.seek(SeekFrom::Start(*start))?;
                    let mut rest = *len;
                    while rest > 0 {
                        let step = usize::try_from(rest.min(BUFFER as u64)).unwrap_or(BUFFER);
                        let (Some(a), Some(b)) = (left.get_mut(..step), right.get_mut(..step))
                        else {
                            return Err(mismatch());
                        };
                        source.read_exact(a)?;
                        written.read_exact(b)?;
                        if a != b {
                            return Err(mismatch());
                        }
                        rest -= step as u64;
                    }
                }
                Piece::OggPages { start, len, shift } => {
                    ogg::compare_pages(source, *start, *len, *shift, written)?;
                }
            }
            at += Self::piece_len(piece);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn writes_and_checks_new_and_copied_parts() {
        let old: Vec<u8> = (0..200u8).collect();
        let mut plan = Plan::default();
        plan.bytes(b"NEU".to_vec());
        plan.copy(10, 100);
        plan.bytes(Vec::new());
        plan.copy(150, 0);
        plan.bytes(b"ENDE".to_vec());
        assert_eq!(plan.pieces.len(), 3);
        assert_eq!(plan.output_len(), 107);
        assert_eq!(plan.moved(10), Some(3));
        assert_eq!(plan.moved(109), Some(102));
        assert_eq!(plan.moved(110), None);
        assert_eq!(plan.moved(0), None);
        let mut out = Vec::new();
        plan.write(&mut Cursor::new(&old), &mut out).unwrap();
        assert_eq!(&out[..3], b"NEU");
        assert_eq!(&out[3..103], &old[10..110]);
        plan.check(&mut Cursor::new(&old), &mut Cursor::new(&out))
            .unwrap();
        // A changed byte in the copied area, one in the new bytes and an incorrect length
        // are striking.
        for (index, value) in [(50, 0xEE), (0, b'X'), (106, b'X')] {
            let mut broken = out.clone();
            broken[index] = value;
            assert!(plan
                .check(&mut Cursor::new(&old), &mut Cursor::new(&broken))
                .is_err());
        }
        let mut longer = out.clone();
        longer.push(0);
        assert!(plan
            .check(&mut Cursor::new(&old), &mut Cursor::new(&longer))
            .is_err());
    }

    #[test]
    fn a_shorter_source_is_an_error() {
        let mut plan = Plan::default();
        plan.copy(0, 10);
        let mut out = Vec::new();
        assert!(plan
            .write(&mut Cursor::new(vec![1u8; 5]), &mut out)
            .is_err());
    }
}
