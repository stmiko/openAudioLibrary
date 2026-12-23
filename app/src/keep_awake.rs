//! Keep the PC and screen awake while recording.
//!
//! Measured on 07-12-2026: After 15 minutes without input, Windows turned off the screen.
//! The audio output of the monitor (Kernel-PnP 1010 "surprisingly removed") disappeared, the
//! playback stopped and the recording of "God Is a DJ" broke off at 411 s. Therefore, in
//! addition to the system, the option also requires the screen (`ES_DISPLAY_REQUIRED`).
//!
//! `SetThreadExecutionState` applies to the calling thread. The app only calls [`set`] from
//! the thread of the interface, which runs to the end. On macOS the system tool `caffeinate`
//! holds the same assertions (`-d` display, `-i` system idle) while it runs; it ends with the
//! app (`-w`).

#![cfg_attr(
    target_os = "windows",
    allow(unsafe_code, reason = "SetThreadExecutionState call")
)]

use std::fs;
use std::io;
use std::path::Path;

use crate::output_folder::{app_data_dir, atomic_write};
use crate::tr;

const SETTING_FILE: &str = "keep-awake.txt";
const ON: &str = "on";
const OFF: &str = "off";
/// Values written by earlier versions; only read.
const LEGACY_ON: &str = "an";
const LEGACY_OFF: &str = "aus";

/// Saved choice; without file, the option is off.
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
        ON | LEGACY_ON => Ok(true),
        OFF | LEGACY_OFF => Ok(false),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Gespeicherte Einstellung „wach halten“ ist ungültig",
                "Saved setting “keep awake” is invalid"
            ),
        )),
    }
}

/// Saves the setting; the state of Windows does not change.
pub fn save(on: bool) -> io::Result<()> {
    save_to(&app_data_dir()?.join(SETTING_FILE), on)
}

fn save_to(path: &Path, on: bool) -> io::Result<()> {
    atomic_write(path, if on { ON } else { OFF }.as_bytes())
}

/// `true`: System and screen remain on until `set(false)` follows. `false`: Windows is
/// allowed to turn off again according to its power settings.
///
/// # Errors
///
/// Windows rejects the call (return value 0).
#[cfg(all(target_os = "windows", not(test)))]
pub fn set(on: bool) -> Result<(), String> {
    use windows::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: The function only takes flags and does not access any memory of the caller.
    let previous = unsafe { SetThreadExecutionState(flags) };
    if previous.0 == 0 {
        Err(tr!(
            "Windows hat SetThreadExecutionState abgelehnt",
            "Windows refused SetThreadExecutionState"
        )
        .into())
    } else {
        Ok(())
    }
}

/// Running `caffeinate` while the option holds the system awake.
#[cfg(all(target_os = "macos", not(test)))]
static CAFFEINATE: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

/// `true`: system and screen stay on until `set(false)` follows; `false`: macOS may turn them
/// off again according to its energy settings.
///
/// # Errors
///
/// `caffeinate` does not start or cannot be ended.
#[cfg(all(target_os = "macos", not(test)))]
pub fn set(on: bool) -> Result<(), String> {
    let mut running = CAFFEINATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(mut child) = running.take() {
        child.kill().map_err(|error| {
            crate::trf!(
                "caffeinate konnte nicht beendet werden: {error}",
                "caffeinate could not be ended: {error}"
            )
        })?;
        // The exit status of a killed child says nothing; waiting only reaps it.
        let _ = child.wait();
    }
    if on {
        let child = std::process::Command::new("/usr/bin/caffeinate")
            .args(["-d", "-i", "-w", &std::process::id().to_string()])
            .spawn()
            .map_err(|error| {
                crate::trf!(
                    "caffeinate wurde nicht gestartet: {error}",
                    "caffeinate was not started: {error}"
                )
            })?;
        *running = Some(child);
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Requested states; Windows is not asked in tests.
    pub static REQUESTED: std::cell::RefCell<Vec<bool>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Test version with the same signature as the Windows version"
)]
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
        assert_eq!(fs::read_to_string(&path).unwrap(), ON);
        fs::write(&path, "maybe").unwrap();
        assert!(load_from(&path).is_err());
    }

    #[test]
    fn values_of_earlier_versions_are_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTING_FILE);
        fs::write(&path, LEGACY_ON).unwrap();
        assert!(load_from(&path).unwrap());
        fs::write(&path, LEGACY_OFF).unwrap();
        assert!(!load_from(&path).unwrap());
    }
}
