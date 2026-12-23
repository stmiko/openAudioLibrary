//! Renaming an edited file to „Title - Artist“.

#![forbid(unsafe_code)]

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::app_log::{self, Area};
use crate::{tr, trf};

/// Characters Windows does not allow in file names, and what replaces them („Naming Files,
/// Paths, and Namespaces“: `< > : " / \ | ? *` and the characters 1 to 31).
const FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const REPLACEMENT: char = '_';

/// Highest number tried for a free name, „Title - Artist (999).flac“.
const MAX_NUMBER: u32 = 999;

fn clean(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| {
            if FORBIDDEN.contains(&c) || c.is_control() {
                REPLACEMENT
            } else {
                c
            }
        })
        .collect()
}

/// File name without extension, „Title - Artist“; `None` while title or artist is empty.
pub fn stem(title: Option<&str>, artist: Option<&str>) -> Option<String> {
    let title = clean(title?);
    let artist = clean(artist?);
    (!title.is_empty() && !artist.is_empty()).then(|| format!("{title} - {artist}"))
}

fn name(stem: &str, number: u32, extension: &str) -> String {
    let base = if number == 1 {
        stem.to_owned()
    } else {
        format!("{stem} ({number})")
    };
    if extension.is_empty() {
        base
    } else {
        format!("{base}.{extension}")
    }
}

/// Whether `path` already carries `stem`, alone or with a number from an earlier rename.
/// Windows compares names without case.
pub fn already_named(path: &Path, stem: &str) -> bool {
    let Some(current) = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else {
        return false;
    };
    let stem = stem.to_lowercase();
    current == stem
        || current
            .strip_prefix(&format!("{stem} ("))
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|number| {
                number
                    .parse::<u32>()
                    .is_ok_and(|n| (2..=MAX_NUMBER).contains(&n))
            })
}

/// Renames `path` to `stem` with its extension in the same folder. A name in use gets „
/// (2)“, „ (3)“ … appended; an existing file is never replaced, because the move itself
/// fails on an existing target. Names in `reserved` count as taken even though no file
/// exists yet: a running recording publishes under them later. Returns `None` if the file
/// already carries the name.
///
/// # Errors
///
/// No free name up to [`MAX_NUMBER`], or the move fails.
pub fn rename(path: &Path, stem: &str, reserved: &[PathBuf]) -> io::Result<Option<PathBuf>> {
    if already_named(path, stem) {
        return Ok(None);
    }
    let folder = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!("Datei ohne Ordner", "File without folder"),
        )
    })?;
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().into_owned())
        .unwrap_or_default();
    for number in 1..=MAX_NUMBER {
        let target = folder.join(name(stem, number, &extension));
        if target.symlink_metadata().is_ok() {
            continue;
        }
        if reserved.iter().any(|r| same_place(r, &target)) {
            app_log::debug(
                Area::Output,
                format!(
                    "Tag editor: {} is reserved for the running recording",
                    target.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
            continue;
        }
        match crate::safe_fs::publish_no_replace(path, &target) {
            Ok(()) => {
                app_log::info(
                    Area::Output,
                    format!(
                        "Tag editor: {} renamed to {}",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        target.file_name().unwrap_or_default().to_string_lossy()
                    ),
                );
                return Ok(Some(target));
            }
            // Taken between the check and the move: try the next number.
            Err(error) if target.symlink_metadata().is_ok() => {
                app_log::debug(
                    Area::Output,
                    format!(
                        "Tag editor: target name taken in the meantime ({error}), trying the next"
                    ),
                );
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        trf!(
            "Kein freier Name für „{stem}“ gefunden",
            "No free name found for “{stem}”"
        ),
    ))
}

/// Same folder and same name, the name compared without case as Windows does. Folders are
/// compared after `canonicalize`, so that different spellings of one folder match.
fn same_place(a: &Path, b: &Path) -> bool {
    let folder = |path: &Path| {
        let parent = path.parent()?;
        Some(std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_owned()))
    };
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    };
    name(a).is_some() && name(a) == name(b) && folder(a) == folder(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_reserved_by_a_recording_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Recording.flac");
        std::fs::write(&source, b"audio").unwrap();
        // The recording will publish "Vogue - Madonna.flac" later; no file exists yet.
        let reserved = [
            dir.path().join("Vogue - Madonna.wav"),
            dir.path().join("VOGUE - Madonna.FLAC"),
        ];
        let renamed = rename(&source, "Vogue - Madonna", &reserved)
            .unwrap()
            .unwrap();
        assert_eq!(renamed, dir.path().join("Vogue - Madonna (2).flac"));
        assert!(!dir.path().join("Vogue - Madonna.flac").exists());
    }

    #[test]
    fn stem_needs_title_and_artist() {
        assert_eq!(
            stem(Some("Vogue"), Some("Madonna")).as_deref(),
            Some("Vogue - Madonna")
        );
        assert_eq!(stem(Some("Vogue"), None), None);
        assert_eq!(stem(None, Some("Madonna")), None);
        assert_eq!(stem(Some("  "), Some("Madonna")), None);
        assert_eq!(stem(Some("Vogue"), Some("")), None);
    }

    #[test]
    fn forbidden_characters_become_underscores() {
        assert_eq!(
            stem(Some("What? <Live>"), Some("AC/DC")).as_deref(),
            Some("What_ _Live_ - AC_DC")
        );
        assert_eq!(
            stem(Some("a:b\"c\\d|e*f"), Some("x\ty\u{1}")).as_deref(),
            Some("a_b_c_d_e_f - x_y_")
        );
        // Only the nine characters and control characters are replaced.
        assert_eq!(
            stem(Some("Café & Co. (Remix)"), Some("Sigur Rós")).as_deref(),
            Some("Café & Co. (Remix) - Sigur Rós")
        );
    }

    #[test]
    fn a_numbered_or_differently_cased_name_counts_as_named() {
        let stem = "Vogue - Madonna";
        assert!(already_named(Path::new("C:/m/Vogue - Madonna.flac"), stem));
        assert!(already_named(Path::new("C:/m/vogue - madonna.flac"), stem));
        assert!(already_named(
            Path::new("C:/m/Vogue - Madonna (2).flac"),
            stem
        ));
        assert!(!already_named(
            Path::new("C:/m/Vogue - Madonna (1).flac"),
            stem
        ));
        assert!(!already_named(
            Path::new("C:/m/Vogue - Madonna (x).flac"),
            stem
        ));
        assert!(!already_named(Path::new("C:/m/Vogue.flac"), stem));
    }

    #[test]
    fn rename_takes_the_next_free_name_and_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("Vogue - Madonna.flac");
        std::fs::write(&taken, b"other").unwrap();
        std::fs::write(dir.path().join("Vogue - Madonna (2).flac"), b"other 2").unwrap();
        let source = dir.path().join("Vogue.flac");
        std::fs::write(&source, b"audio").unwrap();

        let renamed = rename(&source, "Vogue - Madonna", &[]).unwrap().unwrap();
        assert_eq!(renamed, dir.path().join("Vogue - Madonna (3).flac"));
        assert!(!source.exists());
        assert_eq!(std::fs::read(&renamed).unwrap(), b"audio");
        assert_eq!(std::fs::read(&taken).unwrap(), b"other");

        // Already carries the name: nothing happens.
        assert_eq!(rename(&renamed, "Vogue - Madonna", &[]).unwrap(), None);
        assert!(renamed.exists());
    }

    #[test]
    fn rename_keeps_the_extension_and_reports_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.OPUS");
        std::fs::write(&source, b"x").unwrap();
        let renamed = rename(&source, "T - K", &[]).unwrap().unwrap();
        assert_eq!(renamed.file_name().unwrap(), "T - K.OPUS");
        assert!(rename(&dir.path().join("missing.flac"), "T - K", &[]).is_err());
    }
}
