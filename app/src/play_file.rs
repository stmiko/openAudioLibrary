//! Opens a recorded file in the program that the system has set for its file type: on
//! Windows through `ShellExecuteW`, on macOS through `/usr/bin/open`.

#![cfg_attr(
    target_os = "windows",
    allow(unsafe_code, reason = "ShellExecuteW call")
)]

use std::path::Path;

#[cfg(test)]
thread_local! {
    /// Files open in tests; it does not start a program.
    pub static OPENED: std::cell::RefCell<Vec<std::path::PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Passes `path` to Windows to open.
///
/// # Errors
///
/// Windows reports that the file cannot be opened, for example because no program is set for
/// the file type.
#[cfg(all(target_os = "windows", not(test)))]
pub fn open(path: &Path) -> Result<(), String> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file = HSTRING::from(path.as_os_str());
    // SAFETY: All strings live until after the call; without windows, parameters and working
    // folders, zero values are passed.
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
    // According to documentation from ShellExecuteW, a value above 32 means success.
    let code = result.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(crate::trf!(
            "Windows konnte die Datei nicht öffnen (Code {code})",
            "Windows could not open the file (code {code})"
        ))
    }
}

/// Passes `path` to `open`, which starts the program set for the file type.
///
/// # Errors
///
/// `open` does not start or reports an error, for example because no program is set.
#[cfg(all(target_os = "macos", not(test)))]
pub fn open(path: &Path) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/open")
        .arg(path)
        .output()
        .map_err(|error| {
            crate::trf!(
                "open wurde nicht gestartet: {error}",
                "open was not started: {error}"
            )
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(crate::trf!(
            "macOS konnte die Datei nicht öffnen: {}",
            "macOS could not open the file: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Test version with the same signature as the Windows version"
)]
pub fn open(path: &Path) -> Result<(), String> {
    OPENED.with(|opened| opened.borrow_mut().push(path.to_path_buf()));
    Ok(())
}
