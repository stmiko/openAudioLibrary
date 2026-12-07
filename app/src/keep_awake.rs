//! Hält PC und Bildschirm wach, solange aufgenommen wird.
//!
//! Gemessen am 07-12-2026: Nach 15 min ohne Eingabe schaltete Windows den
//! Bildschirm ab. Dabei verschwand der Audioausgang des Monitors
//! (Kernel-PnP 1010 „überraschend entfernt“), die Wiedergabe blieb stehen und
//! die Aufnahme von „God Is a DJ“ brach bei 411 s ab. Deshalb verlangt die
//! Option neben dem System auch den Bildschirm (`ES_DISPLAY_REQUIRED`).
//!
//! `SetThreadExecutionState` gilt für den aufrufenden Thread. Die App ruft
//! [`set`] nur aus dem Thread der Oberfläche auf, der bis zum Ende läuft.

use std::fs;
use std::io;
use std::path::Path;

use crate::output_folder::{app_data_dir, atomic_write};

const SETTING_FILE: &str = "keep-awake.txt";
const ON: &str = "an";
const OFF: &str = "aus";

/// Gespeicherte Wahl; ohne Datei ist die Option aus.
pub fn load() -> io::Result<bool> {
    load_from(&app_data_dir()?.join(SETTING_FILE))
}

fn load_from(path: &Path) -> io::Result<bool> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match text.trim() {
        ON => Ok(true),
        OFF => Ok(false),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Gespeicherte Einstellung „wach halten“ ist ungültig",
        )),
    }
}

pub fn save(on: bool) -> io::Result<()> {
    save_to(&app_data_dir()?.join(SETTING_FILE), on)
}

fn save_to(path: &Path, on: bool) -> io::Result<()> {
    atomic_write(path, if on { ON } else { OFF }.as_bytes())
}

/// `true`: System und Bildschirm bleiben an, bis `set(false)` folgt.
/// `false`: Windows darf wieder nach seinen Energieeinstellungen abschalten.
///
/// # Errors
///
/// Windows lehnt den Aufruf ab (Rückgabewert 0).
#[cfg(not(test))]
pub fn set(on: bool) -> Result<(), String> {
    use windows::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: Die Funktion nimmt nur Flags und greift auf keinen Speicher des
    // Aufrufers zu.
    let previous = unsafe { SetThreadExecutionState(flags) };
    if previous.0 == 0 {
        Err("Windows hat SetThreadExecutionState abgelehnt".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// Angeforderte Zustände; in Tests wird Windows nicht gefragt.
    pub static REQUESTED: std::cell::RefCell<Vec<bool>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub fn set(on: bool) -> Result<(), String> {
    REQUESTED.with(|requested| requested.borrow_mut().push(on));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_is_saved_and_loaded_and_rejects_unknown_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTING_FILE);
        assert!(!load_from(&path).unwrap());
        for on in [true, false, true] {
            save_to(&path, on).unwrap();
            assert_eq!(load_from(&path).unwrap(), on);
        }
        fs::write(&path, "vielleicht").unwrap();
        assert!(load_from(&path).is_err());
    }
}
