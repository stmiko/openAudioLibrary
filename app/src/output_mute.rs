//! During recordings, mutes the default output device.
//!
//! Measured: muting of the web player and volume 0 of the audio session act before tapping
//! the process recording, the recording is then empty. The muting of the output device takes
//! effect afterwards; the process recording remained complete.
//!
//! Before muting, the previous state with the device ID is stored in a file. This allows the
//! app to restore it after a crash on the next launch.
//!
//! The device is reached through `device`: on Windows the endpoint volume of the default
//! render endpoint, on macOS the mute property of the default output device, identified by
//! its UID.

#![cfg_attr(
    target_os = "windows",
    allow(unsafe_code, reason = "Core Audio calls to mute the output device")
)]

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{tr, trf};
#[cfg(target_os = "windows")]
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

/// Location of the status file.
pub fn state_file() -> io::Result<PathBuf> {
    Ok(crate::output_folder::app_data_dir()?.join(FILE))
}

/// Device that muted the app with its previous state.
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

/// Active muting through the app.
#[derive(Debug)]
pub struct Muted {
    saved: Saved,
    file: PathBuf,
}

impl Muted {
    /// Device that has been muted.
    pub fn device(&self) -> &str {
        &self.saved.device
    }

    /// Sets the device to the previous state and deletes the state file. In the event of an
    /// error, the file remains for the next start.
    pub fn release(self) -> Result<(), String> {
        restore(&self.saved, &self.file)
    }
}

/// Notes the state of the default output device and mutes it.
pub fn engage(file: &Path) -> Result<Muted, String> {
    if file.exists() {
        return Err(tr!(
            "Ein früherer Gerätezustand wurde noch nicht wiederhergestellt.",
            "An earlier device state has not been restored yet."
        )
        .into());
    }
    let id = device::default_id()?;
    let was_muted = device::is_muted(&id)?;
    let saved = Saved {
        device: id,
        was_muted,
    };
    crate::output_folder::atomic_write(file, format_saved(&saved).as_bytes()).map_err(|error| {
        trf!(
            "Gerätezustand nicht gespeichert: {error}",
            "Device state not saved: {error}"
        )
    })?;
    if let Err(error) = device::set_muted(&saved.device, true) {
        let _ = std::fs::remove_file(file);
        return Err(error);
    }
    Ok(Muted {
        saved,
        file: file.to_path_buf(),
    })
}

/// Re-establishes a state left behind after a crash. `Ok(true)` if something has been
/// restored.
pub fn restore_pending(file: &Path) -> Result<bool, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(trf!(
                "Gerätezustand nicht lesbar: {error}",
                "Device state not readable: {error}"
            ))
        }
    };
    let saved = parse_saved(&text).ok_or(tr!(
        "Gespeicherter Gerätezustand ist ungültig",
        "Saved device state is invalid"
    ))?;
    restore(&saved, file).map(|()| true)
}

/// ID of the current default output device.
pub fn current_device() -> Result<String, String> {
    device::default_id()
}

/// `Ok`, if Windows reports a default output device, otherwise the reason. Without a device,
/// it is not possible to mute; the app does not record.
#[cfg(not(test))]
pub fn output_device_present() -> Result<(), String> {
    current_device().map(|_| ())
}

#[cfg(test)]
thread_local! {
    /// In tests, given reason for a missing output device.
    pub static MISSING_DEVICE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn output_device_present() -> Result<(), String> {
    MISSING_DEVICE.with(|missing| missing.borrow().clone().map_or(Ok(()), Err))
}

fn restore(saved: &Saved, file: &Path) -> Result<(), String> {
    device::set_muted(&saved.device, saved.was_muted)?;
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(crate::trf!(
            "Gerätezustand nicht gelöscht: {error}",
            "Device state not deleted: {error}"
        )),
    }
}

/// Default render endpoint through the Windows Core Audio API (`IAudioEndpointVolume`).
#[cfg(target_os = "windows")]
mod device {
    use super::{
        eConsole, eRender, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        IAudioEndpointVolume, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, CLSCTX_ALL,
        COINIT_MULTITHREADED, HSTRING, PWSTR,
    };

    /// ID of the default render endpoint.
    pub fn default_id() -> Result<String, String> {
        // SAFETY: COM is initialized on this thread.
        on_com_thread(|| unsafe { device_id(&default_device()?) })
    }

    /// Mute state of the endpoint `id`.
    pub fn is_muted(id: &str) -> Result<bool, String> {
        let id = id.to_owned();
        on_com_thread(move || {
            // SAFETY: COM is initialized on this thread; the interfaces are only used within
            // the call.
            unsafe {
                Ok(volume(&id)?
                    .GetMute()
                    .map_err(|error| {
                        crate::trf!(
                            "Stummzustand nicht lesbar: {error}",
                            "Mute state not readable: {error}"
                        )
                    })?
                    .as_bool())
            }
        })
    }

    /// Mutes the endpoint `id` or lifts the muting.
    pub fn set_muted(id: &str, muted: bool) -> Result<(), String> {
        let id = id.to_owned();
        on_com_thread(move || {
            // SAFETY: COM is initialized on this thread; the interfaces are only used within
            // the call.
            unsafe {
                volume(&id)?
                    .SetMute(muted, std::ptr::null())
                    .map_err(|error| {
                        if muted {
                            crate::trf!(
                                "Gerät nicht stummschaltbar: {error}",
                                "Device cannot be muted: {error}"
                            )
                        } else {
                            crate::trf!(
                                "Stummschaltung nicht aufgehoben: {error}",
                                "Muting not lifted: {error}"
                            )
                        }
                    })
            }
        })
    }

    /// Volume control of the endpoint `id`.
    ///
    /// # Safety
    ///
    /// COM must be initialized on the calling thread.
    unsafe fn volume(id: &str) -> Result<IAudioEndpointVolume, String> {
        // SAFETY: COM is initialized under the contract of this function.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|error| {
                    crate::trf!(
                        "Audiogeräte nicht erreichbar: {error}",
                        "Audio devices not reachable: {error}"
                    )
                })?;
            let device = enumerator.GetDevice(&HSTRING::from(id)).map_err(|error| {
                crate::trf!(
                    "Ausgabegerät nicht gefunden: {error}",
                    "Output device not found: {error}"
                )
            })?;
            device.Activate(CLSCTX_ALL, None).map_err(|error| {
                crate::trf!(
                    "Lautstärke des Geräts nicht erreichbar: {error}",
                    "Device volume not reachable: {error}"
                )
            })
        }
    }

    /// Standard output device for console playback.
    ///
    /// # Safety
    ///
    /// COM must be initialized on the calling thread.
    unsafe fn default_device() -> Result<IMMDevice, String> {
        // SAFETY: COM is initialized under the contract of this function.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|error| {
                    crate::trf!(
                        "Audiogeräte nicht erreichbar: {error}",
                        "Audio devices not reachable: {error}"
                    )
                })?;
            enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|error| {
                    crate::trf!(
                        "Kein Standard-Ausgabegerät: {error}",
                        "No default output device: {error}"
                    )
                })
        }
    }

    /// Read the device ID and share the memory occupied by Windows.
    ///
    /// # Safety
    ///
    /// COM must be initialized on the calling thread.
    unsafe fn device_id(device: &IMMDevice) -> Result<String, String> {
        // SAFETY: COM is initialized under the contract of this function. `GetId` delivers a
        // null-terminated string that is released exactly once after reading.
        let text = unsafe {
            let id: PWSTR = device.GetId().map_err(|error| {
                crate::trf!(
                    "Geräte-ID nicht lesbar: {error}",
                    "Device ID not readable: {error}"
                )
            })?;
            let text = id.to_string();
            CoTaskMemFree(Some(id.0.cast()));
            text
        };
        text.map_err(|error| {
            crate::trf!("Geräte-ID ungültig: {error}", "Device ID invalid: {error}")
        })
    }

    /// Run `action` on its own thread with its own COM initialization to keep the UI thread
    /// untouched.
    fn on_com_thread<T: Send + 'static>(
        action: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        std::thread::Builder::new()
            .name("output-mute".into())
            .spawn(move || {
                // SAFETY: Initialization and release on the same thread.
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let result = action();
                if initialized {
                    // SAFETY: Suitable for successful initialization above.
                    unsafe { CoUninitialize() };
                }
                result
            })
            .map_err(|error| {
                crate::trf!(
                    "Hilfsthread nicht gestartet: {error}",
                    "Helper thread not started: {error}"
                )
            })?
            .join()
            .map_err(|_| crate::tr!("Hilfsthread abgestürzt", "Helper thread crashed").to_owned())?
    }
}

/// Default output device through the macOS Core Audio HAL (`kAudioDevicePropertyMute` on the
/// output scope).
#[cfg(target_os = "macos")]
mod device {
    use crate::macos::core_audio::{
        address, default_output, device_uid, device_with_uid, failed, get, set, DEVICE_MUTE,
        SCOPE_OUTPUT,
    };

    /// UID of the default output device.
    pub fn default_id() -> Result<String, String> {
        Ok(device_uid(default_output()?)?.to_string())
    }

    /// Mute state of the device with the UID `id`.
    pub fn is_muted(id: &str) -> Result<bool, String> {
        let device = device_with_uid(id)?;
        let muted: u32 = get(device, &address(DEVICE_MUTE, SCOPE_OUTPUT))
            .map_err(|status| failed("kAudioDevicePropertyMute", status))?;
        Ok(muted != 0)
    }

    /// Mutes the device with the UID `id` or lifts the muting.
    pub fn set_muted(id: &str, muted: bool) -> Result<(), String> {
        let device = device_with_uid(id)?;
        set(
            device,
            &address(DEVICE_MUTE, SCOPE_OUTPUT),
            &u32::from(muted),
        )
        .map_err(|status| {
            if muted {
                crate::trf!(
                    "Gerät nicht stummschaltbar (OSStatus {status})",
                    "Device cannot be muted (OSStatus {status})"
                )
            } else {
                crate::trf!(
                    "Stummschaltung nicht aufgehoben (OSStatus {status})",
                    "Muting not lifted (OSStatus {status})"
                )
            }
        })
    }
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
        std::fs::write(&file, "broken").unwrap();
        assert!(restore_pending(&file).is_err());
        assert!(file.exists());
    }

    /// Switches the real default output device briefly muted.
    #[test]
    #[ignore = "briefly mutes the output device"]
    fn engage_release_and_crash_recovery_on_the_real_device() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let muted = engage(&file).unwrap();
        let saved = parse_saved(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved.device, muted.device());
        assert_eq!(saved.device, current_device().unwrap());
        muted.release().unwrap();
        assert!(!file.exists());
        // Crash: The guard is never released, the file remains.
        std::mem::forget(engage(&file).unwrap());
        assert!(file.exists());
        assert_eq!(restore_pending(&file), Ok(true));
        assert!(!file.exists());
        println!("muted before: {}", saved.was_muted);
    }

    #[test]
    fn engage_refuses_while_an_old_state_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "0\nDevice").unwrap();
        assert!(engage(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "0\nDevice");
    }
}
