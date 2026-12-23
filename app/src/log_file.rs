//! Log files in the subfolder `log` of the output folder.
//!
//! Each app launch creates a new `Log DD-MM-YYYY HH-MM-SS.log` file; the log is English in
//! every interface language, so is its name. Files of earlier versions named
//! `Protokoll DD-MM-YYYY HH-MM-SS.log` count for the rotation as well. After that, only the
//! latest [`KEEP`] files of either pattern will remain; older ones will be removed. Other
//! files in the folder are never touched.

#![forbid(unsafe_code)]

use crate::{tr, trf};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Maximum number of log files including new ones.
pub const KEEP: usize = 5;

/// Name prefix of new log files.
const PREFIX: &str = "Log ";
/// Name prefix of log files written by earlier versions; only read for the rotation.
const LEGACY_PREFIX: &str = "Protokoll ";
const SUFFIX: &str = ".log";

/// Newly created log file and the result of the rotation.
#[derive(Debug)]
pub struct Opened {
    /// The new, empty file.
    pub file: File,
    /// Your path.
    pub path: PathBuf,
    /// Removed older files.
    pub removed: Vec<PathBuf>,
    /// Older files that could not be removed, with reason.
    pub failed: Vec<(PathBuf, io::Error)>,
}

/// Creates a new log file in `dir` and then removes older ones until at most [`KEEP`] is
/// left. `stamp` is the local time of launch as `DD-MM-YYYY HH-MM-SS`. If the name already
/// exists, ` (2)` etc. is attached; an existing file is never overwritten.
///
/// # Errors
///
/// The folder or file cannot be created, or `stamp` does not have the expected form. Error
/// in removing older files is in [`Opened::failed`].
pub fn open(dir: &Path, stamp: &str) -> io::Result<Opened> {
    if parse_stamp(stamp).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            trf!(
                "Ungültiger Zeitstempel für die Protokolldatei: {stamp}",
                "Invalid timestamp for the log file: {stamp}"
            ),
        ));
    }
    fs::create_dir_all(dir)?;
    let (file, path) = create_unique(dir, stamp)?;

    let mut older: Vec<(Key, PathBuf)> = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let candidate = item.path();
        if candidate == path || !item.file_type()?.is_file() {
            continue;
        }
        if let Some(key) = item.file_name().to_str().and_then(parse_name) {
            older.push((key, candidate));
        }
    }
    // The new file always counts, even if the watch has been reset and its name looks older
    // than existing ones.
    older.sort();
    let excess = older.len().saturating_sub(KEEP - 1);
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    for (_, old) in older.into_iter().take(excess) {
        match fs::remove_file(&old) {
            Ok(()) => removed.push(old),
            Err(error) => failed.push((old, error)),
        }
    }
    Ok(Opened {
        file,
        path,
        removed,
        failed,
    })
}

fn create_unique(dir: &Path, stamp: &str) -> io::Result<(File, PathBuf)> {
    for index in 1u32..=100 {
        let name = if index == 1 {
            format!("{PREFIX}{stamp}{SUFFIX}")
        } else {
            format!("{PREFIX}{stamp} ({index}){SUFFIX}")
        };
        let path = dir.join(name);
        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        tr!(
            "Kein freier Name für die Protokolldatei",
            "No free name for the log file"
        ),
    ))
}

/// Sorting key: year, month, day, hour, minute, second, counter.
type Key = (u32, u32, u32, u32, u32, u32, u32);

/// Key to a filename of this pattern, otherwise `None`.
fn parse_name(name: &str) -> Option<Key> {
    let inner = name
        .strip_prefix(PREFIX)
        .or_else(|| name.strip_prefix(LEGACY_PREFIX))?
        .strip_suffix(SUFFIX)?;
    let (stamp, index) = match inner.split_once(" (") {
        Some((stamp, rest)) => {
            let index: u32 = rest.strip_suffix(')')?.parse().ok()?;
            (stamp, index)
        }
        None => (inner, 1),
    };
    let (day, month, year, hour, minute, second) = parse_stamp(stamp)?;
    Some((year, month, day, hour, minute, second, index))
}

/// `DD-MM-YYYY HH-MM-SS` as (day, month, year, hour, minute, second).
fn parse_stamp(stamp: &str) -> Option<(u32, u32, u32, u32, u32, u32)> {
    let (date, time) = stamp.split_once(' ')?;
    let number = |text: &str, digits: usize| -> Option<u32> {
        (text.len() == digits && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    let mut date = date.split('-');
    let mut time = time.split('-');
    let parts = (
        number(date.next()?, 2)?,
        number(date.next()?, 2)?,
        number(date.next()?, 4)?,
        number(time.next()?, 2)?,
        number(time.next()?, 2)?,
        number(time.next()?, 2)?,
    );
    (date.next().is_none() && time.next().is_none()).then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|item| item.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn keeps_only_the_newest_five_and_leaves_other_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        for stamp in [
            "01-12-2026 10-00-00",
            "02-12-2026 09-00-00",
            "31-12-2025 23-59-59",
            "02-12-2026 09-00-01",
            "15-11-2026 08-00-00",
            "03-12-2026 07-00-00",
        ] {
            drop(open(&log, stamp).unwrap());
        }
        fs::write(log.join("note.txt"), b"stays").unwrap();
        fs::write(log.join("Log broken.log"), b"stays").unwrap();

        let opened = open(&log, "07-12-2026 11-00-00").unwrap();
        assert_eq!(opened.path, log.join("Log 07-12-2026 11-00-00.log"));
        assert_eq!(opened.removed, [log.join("Log 15-11-2026 08-00-00.log")]);
        assert!(opened.failed.is_empty());
        assert_eq!(
            names(&log),
            [
                "Log 01-12-2026 10-00-00.log",
                "Log 02-12-2026 09-00-00.log",
                "Log 02-12-2026 09-00-01.log",
                "Log 03-12-2026 07-00-00.log",
                "Log 07-12-2026 11-00-00.log",
                "Log broken.log",
                "note.txt",
            ]
        );
    }

    #[test]
    fn files_of_earlier_versions_rotate_together_with_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        for day in 1..=4 {
            let name = format!("{LEGACY_PREFIX}{day:02}-12-2026 10-00-00{SUFFIX}");
            fs::write(dir.path().join(name), b"").unwrap();
        }
        // The interface language does not change the name.
        crate::i18n::use_for_test(crate::i18n::Language::German);
        let opened = open(dir.path(), "07-12-2026 11-00-00").unwrap();
        let again = open(dir.path(), "07-12-2026 11-00-00").unwrap();
        assert_eq!(opened.path, dir.path().join("Log 07-12-2026 11-00-00.log"));
        assert_eq!(
            again.path,
            dir.path().join("Log 07-12-2026 11-00-00 (2).log")
        );
        assert_eq!(
            again.removed,
            [dir.path().join("Protokoll 01-12-2026 10-00-00.log")]
        );
        assert_eq!(names(dir.path()).len(), KEEP);
    }

    #[test]
    fn same_second_gets_a_counter_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let first = open(dir.path(), "07-12-2026 11-00-00").unwrap();
        fs::write(&first.path, b"old").unwrap();
        let second = open(dir.path(), "07-12-2026 11-00-00").unwrap();
        assert_eq!(
            second.path,
            dir.path().join("Log 07-12-2026 11-00-00 (2).log")
        );
        assert_eq!(fs::read(&first.path).unwrap(), b"old");
    }

    #[test]
    fn new_file_survives_a_clock_set_back() {
        let dir = tempfile::tempdir().unwrap();
        for day in 1..=5 {
            drop(open(dir.path(), &format!("{day:02}-12-2026 10-00-00")).unwrap());
        }
        let opened = open(dir.path(), "01-01-2020 00-00-00").unwrap();
        assert!(opened.path.exists());
        assert_eq!(
            opened.removed,
            [dir.path().join("Log 01-12-2026 10-00-00.log")]
        );
        assert_eq!(names(dir.path()).len(), KEEP);
    }

    #[test]
    fn malformed_stamps_and_names_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open(dir.path(), "2026-12-07 11:00:00").is_err());
        assert_eq!(names(dir.path()), Vec::<String>::new());
        assert_eq!(parse_name("Log 07-12-2026 11-00-00 (x).log"), None);
        assert_eq!(parse_name("Log 07-12-2026 11-00.log"), None);
        assert_eq!(
            parse_name("Log 07-12-2026 11-00-00 (3).log"),
            Some((2026, 12, 7, 11, 0, 0, 3))
        );
    }
}
