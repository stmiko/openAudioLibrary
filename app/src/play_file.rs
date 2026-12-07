//! Öffnet eine aufgenommene Datei im Programm, das Windows für ihren
//! Dateityp eingestellt hat.

use std::path::Path;

#[cfg(test)]
thread_local! {
    /// In Tests geöffnete Dateien; es startet kein Programm.
    pub static OPENED: std::cell::RefCell<Vec<std::path::PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Übergibt `path` an Windows zum Öffnen.
///
/// # Errors
///
/// Windows meldet, dass sich die Datei nicht öffnen lässt, etwa weil kein
/// Programm für den Dateityp eingestellt ist.
#[cfg(not(test))]
pub fn open(path: &Path) -> Result<(), String> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file = HSTRING::from(path.as_os_str());
    // SAFETY: Alle Zeichenketten leben bis nach dem Aufruf; ohne Fenster,
    // Parameter und Arbeitsordner werden Nullwerte übergeben.
    let result = unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Laut Dokumentation von ShellExecuteW bedeutet ein Wert über 32 Erfolg.
    let code = result.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!(
            "Windows konnte die Datei nicht öffnen (Code {code})"
        ))
    }
}

#[cfg(test)]
pub fn open(path: &Path) -> Result<(), String> {
    OPENED.with(|opened| opened.borrow_mut().push(path.to_path_buf()));
    Ok(())
}
