//! Schaltet während Aufnahmen das Standard-Ausgabegerät stumm.
//!
//! Gemessen (Messung zur unhörbaren Aufnahme in
//! `investigation.cany/investigation/handoff-archiv-bis-07-12-2026.md`): Stummschalten des
//! Webplayers und Lautstärke 0 der Audiositzung wirken vor dem Abgriff der
//! Prozessaufnahme, die Aufnahme ist dann leer. Die Stummschaltung des
//! Ausgabegeräts wirkt danach; die Prozessaufnahme blieb vollständig.
//!
//! Vor dem Stummschalten wird der vorherige Zustand mit der Geräte-ID in einer
//! Datei abgelegt. So kann ihn die App nach einem Absturz beim nächsten Start
//! wiederherstellen.

use std::{
    io,
    path::{Path, PathBuf},
};

use windows::{
    core::{HSTRING, PWSTR},
    Win32::{
        Media::Audio::{
            eConsole, eRender, Endpoints::IAudioEndpointVolume, IMMDevice, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    },
};

const FILE: &str = "output-mute.txt";

/// Ort der Zustandsdatei.
pub fn state_file() -> io::Result<PathBuf> {
    Ok(crate::output_folder::app_data_dir()?.join(FILE))
}

/// Gerät, das die App stummgeschaltet hat, mit seinem vorherigen Zustand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub device: String,
    pub was_muted: bool,
}

fn format_saved(saved: &Saved) -> String {
    format!("{}\n{}", u8::from(saved.was_muted), saved.device)
}

fn parse_saved(text: &str) -> Option<Saved> {
    let (flag, device) = text.split_once('\n')?;
    let was_muted = match flag {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    (!device.is_empty() && !device.contains('\n')).then(|| Saved {
        device: device.to_owned(),
        was_muted,
    })
}

/// Aktive Stummschaltung durch die App.
#[derive(Debug)]
pub struct Muted {
    saved: Saved,
    file: PathBuf,
}

impl Muted {
    /// Gerät, das stummgeschaltet wurde.
    pub fn device(&self) -> &str {
        &self.saved.device
    }

    /// Setzt das Gerät auf den vorherigen Zustand und löscht die
    /// Zustandsdatei. Bei einem Fehler bleibt die Datei für den nächsten
    /// Start liegen.
    pub fn release(self) -> Result<(), String> {
        restore(&self.saved, &self.file)
    }
}

/// Merkt sich den Zustand des Standard-Ausgabegeräts und schaltet es stumm.
pub fn engage(file: &Path) -> Result<Muted, String> {
    if file.exists() {
        return Err("Ein früherer Gerätezustand wurde noch nicht wiederhergestellt.".into());
    }
    let file = file.to_path_buf();
    on_com_thread(move || {
        // SAFETY: COM ist auf diesem Thread initialisiert; die Schnittstellen
        // werden nur innerhalb des Aufrufs verwendet.
        unsafe {
            let device = default_device()?;
            let id = device_id(&device)?;
            let volume: IAudioEndpointVolume = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|error| format!("Lautstärke des Geräts nicht erreichbar: {error}"))?;
            let was_muted = volume
                .GetMute()
                .map_err(|error| format!("Stummzustand nicht lesbar: {error}"))?
                .as_bool();
            let saved = Saved {
                device: id,
                was_muted,
            };
            crate::output_folder::atomic_write(&file, format_saved(&saved).as_bytes())
                .map_err(|error| format!("Gerätezustand nicht gespeichert: {error}"))?;
            if let Err(error) = volume.SetMute(true, std::ptr::null()) {
                let _ = std::fs::remove_file(&file);
                return Err(format!("Gerät nicht stummschaltbar: {error}"));
            }
            Ok(Muted { saved, file })
        }
    })
}

/// Stellt einen nach einem Absturz liegengebliebenen Zustand wieder her.
/// `Ok(true)`, wenn etwas wiederhergestellt wurde.
pub fn restore_pending(file: &Path) -> Result<bool, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("Gerätezustand nicht lesbar: {error}")),
    };
    let saved = parse_saved(&text).ok_or("Gespeicherter Gerätezustand ist ungültig")?;
    restore(&saved, file).map(|()| true)
}

/// ID des aktuellen Standard-Ausgabegeräts.
pub fn current_device() -> Result<String, String> {
    // SAFETY: COM ist auf diesem Thread initialisiert.
    on_com_thread(|| unsafe { device_id(&default_device()?) })
}

/// `Ok`, wenn Windows ein Standard-Ausgabegerät meldet, sonst der Grund.
/// Ohne Gerät lässt sich nicht stummschalten; die App nimmt dann nicht auf.
#[cfg(not(test))]
pub fn output_device_present() -> Result<(), String> {
    current_device().map(|_| ())
}

#[cfg(test)]
thread_local! {
    /// In Tests vorgegebener Grund für ein fehlendes Ausgabegerät.
    pub static MISSING_DEVICE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn output_device_present() -> Result<(), String> {
    MISSING_DEVICE.with(|missing| missing.borrow().clone().map_or(Ok(()), Err))
}

fn restore(saved: &Saved, file: &Path) -> Result<(), String> {
    let saved = saved.clone();
    on_com_thread(move || {
        // SAFETY: COM ist auf diesem Thread initialisiert; die Schnittstellen
        // werden nur innerhalb des Aufrufs verwendet.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|error| format!("Audiogeräte nicht erreichbar: {error}"))?;
            let device = enumerator
                .GetDevice(&HSTRING::from(saved.device.as_str()))
                .map_err(|error| format!("Ausgabegerät nicht gefunden: {error}"))?;
            let volume: IAudioEndpointVolume = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|error| format!("Lautstärke des Geräts nicht erreichbar: {error}"))?;
            volume
                .SetMute(saved.was_muted, std::ptr::null())
                .map_err(|error| format!("Stummschaltung nicht aufgehoben: {error}"))
        }
    })?;
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Gerätezustand nicht gelöscht: {error}")),
    }
}

/// Standard-Ausgabegerät für Konsolenwiedergabe.
///
/// # Safety
///
/// COM muss auf dem aufrufenden Thread initialisiert sein.
unsafe fn default_device() -> Result<IMMDevice, String> {
    // SAFETY: COM ist laut Vertrag dieser Funktion initialisiert.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| format!("Audiogeräte nicht erreichbar: {error}"))?;
        enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|error| format!("Kein Standard-Ausgabegerät: {error}"))
    }
}

/// Liest die Geräte-ID und gibt den von Windows belegten Speicher frei.
///
/// # Safety
///
/// COM muss auf dem aufrufenden Thread initialisiert sein.
unsafe fn device_id(device: &IMMDevice) -> Result<String, String> {
    // SAFETY: COM ist laut Vertrag dieser Funktion initialisiert. `GetId`
    // liefert einen nullterminierten String, der nach dem Lesen genau einmal
    // freigegeben wird.
    let text = unsafe {
        let id: PWSTR = device
            .GetId()
            .map_err(|error| format!("Geräte-ID nicht lesbar: {error}"))?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        text
    };
    text.map_err(|error| format!("Geräte-ID ungültig: {error}"))
}

/// Führt `action` auf einem eigenen Thread mit eigener COM-Initialisierung
/// aus, damit der UI-Thread unberührt bleibt.
fn on_com_thread<T: Send + 'static>(
    action: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    std::thread::Builder::new()
        .name("output-mute".into())
        .spawn(move || {
            // SAFETY: Initialisierung und Freigabe auf demselben Thread.
            let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            let result = action();
            if initialized {
                // SAFETY: passend zur erfolgreichen Initialisierung oben.
                unsafe { CoUninitialize() };
            }
            result
        })
        .map_err(|error| format!("Hilfsthread nicht gestartet: {error}"))?
        .join()
        .map_err(|_| "Hilfsthread abgestürzt".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_state_round_trips() {
        for was_muted in [false, true] {
            let saved = Saved {
                device: "{0.0.0.00000000}.{abc}".into(),
                was_muted,
            };
            assert_eq!(parse_saved(&format_saved(&saved)), Some(saved));
        }
    }

    #[test]
    fn broken_state_is_rejected() {
        for text in ["", "1", "2\nx", "0\n", "1\na\nb", "ja\nx"] {
            assert_eq!(parse_saved(text), None, "{text:?}");
        }
    }

    #[test]
    fn missing_file_means_nothing_to_restore() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(restore_pending(&dir.path().join(FILE)), Ok(false));
    }

    #[test]
    fn broken_file_is_reported_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "kaputt").unwrap();
        assert!(restore_pending(&file).is_err());
        assert!(file.exists());
    }

    /// Schaltet das echte Standard-Ausgabegerät kurz stumm.
    #[test]
    #[ignore = "schaltet das Ausgabegerät kurz stumm"]
    fn engage_release_and_crash_recovery_on_the_real_device() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let muted = engage(&file).unwrap();
        let saved = parse_saved(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved.device, muted.device());
        assert_eq!(saved.device, current_device().unwrap());
        muted.release().unwrap();
        assert!(!file.exists());
        // Absturz: Der Guard wird nie freigegeben, die Datei bleibt liegen.
        std::mem::forget(engage(&file).unwrap());
        assert!(file.exists());
        assert_eq!(restore_pending(&file), Ok(true));
        assert!(!file.exists());
        println!("vorher stumm: {}", saved.was_muted);
    }

    #[test]
    fn engage_refuses_while_an_old_state_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "0\nGerät").unwrap();
        assert!(engage(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "0\nGerät");
    }
}
