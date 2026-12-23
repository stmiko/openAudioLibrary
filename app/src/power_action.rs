//! Hibernate or shut down after processing the task list.
//!
//! The sleep mode runs over `SetSuspendState` with `bHibernate = TRUE`, whether it is
//! available, says `IsPwrHibernateAllowed` (both powrprof.dll). It is shut down with
//! `shutdown.exe /s /t 0` from the system folder. On macOS only shutting down is offered: the
//! app asks the System Events to shut down, as the Apple menu does; hibernation is not
//! available.

#![cfg_attr(
    target_os = "windows",
    allow(unsafe_code, reason = "Windows power management calls")
)]

use crate::tr;
#[cfg(target_os = "windows")]
use std::path::PathBuf;

/// What to do after the last track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AfterRun {
    #[default]
    Nothing,
    Hibernate,
    Shutdown,
}

impl AfterRun {
    /// Display name for the selection.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => tr!("Nichts tun", "Do nothing"),
            Self::Hibernate => tr!("Ruhezustand", "Hibernate"),
            Self::Shutdown => tr!("Herunterfahren", "Shut down"),
        }
    }
}

/// `true` if Windows allows sleep.
#[cfg(all(target_os = "windows", not(test)))]
pub fn hibernate_available() -> bool {
    // SAFETY: The function has no parameters and only reads the system state.
    unsafe { windows::Win32::System::Power::IsPwrHibernateAllowed() }.as_bool()
}

/// macOS offers no hibernation that an app may start.
#[cfg(all(target_os = "macos", not(test)))]
pub fn hibernate_available() -> bool {
    false
}

#[cfg(test)]
pub fn hibernate_available() -> bool {
    true
}

#[cfg(target_os = "windows")]
fn shutdown_program() -> Result<PathBuf, String> {
    let root = std::env::var_os("SystemRoot").ok_or_else(|| {
        crate::tr!("SystemRoot ist nicht gesetzt", "SystemRoot is not set").to_owned()
    })?;
    let root = PathBuf::from(root);
    if !root.is_absolute() {
        return Err(crate::tr!(
            "SystemRoot ist kein absoluter Pfad",
            "SystemRoot is not an absolute path"
        )
        .into());
    }
    Ok(root.join("System32").join("shutdown.exe"))
}

/// Executes `action`. `Nothing` does nothing.
///
/// # Errors
///
/// Windows rejects sleep or `shutdown.exe` does not start or reports an error.
#[cfg(all(target_os = "windows", not(test)))]
pub fn perform(action: AfterRun) -> Result<(), String> {
    match action {
        AfterRun::Nothing => Ok(()),
        AfterRun::Hibernate => {
            // SAFETY: The three values are simple truth values; the function does not access
            // any memory of the caller.
            unsafe {
                use windows::Win32::Foundation::BOOLEAN;
                windows::Win32::System::Power::SetSuspendState(
                    BOOLEAN::from(true),
                    BOOLEAN::from(false),
                    BOOLEAN::from(false),
                )
            }
            .ok()
            .map_err(|error| {
                crate::trf!(
                    "Ruhezustand nicht möglich: {error}",
                    "Hibernation not possible: {error}"
                )
            })
        }
        AfterRun::Shutdown => {
            let status = std::process::Command::new(shutdown_program()?)
                .args(["/s", "/t", "0"])
                .status()
                .map_err(|error| {
                    crate::trf!(
                        "shutdown.exe nicht gestartet: {error}",
                        "shutdown.exe not started: {error}"
                    )
                })?;
            if status.success() {
                Ok(())
            } else {
                Err(crate::trf!(
                    "shutdown.exe meldet {status}",
                    "shutdown.exe reports {status}"
                ))
            }
        }
    }
}

/// Executes `action`. `Nothing` does nothing.
///
/// # Errors
///
/// Hibernation is requested, or `osascript` does not start or reports an error, for example
/// because the permission to control the System Events is missing.
#[cfg(all(target_os = "macos", not(test)))]
pub fn perform(action: AfterRun) -> Result<(), String> {
    match action {
        AfterRun::Nothing => Ok(()),
        AfterRun::Hibernate => Err(tr!(
            "Ruhezustand ist unter macOS nicht verfügbar",
            "Hibernation is not available on macOS"
        )
        .into()),
        AfterRun::Shutdown => {
            let output = std::process::Command::new("/usr/bin/osascript")
                .args(["-e", "tell application \"System Events\" to shut down"])
                .output()
                .map_err(|error| {
                    crate::trf!(
                        "osascript nicht gestartet: {error}",
                        "osascript not started: {error}"
                    )
                })?;
            if output.status.success() {
                Ok(())
            } else {
                Err(crate::trf!(
                    "Herunterfahren abgelehnt: {}",
                    "Shutdown refused: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Actions carried out; nothing is really triggered in tests.
    pub static PERFORMED: std::cell::RefCell<Vec<AfterRun>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Test version with the same signature as the Windows version"
)]
pub fn perform(action: AfterRun) -> Result<(), String> {
    PERFORMED.with(|performed| performed.borrow_mut().push(action));
    Ok(())
}

#[cfg(test)]
#[cfg(target_os = "windows")]
mod tests {
    use super::*;

    #[test]
    fn shutdown_program_lies_in_the_system_folder() {
        let program = shutdown_program().unwrap();
        assert!(program.is_absolute());
        assert!(
            program.ends_with("System32/shutdown.exe")
                || program.ends_with("System32\\shutdown.exe")
        );
    }
}
