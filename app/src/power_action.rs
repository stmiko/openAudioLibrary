//! Ruhezustand oder Herunterfahren, nachdem die Aufgabenliste abgearbeitet
//! ist.
//!
//! Der Ruhezustand läuft über `SetSuspendState` mit `bHibernate = TRUE`, ob er
//! zur Verfügung steht, sagt `IsPwrHibernateAllowed` (beide powrprof.dll).
//! Heruntergefahren wird mit `shutdown.exe /s /t 0` aus dem Systemordner.

use std::path::PathBuf;

/// Was nach dem letzten Titel geschehen soll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AfterRun {
    #[default]
    Nothing,
    Hibernate,
    Shutdown,
}

impl AfterRun {
    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => "Nichts tun",
            Self::Hibernate => "Ruhezustand",
            Self::Shutdown => "Herunterfahren",
        }
    }
}

/// `true`, wenn Windows den Ruhezustand erlaubt.
#[cfg(not(test))]
pub fn hibernate_available() -> bool {
    // SAFETY: Die Funktion hat keine Parameter und liest nur den Systemzustand.
    unsafe { windows::Win32::System::Power::IsPwrHibernateAllowed() }.as_bool()
}

#[cfg(test)]
pub fn hibernate_available() -> bool {
    true
}

fn shutdown_program() -> Result<PathBuf, String> {
    let root =
        std::env::var_os("SystemRoot").ok_or_else(|| "SystemRoot ist nicht gesetzt".to_owned())?;
    let root = PathBuf::from(root);
    if !root.is_absolute() {
        return Err("SystemRoot ist kein absoluter Pfad".into());
    }
    Ok(root.join("System32").join("shutdown.exe"))
}

/// Führt `action` aus. `Nothing` tut nichts.
///
/// # Errors
///
/// Windows lehnt den Ruhezustand ab oder `shutdown.exe` lässt sich nicht
/// starten beziehungsweise meldet einen Fehler.
#[cfg(not(test))]
pub fn perform(action: AfterRun) -> Result<(), String> {
    match action {
        AfterRun::Nothing => Ok(()),
        AfterRun::Hibernate => {
            // SAFETY: Die drei Werte sind einfache Wahrheitswerte; die Funktion
            // greift auf keinen Speicher des Aufrufers zu.
            unsafe {
                use windows::Win32::Foundation::BOOLEAN;
                windows::Win32::System::Power::SetSuspendState(
                    BOOLEAN::from(true),
                    BOOLEAN::from(false),
                    BOOLEAN::from(false),
                )
            }
            .ok()
            .map_err(|error| format!("Ruhezustand nicht möglich: {error}"))
        }
        AfterRun::Shutdown => {
            let status = std::process::Command::new(shutdown_program()?)
                .args(["/s", "/t", "0"])
                .status()
                .map_err(|error| format!("shutdown.exe nicht gestartet: {error}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("shutdown.exe meldet {status}"))
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Ausgeführte Aktionen; in Tests wird nichts wirklich ausgelöst.
    pub static PERFORMED: std::cell::RefCell<Vec<AfterRun>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub fn perform(action: AfterRun) -> Result<(), String> {
    PERFORMED.with(|performed| performed.borrow_mut().push(action));
    Ok(())
}

#[cfg(test)]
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
