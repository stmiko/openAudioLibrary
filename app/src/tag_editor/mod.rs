//! Edit title, artist, album, year, track number, genre, comment and cover art in WAV, FLAC,
//! MP3, M4A, Ogg Opus and Ogg Vorbis files.
//!
//! Save changes an existing file; this is the exception of `coding_guideline.md` §15. The
//! new version is created as `<Name>.tags.part` in the same folder, is backed up and checked
//! (all copied areas byte for byte, for Ogg the audio pages up to page number and CRC, for
//! M4A the data positions, plus the newly read information) and only then replaces the
//! original. If something fails, the original remains unchanged and the partial file is
//! removed.

#![forbid(unsafe_code)]

pub mod fields;
mod flac;
mod form;
mod id3;
mod mp3;
/// Also used by the macOS conversion to move the media data in front of `moov`.
pub(crate) mod mp4;
mod ogg;
mod online;
mod online_view;
pub mod page;
mod plan;
#[cfg(test)]
mod recording_tests;
mod rename;
mod vorbis;
mod wav;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::app_log::{self, Area};
use fields::{invalid, shown_cover, Changes, Fields, Picture};
use plan::Plan;

/// File format, recognized by the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Wav,
    Flac,
    Mp3,
    Mp4,
    Ogg,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Wav => "WAV",
            Format::Flac => "FLAC",
            Format::Mp3 => "MP3",
            Format::Mp4 => "M4A",
            Format::Ogg => "Ogg",
        }
    }

    /// Recognizes the format at the first bytes. MP3 does not have a fixed identifier; it is
    /// accepted only with the ending `.mp3` and an ID3 tag or a frame sync (eleven set bits)
    /// at the beginning.
    fn detect(head: &[u8], path: &Path) -> io::Result<Self> {
        let mp3_name = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp3"));
        let format = match head {
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => Format::Wav,
            [b'f', b'L', b'a', b'C', ..] => Format::Flac,
            [b'O', b'g', b'g', b'S', ..] => Format::Ogg,
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Format::Mp4,
            [b'I', b'D', b'3', ..] if mp3_name => Format::Mp3,
            [0xFF, second, ..] if mp3_name && second & 0xE0 == 0xE0 => Format::Mp3,
            _ => {
                return Err(invalid(crate::tr!(
                    "Unbekanntes Format; unterstützt sind WAV, FLAC, MP3, M4A, Opus und Ogg Vorbis",
                    "Unknown format; supported are WAV, FLAC, MP3, M4A, Opus and Ogg Vorbis"
                )))
            }
        };
        Ok(format)
    }
}

enum Parsed {
    Wav(wav::Parsed),
    Flac(flac::Parsed),
    Mp3(mp3::Parsed),
    Mp4(mp4::Parsed),
    Ogg(ogg::Parsed),
}

impl Parsed {
    fn read<R: Read + Seek>(format: Format, source: &mut R) -> io::Result<Self> {
        Ok(match format {
            Format::Wav => Parsed::Wav(wav::Parsed::read(source)?),
            Format::Flac => Parsed::Flac(flac::Parsed::read(source)?),
            Format::Mp3 => Parsed::Mp3(mp3::Parsed::read(source)?),
            Format::Mp4 => Parsed::Mp4(mp4::Parsed::read(source)?),
            Format::Ogg => Parsed::Ogg(ogg::Parsed::read(source)?),
        })
    }

    fn tags(&self) -> io::Result<(Fields, Vec<(u32, Picture)>)> {
        Ok(match self {
            Parsed::Wav(parsed) => parsed.tags(),
            Parsed::Flac(parsed) => parsed.tags()?,
            Parsed::Mp3(parsed) => parsed.tags(),
            Parsed::Mp4(parsed) => parsed.tags(),
            Parsed::Ogg(parsed) => parsed.tags(),
        })
    }

    fn plan(&self, changes: &Changes) -> io::Result<Plan> {
        match self {
            Parsed::Wav(parsed) => parsed.plan(changes),
            Parsed::Flac(parsed) => parsed.plan(changes),
            Parsed::Mp3(parsed) => parsed.plan(changes),
            Parsed::Mp4(parsed) => parsed.plan(changes),
            Parsed::Ogg(parsed) => parsed.plan(changes),
        }
    }
}

/// Status of the file when loaded; saved refused if it has changed since then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    fn of(path: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        Ok(Stamp {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

/// A loaded file.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub path: PathBuf,
    pub format: Format,
    pub fields: Fields,
    /// All embedded images as (image type, image); `fields.cover` is one of them.
    pictures: Vec<(u32, Picture)>,
    stamp: Stamp,
}

impl Loaded {
    pub fn picture_count(&self) -> usize {
        self.pictures.len()
    }

    /// What must be in the file after saving `changes`.
    fn expected(&self, changes: &Changes) -> Fields {
        let mut expected = self.fields.clone();
        for (field, value) in &changes.text {
            expected.set(*field, value.clone());
        }
        match &changes.cover {
            Some(Some(picture)) => expected.cover = Some(picture.clone()),
            Some(None) => {
                let mut rest = self.pictures.clone();
                if let Some(index) = shown_cover(&rest) {
                    rest.remove(index);
                }
                expected.cover = shown_cover(&rest)
                    .and_then(|index| rest.get(index))
                    .map(|(_, picture)| picture.clone());
            }
            None => {}
        }
        expected
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn open_and_parse(path: &Path) -> io::Result<(File, Format, Parsed)> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 12];
    let read = file.read(&mut head)?;
    let format = Format::detect(head.get(..read).unwrap_or_default(), path)?;
    let parsed = Parsed::read(format, &mut file)?;
    Ok((file, format, parsed))
}

/// Read the details of a file.
///
/// # Errors
///
/// File unreadable, format unknown or uneditable.
pub fn load(path: &Path) -> io::Result<Loaded> {
    let stamp = Stamp::of(path)?;
    let (_, format, parsed) = open_and_parse(path)?;
    let (fields, pictures) = parsed.tags()?;
    Ok(Loaded {
        path: path.to_owned(),
        format,
        fields,
        pictures,
        stamp,
    })
}

/// Result of [`save`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saved {
    /// Nothing changed, the file was not touched.
    Unchanged,
    /// Saved; the information is read from the finished file.
    Written(Fields),
}

/// Partial file next to the original.
fn part_path(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        invalid(crate::tr!(
            "Der Pfad nennt keine Datei",
            "The path names no file"
        ))
    })?;
    let mut part = name.to_owned();
    part.push(".tags.part");
    Ok(path.with_file_name(part))
}

/// Writes the changes to `loaded` in the file.
///
/// # Errors
///
/// The file has changed since loading, a partial file is already there, read, write or check
/// errors, the replacement fails. In every case of error, the original is unchanged.
pub fn save(loaded: &Loaded, edited: &Fields) -> io::Result<Saved> {
    let changes = Changes::between(&loaded.fields, edited);
    let name = file_name(&loaded.path);
    if changes.is_empty() {
        app_log::info(Area::Output, format!("Tag editor: {name}: nothing changed"));
        return Ok(Saved::Unchanged);
    }
    app_log::info(
        Area::Output,
        format!("Tag editor: saving {name} starts ({})", changes.summary()),
    );
    let result = save_changes(loaded, &changes);
    match &result {
        Ok(_) => app_log::info(
            Area::Output,
            format!(
                "Tag editor: {name} saved and checked ({})",
                changes.summary()
            ),
        ),
        Err(error) => app_log::info(
            Area::Output,
            format!("Tag editor: saving {name} failed, original unchanged: {error}"),
        ),
    }
    result
}

fn save_changes(loaded: &Loaded, changes: &Changes) -> io::Result<Saved> {
    let path = &loaded.path;
    if Stamp::of(path)? != loaded.stamp {
        return Err(invalid(crate::tr!(
            "Die Datei wurde seit dem Laden geändert; bitte neu laden",
            "The file has changed since it was loaded; please load it again"
        )));
    }
    let (mut source, format, parsed) = open_and_parse(path)?;
    if format != loaded.format || parsed.tags()?.0 != loaded.fields {
        return Err(invalid(crate::tr!(
            "Die Datei wurde seit dem Laden geändert; bitte neu laden",
            "The file has changed since it was loaded; please load it again"
        )));
    }
    let plan = parsed.plan(changes)?;
    let part = part_path(path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => invalid(&crate::trf!("Teildatei {} liegt noch von einem früheren Versuch dort; bitte prüfen und entfernen", "Partial file {} is still there from an earlier attempt; please check and remove it",
                file_name(&part)
            )),
            _ => error,
        })?;
    let written = write_and_check(&mut source, &parsed, &plan, file, loaded, changes);
    let outcome = written.and_then(|()| {
        drop(source);
        replace(&part, path)
    });
    if let Err(error) = outcome {
        if let Err(cleanup) = fs::remove_file(&part) {
            if cleanup.kind() != io::ErrorKind::NotFound {
                return Err(io::Error::new(
                    error.kind(),
                    crate::trf!(
                        "{error}; Teildatei konnte nicht entfernt werden: {cleanup}",
                        "{error}; partial file could not be removed: {cleanup}"
                    ),
                ));
            }
        }
        return Err(error);
    }
    let fields = load(path)?.fields;
    if fields != loaded.expected(changes) {
        return Err(invalid(crate::tr!(
            "Nach dem Ersetzen stehen andere Angaben in der Datei als erwartet",
            "After replacing, the file holds other details than expected"
        )));
    }
    Ok(Saved::Written(fields))
}

fn write_and_check(
    source: &mut File,
    parsed: &Parsed,
    plan: &Plan,
    file: File,
    loaded: &Loaded,
    changes: &Changes,
) -> io::Result<()> {
    let mut out = BufWriter::new(file);
    plan.write(source, &mut out)?;
    out.flush()?;
    let mut file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    file.sync_all()?;
    plan.check(source, &mut file)?;
    file.seek(SeekFrom::Start(0))?;
    let again = Parsed::read(loaded.format, &mut file)?;
    if again.tags()?.0 != loaded.expected(changes) {
        return Err(invalid(crate::tr!(
            "Prüfung fehlgeschlagen: Die neue Datei enthält nicht die eingegebenen Angaben",
            "Check failed: the new file does not contain the entered details"
        )));
    }
    if let (Parsed::Mp4(old), Parsed::Mp4(new)) = (parsed, &again) {
        let moved: Option<Vec<u64>> = old
            .chunk_offsets()?
            .into_iter()
            .map(|offset| plan.moved(offset))
            .collect();
        if moved != Some(new.chunk_offsets()?) {
            return Err(invalid(crate::tr!(
                "Prüfung fehlgeschlagen: Die Datenpositionen der M4A-Datei stimmen nicht",
                "Check failed: the data positions of the M4A file are wrong"
            )));
        }
    }
    Ok(())
}

fn replace(part: &Path, path: &Path) -> io::Result<()> {
    crate::safe_fs::replace(part, path)
}

#[cfg(test)]
pub(crate) mod testdata {
    use super::fields::Picture;

    pub fn jpeg() -> Picture {
        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(3, 2, image::Rgb([10, 200, 30]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        Picture::from_file_bytes(bytes).unwrap()
    }

    pub fn png() -> Picture {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        Picture::from_file_bytes(bytes).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::fields::Field;
    use super::*;

    /// Files generated with ffmpeg 9.1 (0.5 s sinus, tags and a 64×64 cover for MP3, M4A and
    /// FLAC), see `tests/tag_editor/README.md`.
    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("tag_editor")
            .join(name)
    }

    fn copy(name: &str, dir: &Path) -> PathBuf {
        let target = dir.join(name);
        fs::copy(fixture(name), &target).unwrap();
        target
    }

    const ALL: [&str; 8] = [
        "sine.wav",
        "sine.flac",
        "sine.mp3",
        "sine.m4a",
        "sine.opus",
        "sine.ogg",
        "faststart.m4a",
        "cover.mp3",
    ];

    #[test]
    fn real_files_are_read_like_ffmpeg_wrote_them() {
        for name in ALL {
            let loaded = load(&fixture(name)).unwrap();
            let fields = &loaded.fields;
            if name == "sine.wav" {
                // ffmpeg writes in WAV only LIST/INFO without track number.
                assert_eq!(fields.track, None, "{name}");
            } else {
                assert_eq!(fields.track.as_deref(), Some("3/12"), "{name}");
            }
            assert_eq!(fields.title.as_deref(), Some("Test track"), "{name}");
            assert_eq!(fields.artist.as_deref(), Some("Zoë Artist"), "{name}");
            assert_eq!(fields.album.as_deref(), Some("Album"), "{name}");
            assert_eq!(fields.year.as_deref(), Some("2001"), "{name}");
            assert_eq!(fields.genre.as_deref(), Some("Pop"), "{name}");
            assert_eq!(fields.comment.as_deref(), Some("A comment"), "{name}");
        }
        assert!(load(&fixture("cover.mp3")).unwrap().fields.cover.is_some());
    }

    #[test]
    fn every_format_is_edited_and_checked_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        for name in ALL {
            let path = copy(name, dir.path());
            let loaded = load(&path).unwrap();
            let mut edited = loaded.fields.clone();
            edited.set(Field::Title, Some("New title with a naïve café".into()));
            edited.set(Field::Genre, None);
            edited.set(Field::Track, Some("7/9".into()));
            edited.cover = Some(testdata::png());
            let Saved::Written(fields) = save(&loaded, &edited).unwrap() else {
                panic!("{name}: nothing written");
            };
            assert_eq!(fields, edited, "{name}");
            assert!(!part_path(&path).unwrap().exists(), "{name}");
            let reloaded = load(&path).unwrap();
            assert_eq!(reloaded.fields, edited, "{name}");
            // A second pass removes the cover again.
            let mut without = reloaded.fields.clone();
            without.cover = None;
            save(&reloaded, &without).unwrap();
            assert_eq!(load(&path).unwrap().fields.cover, None, "{name}");
        }
    }

    #[test]
    fn nothing_is_written_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = copy("sine.flac", dir.path());
        let before = fs::read(&path).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(save(&loaded, &loaded.fields).unwrap(), Saved::Unchanged);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_file_changed_since_loading_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = copy("sine.mp3", dir.path());
        let loaded = load(&path).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes.push(0);
        fs::write(&path, &bytes).unwrap();
        let mut edited = loaded.fields.clone();
        edited.set(Field::Title, Some("x".into()));
        assert!(save(&loaded, &edited).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn a_leftover_part_file_blocks_saving_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = copy("sine.ogg", dir.path());
        let before = fs::read(&path).unwrap();
        let part = part_path(&path).unwrap();
        fs::write(&part, b"old").unwrap();
        let loaded = load(&path).unwrap();
        let mut edited = loaded.fields.clone();
        edited.set(Field::Title, Some("x".into()));
        let error = save(&loaded, &edited).unwrap_err();
        assert!(error.to_string().contains("Partial file"), "{error}");
        assert_eq!(fs::read(&part).unwrap(), b"old");
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    // On macOS a read-only file can still be replaced, because the rename only needs write
    // access to the folder; the test needs the Windows behaviour.
    #[test]
    #[cfg(target_os = "windows")]
    fn a_failed_replace_keeps_the_original_and_removes_the_part_file() {
        // A read-only file will make the replacement fail after partial file and
        // verification are complete.
        let dir = tempfile::tempdir().unwrap();
        let path = copy("sine.wav", dir.path());
        let before = fs::read(&path).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        let loaded = load(&path).unwrap();
        let mut edited = loaded.fields.clone();
        edited.set(Field::Title, Some("x".into()));
        assert!(save(&loaded, &edited).is_err());
        assert!(!part_path(&path).unwrap().exists());
        // Built only under Windows; this removes the write protection there.
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn unknown_formats_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("readme.txt");
        fs::write(&text, b"Hello world, no audio").unwrap();
        assert!(load(&text).is_err());
        // ID3 at the beginning, but no ending .mp3.
        let odd = dir.path().join("a.bin");
        fs::write(&odd, b"ID3\x03\x00\x00\x00\x00\x00\x00").unwrap();
        assert!(load(&odd).is_err());
    }
}
