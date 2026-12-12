//! Information that the tag editor displays and writes and the changes to it.

#![forbid(unsafe_code)]

use crate::tr;
use std::{fmt, io};

/// Text field of the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    Artist,
    Album,
    Year,
    Track,
    Genre,
    Comment,
}

impl Field {
    /// All fields in display order.
    pub const ALL: [Field; 7] = [
        Field::Title,
        Field::Artist,
        Field::Album,
        Field::Year,
        Field::Track,
        Field::Genre,
        Field::Comment,
    ];

    /// Name on the page and in the Minutes.
    pub fn label(self) -> &'static str {
        match self {
            Field::Title => tr!("Titel", "Title"),
            Field::Artist => tr!("Künstler", "Artist"),
            Field::Album => "Album",
            Field::Year => tr!("Jahr", "Year"),
            Field::Track => tr!("Tracknummer", "Track number"),
            Field::Genre => "Genre",
            Field::Comment => tr!("Kommentar", "Comment"),
        }
    }
}

/// Image format of a cover. It is recognized on the first bytes, not on the MIME type that a
/// file specifies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Jpeg,
    Png,
}

impl ImageKind {
    /// JPEG begins with the SOI marker `FF D8 FF`, PNG with the fixed signature `89 50 4E 47
    /// 0D 0A 1A 0A` (PNG specification, Section 5.2).
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(ImageKind::Jpeg)
        } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            Some(ImageKind::Png)
        } else {
            None
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            ImageKind::Jpeg => "image/jpeg",
            ImageKind::Png => "image/png",
        }
    }

    fn image_format(self) -> image::ImageFormat {
        match self {
            ImageKind::Jpeg => image::ImageFormat::Jpeg,
            ImageKind::Png => image::ImageFormat::Png,
        }
    }
}

/// Largest cover that the editor accepts. An FLAC metadata block is limited to 2^24 - 1
/// bytes (RFC 9639, Section 8.1); the header specifications of the `PICTURE` block require a
/// part of it.
pub const MAX_COVER_BYTES: usize = 16 * 1024 * 1024 - 64 * 1024;

/// Embedded image.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub kind: ImageKind,
    pub data: Vec<u8>,
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("kind", &self.kind)
            .field("bytes", &self.data.len())
            .finish()
    }
}

impl Picture {
    /// Image from a file that the user has chosen as the cover.
    ///
    /// # Errors
    ///
    /// Neither JPEG nor PNG, too large or unreadable.
    pub fn from_file_bytes(data: Vec<u8>) -> io::Result<Self> {
        let Some(kind) = ImageKind::detect(&data) else {
            return Err(invalid(tr!(
                "Das Bild ist weder JPEG noch PNG",
                "The image is neither JPEG nor PNG"
            )));
        };
        if data.len() > MAX_COVER_BYTES {
            return Err(invalid(tr!(
                "Das Bild ist größer als 16 MB",
                "The image is larger than 16 MB"
            )));
        }
        let picture = Picture { kind, data };
        picture.dimensions()?;
        Ok(picture)
    }

    /// Picture from a tag. `mime` is the specification of the file; it must match the
    /// contents. Empty is also allowed according to ID3 and RFC 9639.
    pub fn from_tag(mime: &[u8], data: &[u8]) -> Option<Self> {
        let kind = ImageKind::detect(data)?;
        let mime = mime.to_ascii_lowercase();
        let matches = match kind {
            ImageKind::Jpeg => matches!(
                mime.as_slice(),
                b"" | b"image/" | b"image/jpeg" | b"image/jpg"
            ),
            ImageKind::Png => matches!(mime.as_slice(), b"" | b"image/" | b"image/png"),
        };
        matches.then(|| Picture {
            kind,
            data: data.to_vec(),
        })
    }

    /// Width, height (pixels) and color depth (bits per pixel) from the image header.
    ///
    /// # Errors
    ///
    /// The image header is not readable.
    pub fn dimensions(&self) -> io::Result<(u32, u32, u32)> {
        use image::ImageDecoder;
        let reader =
            image::ImageReader::with_format(io::Cursor::new(&self.data), self.kind.image_format());
        let decoder = reader.into_decoder().map_err(io::Error::other)?;
        let (width, height) = decoder.dimensions();
        Ok((
            width,
            height,
            u32::from(decoder.color_type().bits_per_pixel()),
        ))
    }
}

/// Cover (front) image type in ID3 `APIC` and FLAC `PICTURE` block (`ID3v2`.3, clause 4.15;
/// RFC 9639, clause 8.8).
pub const FRONT_COVER: u32 = 3;

/// Which of the embedded images the editor shows as cover: the first with image type 3,
/// otherwise the first at all. Measured: ffmpeg drops the cover as image type 0.
pub fn shown_cover(pictures: &[(u32, Picture)]) -> Option<usize> {
    pictures
        .iter()
        .position(|(kind, _)| *kind == FRONT_COVER)
        .or_else(|| (!pictures.is_empty()).then_some(0))
}

/// Specifies a file as shown by the editor. Empty fields are `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub track: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub cover: Option<Picture>,
}

impl Fields {
    pub fn get(&self, field: Field) -> Option<&str> {
        self.slot(field).map(String::as_str)
    }

    pub fn set(&mut self, field: Field, value: Option<String>) {
        *self.slot_mut(field) = value.and_then(|value| clean(&value));
    }

    fn slot(&self, field: Field) -> Option<&String> {
        match field {
            Field::Title => self.title.as_ref(),
            Field::Artist => self.artist.as_ref(),
            Field::Album => self.album.as_ref(),
            Field::Year => self.year.as_ref(),
            Field::Track => self.track.as_ref(),
            Field::Genre => self.genre.as_ref(),
            Field::Comment => self.comment.as_ref(),
        }
    }

    fn slot_mut(&mut self, field: Field) -> &mut Option<String> {
        match field {
            Field::Title => &mut self.title,
            Field::Artist => &mut self.artist,
            Field::Album => &mut self.album,
            Field::Year => &mut self.year,
            Field::Track => &mut self.track,
            Field::Genre => &mut self.genre,
            Field::Comment => &mut self.comment,
        }
    }
}

/// Text from a file or input: null character and blank space removed at the edge, blank
/// becomes `None`.
pub fn clean(text: &str) -> Option<String> {
    let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!text.is_empty()).then(|| text.to_owned())
}

/// Multiple values of a field (`ID3v2`.4 separates them with zero characters, Vorbis repeats
/// the field) are summarized for the display.
pub fn join_values<I: IntoIterator<Item = String>>(values: I) -> Option<String> {
    let values: Vec<String> = values.into_iter().filter_map(|v| clean(&v)).collect();
    (!values.is_empty()).then(|| values.join("; "))
}

/// What is changed during storage. Only this information is written; everything else in the
/// file remains as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Modified text fields; `None` removes the field.
    pub text: Vec<(Field, Option<String>)>,
    /// `Some(None)` removes the displayed cover, `Some(Some(_))` replaces it or creates it.
    #[expect(
        clippy::option_option,
        reason = "Drei Fälle: Cover bleibt, wird entfernt oder ersetzt"
    )]
    pub cover: Option<Option<Picture>>,
}

impl Changes {
    pub fn between(before: &Fields, after: &Fields) -> Self {
        let text = Field::ALL
            .into_iter()
            .filter(|&field| before.get(field) != after.get(field))
            .map(|field| (field, after.get(field).map(str::to_owned)))
            .collect();
        let cover = (before.cover != after.cover).then(|| after.cover.clone());
        Changes { text, cover }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.cover.is_none()
    }

    /// `None`: field remains; `Some(None)`: field is removed.
    #[expect(
        clippy::option_option,
        reason = "Drei Fälle: Feld bleibt, wird entfernt oder bekommt einen Text"
    )]
    pub fn text(&self, field: Field) -> Option<Option<&str>> {
        self.text
            .iter()
            .find(|(changed, _)| *changed == field)
            .map(|(_, value)| value.as_deref())
    }

    /// Short description for log and status line, without content.
    pub fn summary(&self) -> String {
        let mut names: Vec<&str> = self.text.iter().map(|(field, _)| field.label()).collect();
        if self.cover.is_some() {
            names.push("Cover");
        }
        names.join(", ")
    }
}

/// Checks an input. `Err` contains the reason for the display.
///
/// The year has four digits because `ID3v2`.3 sets `TYER` that way (section 4.2.1). The
/// track number is “n” or “n/total” as in `TRCK` (ibid.); M4A stores both numbers as 16 bits
/// (source text from mutagen, `mp4/__init__.py`, `__render_pair`). Zero character terminates
/// RIFF-INFO texts and is therefore not allowed anywhere.
pub fn validate(field: Field, value: &str) -> Result<(), String> {
    if value.contains(char::from(0)) {
        return Err(tr!(
            "Nullzeichen sind nicht erlaubt",
            "Null characters are not allowed"
        )
        .into());
    }
    let value = value.trim();
    if value.is_empty() {
        return Ok(());
    }
    match field {
        Field::Year => {
            if value.len() == 4 && value.bytes().all(|b| b.is_ascii_digit()) {
                Ok(())
            } else {
                Err(tr!(
                    "Bitte vier Ziffern eingeben, z. B. 1998",
                    "Please enter four digits, e.g. 1998"
                )
                .into())
            }
        }
        Field::Track => parse_track(value).map(|_| ()).ok_or_else(|| {
            tr!(
                "Bitte „n“ oder „n/gesamt“ eingeben, z. B. 3 oder 3/12 (1 bis 65535)",
                "Please enter “n” or “n/total”, e.g. 3 or 3/12 (1 to 65535)"
            )
            .into()
        }),
        Field::Title | Field::Artist | Field::Album | Field::Genre | Field::Comment => Ok(()),
    }
}

/// Track number and total number (0 = unknown).
pub fn parse_track(value: &str) -> Option<(u16, u16)> {
    let number = |text: &str| -> Option<u16> {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse::<u16>().ok().filter(|&n| n > 0)
    };
    match value.trim().split_once('/') {
        Some((track, total)) => {
            let (track, total) = (number(track.trim())?, number(total.trim())?);
            (track <= total).then_some((track, total))
        }
        None => Some((number(value.trim())?, 0)),
    }
}

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_list_only_what_differs() {
        let mut before = Fields::default();
        before.set(Field::Title, Some(" Alt ".into()));
        before.set(Field::Artist, Some("Gleich".into()));
        let mut after = before.clone();
        assert!(Changes::between(&before, &after).is_empty());
        after.set(Field::Title, Some("Neu".into()));
        after.set(Field::Genre, Some("   ".into()));
        after.set(Field::Album, Some("Album".into()));
        let changes = Changes::between(&before, &after);
        assert_eq!(
            changes.text,
            [
                (Field::Title, Some("Neu".into())),
                (Field::Album, Some("Album".into()))
            ]
        );
        assert_eq!(changes.text(Field::Title), Some(Some("Neu")));
        assert_eq!(changes.text(Field::Artist), None);
        assert_eq!(changes.summary(), "Titel, Album");
        after.set(Field::Title, None);
        assert_eq!(
            Changes::between(&before, &after).text(Field::Title),
            Some(None)
        );
    }

    #[test]
    fn cover_changes_are_detected() {
        let jpeg = Picture {
            kind: ImageKind::Jpeg,
            data: vec![0xFF, 0xD8, 0xFF, 1],
        };
        let before = Fields::default();
        let mut after = before.clone();
        after.cover = Some(jpeg.clone());
        let changes = Changes::between(&before, &after);
        assert_eq!(changes.cover, Some(Some(jpeg)));
        assert_eq!(changes.summary(), "Cover");
        let removed = Changes::between(&after, &before);
        assert_eq!(removed.cover, Some(None));
    }

    #[test]
    fn year_and_track_are_checked() {
        assert!(validate(Field::Year, "").is_ok());
        assert!(validate(Field::Year, "1998").is_ok());
        assert!(validate(Field::Year, " 1998 ").is_ok());
        for wrong in ["98", "19980", "199a", "１９９８", "-998"] {
            assert!(validate(Field::Year, wrong).is_err(), "{wrong}");
        }
        assert_eq!(parse_track("3"), Some((3, 0)));
        assert_eq!(parse_track("3/12"), Some((3, 12)));
        assert_eq!(parse_track(" 3 / 12 "), Some((3, 12)));
        assert_eq!(parse_track("65535"), Some((65535, 0)));
        for wrong in [
            "0", "65536", "3/", "/3", "13/12", "a", "3/0", "+3", "3/12/1",
        ] {
            assert_eq!(parse_track(wrong), None, "{wrong}");
            assert!(validate(Field::Track, wrong).is_err(), "{wrong}");
        }
        assert!(validate(Field::Title, "a\0b").is_err());
        assert!(validate(Field::Comment, "Zeile 1\nZeile 2").is_ok());
    }

    #[test]
    fn images_are_recognised_by_content() {
        assert_eq!(
            ImageKind::detect(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(ImageKind::Jpeg)
        );
        assert_eq!(
            ImageKind::detect(b"\x89PNG\r\n\x1a\n...."),
            Some(ImageKind::Png)
        );
        assert_eq!(ImageKind::detect(b"GIF89a"), None);
        assert_eq!(ImageKind::detect(&[]), None);
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
        assert!(Picture::from_tag(b"image/jpeg", &jpeg).is_some());
        assert!(Picture::from_tag(b"IMAGE/JPG", &jpeg).is_some());
        assert!(Picture::from_tag(b"", &jpeg).is_some());
        assert!(Picture::from_tag(b"image/png", &jpeg).is_none());
        assert!(Picture::from_tag(b"-->", &jpeg).is_none());
        assert!(Picture::from_file_bytes(b"kein Bild".to_vec()).is_err());
        // A JPEG start without a readable header is rejected.
        assert!(Picture::from_file_bytes(jpeg.to_vec()).is_err());
    }

    #[test]
    fn the_front_cover_is_preferred() {
        let picture = |byte| Picture {
            kind: ImageKind::Jpeg,
            data: vec![0xFF, 0xD8, 0xFF, byte],
        };
        assert_eq!(shown_cover(&[]), None);
        assert_eq!(shown_cover(&[(0, picture(1))]), Some(0));
        assert_eq!(
            shown_cover(&[(4, picture(1)), (3, picture(2)), (3, picture(3))]),
            Some(1)
        );
    }

    #[test]
    fn values_are_cleaned_and_joined() {
        assert_eq!(clean("\0 a \0"), Some("a".into()));
        assert_eq!(clean(" \0 "), None);
        assert_eq!(
            join_values(["a".into(), " ".into(), "b".into()]),
            Some("a; b".into())
        );
        assert_eq!(join_values(Vec::<String>::new()), None);
    }
}
