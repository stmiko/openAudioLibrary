//! File selection of the macOS build through the standard dialog of `choose file`
//! (`AppleScript`, run by `/usr/bin/osascript`). The dialog runs in its own process; the
//! window of the app waits until it is closed.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Error number of `AppleScript` when the user cancels (`errAEUserCanceled`).
const CANCELLED: &str = "(-128)";

/// Text in `AppleScript` quotes; backslash and quote are escaped.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Shows the dialog with the prompt `title`, opened in `folder` if given. `Ok(None)` if the
/// user cancels.
///
/// # Errors
///
/// `osascript` does not start or reports an error other than the cancellation.
pub fn choose_file(title: &str, folder: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let location = folder
        .filter(|folder| folder.is_dir())
        .map(|folder| {
            format!(
                " default location (POSIX file {})",
                quoted(&folder.to_string_lossy())
            )
        })
        .unwrap_or_default();
    let script = format!(
        "POSIX path of (choose file with prompt {}{location})",
        quoted(title)
    );
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|error| {
            crate::trf!(
                "osascript nicht gestartet: {error}",
                "osascript not started: {error}"
            )
        })?;
    if output.status.success() {
        let path = String::from_utf8_lossy(&output.stdout)
            .trim_end_matches('\n')
            .to_owned();
        return Ok((!path.is_empty()).then(|| PathBuf::from(path)));
    }
    let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if error.ends_with(CANCELLED) {
        Ok(None)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn quotes_and_backslashes_are_escaped() {
        assert_eq!(quoted(r#"a "b" \c"#), r#""a \"b\" \\c""#);
    }
}
