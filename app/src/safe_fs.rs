//! Umbenennen fertiger Dateien unter Windows.
//!
//! Beide Funktionen benutzen `MoveFileExW` mit `MOVEFILE_WRITE_THROUGH`; laut
//! Microsoft-Dokumentation kehrt der Aufruf damit erst zurück, wenn die
//! Umbenennung auf dem Datenträger steht. Ohne `MOVEFILE_REPLACE_EXISTING`
//! schlägt er fehl, wenn das Ziel schon existiert. Anders als harte Links
//! funktioniert das Umbenennen innerhalb eines Laufwerks auf jedem
//! Dateisystem.

use std::{io, os::windows::ffi::OsStrExt, path::Path};

use windows::{
    core::PCWSTR,
    Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS,
    },
};

/// Gibt `from` den Namen `to`. Ein vorhandenes `to` bleibt unverändert und
/// der Aufruf scheitert.
///
/// # Errors
///
/// Jeder Fehler von `MoveFileExW`, insbesondere ein schon vorhandenes Ziel.
pub fn publish_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    rename(from, to, MOVEFILE_WRITE_THROUGH)
}

/// Ersetzt `to` durch `from`. Nur für Dateien der App selbst (Einstellungen,
/// Zustände), nie für Ausgaben.
///
/// # Errors
///
/// Jeder Fehler von `MoveFileExW`.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    rename(from, to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
}

fn rename(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> io::Result<()> {
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: Beide Zeiger zeigen auf nullterminierte UTF-16-Pfade, die bis
    // zum Ende des Aufrufs leben; die Funktion behält keinen der Zeiger.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("neu.part"), dir.path().join("ziel.wav"));
        std::fs::write(&from, b"neu").unwrap();
        std::fs::write(&to, b"alt").unwrap();
        assert!(publish_no_replace(&from, &to).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"alt");
        assert_eq!(std::fs::read(&from).unwrap(), b"neu");
        std::fs::remove_file(&to).unwrap();
        publish_no_replace(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"neu");
        assert!(!from.exists());
    }

    #[test]
    fn replacing_overwrites_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (
            dir.path().join("neu.tmp"),
            dir.path().join("einstellung.txt"),
        );
        std::fs::write(&from, b"neu").unwrap();
        std::fs::write(&to, b"alt").unwrap();
        replace(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"neu");
        assert!(!from.exists());
    }
}
