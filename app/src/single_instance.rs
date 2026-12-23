//! Only one instance of the app is running. Two instances would write the same tasks, the
//! same history and the same browser profile at the same time.
//!
//! The first instance holds an exclusive lock on a file in the data folder
//! (`File::try_lock`). Windows takes them over `LockFileEx` and releases them at the end of
//! the process, even after a crash.

use crate::trf;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

/// Lock of the current instance; it applies as long as the value lives.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// Result of the attempt to become the current authority.
#[derive(Debug)]
pub enum Claim {
    /// Only instance; keep the lock until the end.
    Acquired(InstanceLock),
    /// Another instance holds the lock.
    Taken,
    /// The lock file could not be opened or locked. The app starts anyway and mentions the
    /// reason in the log.
    Unavailable(String),
}

/// Try to lock the lock file `path`. The folder must exist.
#[must_use]
pub fn claim(path: &Path) -> Claim {
    let file = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => {
            return Claim::Unavailable(trf!(
                "Sperrdatei kann nicht geöffnet werden: {error}",
                "Lock file cannot be opened: {error}"
            ))
        }
    };
    match file.try_lock() {
        Ok(()) => Claim::Acquired(InstanceLock { _file: file }),
        Err(TryLockError::WouldBlock) => Claim::Taken,
        Err(TryLockError::Error(error)) => Claim::Unavailable(trf!(
            "Sperrdatei kann nicht gesperrt werden: {error}",
            "Lock file cannot be locked: {error}"
        )),
    }
}

/// Shows that the app is already running. The message appears in front of the main window,
/// therefore as a Windows message window.
#[cfg(target_os = "windows")]
#[allow(
    unsafe_code,
    reason = "MessageBoxW is only reachable through the Win32 API"
)]
pub fn show_already_running() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

    // SAFETY: Both texts are static, null-terminated UTF-16 literals; an owner window does
    // not yet exist.
    unsafe {
        MessageBoxW(
            None,
            if crate::i18n::is_english() {
                w!("openAudioLibrary is already running. Please use the open window.")
            } else {
                w!("openAudioLibrary läuft bereits. Bitte das geöffnete Fenster verwenden.")
            },
            w!("openAudioLibrary"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Shows that the app is already running, as a system dialog in front of other windows.
#[cfg(target_os = "macos")]
pub fn show_already_running() {
    let text = crate::tr!(
        "openAudioLibrary läuft bereits. Bitte das geöffnete Fenster verwenden.",
        "openAudioLibrary is already running. Please use the open window."
    );
    let script = format!(
        "display dialog \"{text}\" with title \"openAudioLibrary\" buttons {{\"OK\"}} default button 1 with icon note"
    );
    // The second instance ends right after this; a failed dialog leaves only the log entry.
    if let Err(error) = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .status()
    {
        crate::app_log::info(
            crate::app_log::Area::App,
            format!("Notice about the running instance not shown: {error}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{claim, Claim};

    #[test]
    fn second_instance_is_refused_until_the_first_ends() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("instance.lock");
        let first = claim(&path);
        assert!(matches!(first, Claim::Acquired(_)));
        assert!(matches!(claim(&path), Claim::Taken));
        drop(first);
        assert!(matches!(claim(&path), Claim::Acquired(_)));
    }

    #[test]
    fn missing_folder_lets_the_app_start_with_a_reason() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("missing").join("instance.lock");
        match claim(&path) {
            Claim::Unavailable(reason) => assert!(reason.contains("opened"), "{reason}"),
            other => panic!("Unavailable expected, got: {other:?}"),
        }
    }
}
