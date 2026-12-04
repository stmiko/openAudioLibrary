//! Es läuft immer nur eine Instanz der App. Zwei Instanzen würden dieselben
//! Aufgaben, denselben Verlauf und dasselbe Browserprofil gleichzeitig
//! schreiben.
//!
//! Die erste Instanz hält eine exklusive Sperre auf eine Datei im
//! Datenordner (`File::try_lock`). Windows nimmt sie über `LockFileEx` und
//! gibt sie mit dem Ende des Prozesses frei, auch nach einem Absturz.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

/// Sperre der laufenden Instanz; sie gilt, solange der Wert lebt.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// Ergebnis des Versuchs, die laufende Instanz zu werden.
#[derive(Debug)]
pub enum Claim {
    /// Einzige Instanz; die Sperre bis zum Ende behalten.
    Acquired(InstanceLock),
    /// Eine andere Instanz hält die Sperre.
    Taken,
    /// Die Sperrdatei ließ sich nicht öffnen oder sperren. Die App startet
    /// trotzdem und nennt den Grund im Protokoll.
    Unavailable(String),
}

/// Versucht, die Sperrdatei `path` zu sperren. Der Ordner muss existieren.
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
            return Claim::Unavailable(format!("Sperrdatei kann nicht geöffnet werden: {error}"))
        }
    };
    match file.try_lock() {
        Ok(()) => Claim::Acquired(InstanceLock { _file: file }),
        Err(TryLockError::WouldBlock) => Claim::Taken,
        Err(TryLockError::Error(error)) => {
            Claim::Unavailable(format!("Sperrdatei kann nicht gesperrt werden: {error}"))
        }
    }
}

/// Zeigt, dass die App schon läuft. Die Meldung erscheint vor dem
/// Hauptfenster, daher als Windows-Meldungsfenster.
#[cfg(target_os = "windows")]
#[allow(
    unsafe_code,
    reason = "MessageBoxW ist nur über die Win32-API erreichbar"
)]
pub fn show_already_running() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

    // SAFETY: Beide Texte sind statische, nullterminierte UTF-16-Literale;
    // ein Besitzerfenster gibt es noch nicht.
    unsafe {
        MessageBoxW(
            None,
            w!("openAudioLibrary läuft bereits. Bitte das geöffnete Fenster verwenden."),
            w!("openAudioLibrary"),
            MB_OK | MB_ICONINFORMATION,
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
        let path = folder.path().join("fehlt").join("instance.lock");
        match claim(&path) {
            Claim::Unavailable(reason) => assert!(reason.contains("geöffnet"), "{reason}"),
            other => panic!("Unavailable erwartet, erhalten: {other:?}"),
        }
    }
}
