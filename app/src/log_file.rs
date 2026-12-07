//! Protokolldateien im Unterordner `log` des Ausgabeordners.
//!
//! Jeder App-Start legt eine neue Datei `Protokoll DD-MM-YYYY HH-MM-SS.log`
//! an. Danach bleiben nur die neuesten [`KEEP`] Dateien dieses Musters
//! erhalten; ältere werden entfernt. Andere Dateien im Ordner werden nie
//! angefasst.

#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Höchstzahl der Protokolldateien einschließlich der neuen.
pub const KEEP: usize = 5;

const PREFIX: &str = "Protokoll ";
const SUFFIX: &str = ".log";

/// Neu angelegte Protokolldatei und das Ergebnis der Rotation.
#[derive(Debug)]
pub struct Opened {
    /// Die neue, leere Datei.
    pub file: File,
    /// Ihr Pfad.
    pub path: PathBuf,
    /// Entfernte ältere Dateien.
    pub removed: Vec<PathBuf>,
    /// Ältere Dateien, die nicht entfernt werden konnten, mit Grund.
    pub failed: Vec<(PathBuf, io::Error)>,
}

/// Legt in `dir` eine neue Protokolldatei an und entfernt danach ältere,
/// bis höchstens [`KEEP`] übrig sind. `stamp` ist die Ortszeit des Starts
/// als `DD-MM-YYYY HH-MM-SS`. Gibt es den Namen schon, wird ` (2)` usw.
/// angehängt; eine vorhandene Datei wird nie überschrieben.
///
/// # Errors
///
/// Der Ordner oder die Datei lässt sich nicht anlegen, oder `stamp` hat
/// nicht die erwartete Form. Fehler beim Entfernen älterer Dateien stehen in
/// [`Opened::failed`].
pub fn open(dir: &Path, stamp: &str) -> io::Result<Opened> {
    if parse_stamp(stamp).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Ungültiger Zeitstempel für die Protokolldatei: {stamp}"),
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
    // Die neue Datei zählt immer mit, auch wenn die Uhr zurückgestellt wurde
    // und ihr Name älter wirkt als vorhandene.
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
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Kein freier Name für die Protokolldatei",
    ))
}

/// Sortierschlüssel: Jahr, Monat, Tag, Stunde, Minute, Sekunde, Zähler.
type Key = (u32, u32, u32, u32, u32, u32, u32);

/// Schlüssel zu einem Dateinamen dieses Musters, sonst `None`.
fn parse_name(name: &str) -> Option<Key> {
    let inner = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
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

/// `DD-MM-YYYY HH-MM-SS` als (Tag, Monat, Jahr, Stunde, Minute, Sekunde).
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
        fs::write(log.join("notiz.txt"), b"bleibt").unwrap();
        fs::write(log.join("Protokoll kaputt.log"), b"bleibt").unwrap();

        let opened = open(&log, "07-12-2026 11-00-00").unwrap();
        assert_eq!(opened.path, log.join("Protokoll 07-12-2026 11-00-00.log"));
        assert_eq!(
            opened.removed,
            [log.join("Protokoll 15-11-2026 08-00-00.log")]
        );
        assert!(opened.failed.is_empty());
        assert_eq!(
            names(&log),
            [
                "Protokoll 01-12-2026 10-00-00.log",
                "Protokoll 02-12-2026 09-00-00.log",
                "Protokoll 02-12-2026 09-00-01.log",
                "Protokoll 03-12-2026 07-00-00.log",
                "Protokoll 07-12-2026 11-00-00.log",
                "Protokoll kaputt.log",
                "notiz.txt",
            ]
        );
    }

    #[test]
    fn same_second_gets_a_counter_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let first = open(dir.path(), "07-12-2026 11-00-00").unwrap();
        fs::write(&first.path, b"alt").unwrap();
        let second = open(dir.path(), "07-12-2026 11-00-00").unwrap();
        assert_eq!(
            second.path,
            dir.path().join("Protokoll 07-12-2026 11-00-00 (2).log")
        );
        assert_eq!(fs::read(&first.path).unwrap(), b"alt");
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
            [dir.path().join("Protokoll 01-12-2026 10-00-00.log")]
        );
        assert_eq!(names(dir.path()).len(), KEEP);
    }

    #[test]
    fn malformed_stamps_and_names_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open(dir.path(), "2026-12-07 11:00:00").is_err());
        assert!(names(dir.path()).is_empty());
        assert_eq!(parse_name("Protokoll 07-12-2026 11-00-00 (x).log"), None);
        assert_eq!(parse_name("Protokoll 07-12-2026 11-00.log"), None);
        assert_eq!(
            parse_name("Protokoll 07-12-2026 11-00-00 (3).log"),
            Some((2026, 12, 7, 11, 0, 0, 3))
        );
    }
}
