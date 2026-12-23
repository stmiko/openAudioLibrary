//! Renaming finished files.
//!
//! On Windows both functions use `MoveFileExW` with `MOVEFILE_WRITE_THROUGH`; according to
//! Microsoft documentation, the call only returns when the renaming is on the disk. Without
//! `MOVEFILE_REPLACE_EXISTING`, it fails if the target already exists. Unlike hard links,
//! renaming works within a drive on any file system.
//!
//! Measured on 11-12-2026 with `LongPathsEnabled` = 0: For a target with 331 characters,
//! `std::fs::write` creates the file, but `MoveFileExW` with the normal path fails with
//! "Path not found". Therefore, both paths go as `\\?\` path to Windows.
//!
//! On macOS publishing uses `renamex_np` with `RENAME_EXCL`. The `rename(2)` manual page
//! describes it as an atomic rename that fails with `EEXIST` if the target exists; volumes
//! without support report an error instead of renaming. Replacing uses `rename(2)`, which
//! replaces an existing target atomically. Unlike `MOVEFILE_WRITE_THROUGH`, neither call
//! waits until the directory entry is on the disk.

#![allow(unsafe_code, reason = "MoveFileExW and renamex_np calls")]

#[cfg(target_os = "windows")]
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Prefix},
};
use std::{io, path::Path};

#[cfg(target_os = "windows")]
use windows::{
    core::PCWSTR,
    Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS,
    },
};

/// `from` gives the name `to`. An existing `to` remains unchanged and the call fails.
///
/// # Errors
///
/// Any error of the rename call, especially an already existing target
/// (`io::ErrorKind::AlreadyExists`).
#[cfg(target_os = "windows")]
pub fn publish_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    rename(from, to, MOVEFILE_WRITE_THROUGH)
}

/// Replaces `to` with `from`. Only for files of the app itself (settings, states) and for
/// saving in the tag editor after checking it (`coding_guideline.md` §15), otherwise never
/// for expenses.
///
/// # Errors
///
/// Any error of the rename call.
#[cfg(target_os = "windows")]
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    rename(from, to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
}

/// Absolute path with `\\?\` prefix; therefore, the limit of 260 characters does not apply.
/// `std::path::absolute` resolves `.` and `..` as required by such a path.
#[cfg(target_os = "windows")]
pub fn verbatim(path: &Path) -> io::Result<OsString> {
    let path = std::path::absolute(path)?;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Ok(path.into_os_string());
    };
    let mut text = OsString::new();
    match prefix.kind() {
        Prefix::Disk(_) => {
            text.push(r"\\?\");
            text.push(path.as_os_str());
        }
        Prefix::UNC(..) => {
            text.push(r"\\?\UNC");
            // `\\server\share\…` without the first of the two backslashes.
            let wide: Vec<u16> = path.as_os_str().encode_wide().skip(1).collect();
            text.push(OsString::from_wide(&wide));
        }
        // Already an `\\?\` or device path.
        _ => text.push(path.as_os_str()),
    }
    Ok(text)
}

#[cfg(target_os = "windows")]
fn rename(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> io::Result<()> {
    let from: Vec<u16> = verbatim(from)?.encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = verbatim(to)?.encode_wide().chain(Some(0)).collect();
    // SAFETY: Both pointers point to null-terminated UTF-16 paths that live until the end of
    // the call; the function does not retain any of the pointers.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }
        .map_err(|error| os_error(&error))
}

/// Returns an error from `MoveFileExW` its type of error, such as `AlreadyExists` if the
/// target is present. The Windows binding reports it as HRESULT; Win32 errors are in it with
/// the identifier 0x8007 in the upper 16 bit.
#[cfg(target_os = "windows")]
fn os_error(error: &windows::core::Error) -> io::Error {
    let code = error.code().0.cast_unsigned();
    if code & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xFFFF).cast_signed())
    } else {
        io::Error::other(error.clone())
    }
}

/// `from` gives the name `to`. An existing `to` remains unchanged and the call fails.
///
/// # Errors
///
/// Any error of `renamex_np`, especially an already existing target
/// (`io::ErrorKind::AlreadyExists`), or a path with a null byte.
#[cfg(target_os = "macos")]
pub fn publish_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: Both pointers point to null-terminated paths that live until the end of the
    // call; the function does not retain any of the pointers.
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Replaces `to` with `from`; the same restrictions apply as on Windows.
///
/// # Errors
///
/// Any error of `rename(2)`.
#[cfg(target_os = "macos")]
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("new.part"), dir.path().join("target.wav"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        assert_eq!(
            publish_no_replace(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&to).unwrap(), b"old");
        assert_eq!(std::fs::read(&from).unwrap(), b"new");
        std::fs::remove_file(&to).unwrap();
        publish_no_replace(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
    }

    #[test]
    fn replacing_overwrites_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("neu.tmp"), dir.path().join("setting.txt"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        replace(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
    }

    #[test]
    fn publishing_works_beyond_260_characters() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a".repeat(100)).join("b".repeat(100));
        std::fs::create_dir_all(&deep).unwrap();
        let to = deep.join(format!("{}.wav", "t".repeat(80)));
        let from = deep.join(format!("{}.wav.0-0.part", "t".repeat(80)));
        assert!(to.as_os_str().len() > 260);
        std::fs::write(&from, b"new").unwrap();
        publish_no_replace(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn verbatim_paths_keep_disk_and_share() {
        assert_eq!(
            verbatim(Path::new(r"C:\a\..\b\c.wav")).unwrap(),
            r"\\?\C:\b\c.wav"
        );
        assert_eq!(
            verbatim(Path::new(r"\\server\share\c.wav")).unwrap(),
            r"\\?\UNC\server\share\c.wav"
        );
        assert_eq!(
            verbatim(Path::new(r"\\?\C:\c.wav")).unwrap(),
            r"\\?\C:\c.wav"
        );
    }
}
