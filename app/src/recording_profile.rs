#![forbid(unsafe_code)]

#[cfg(target_os = "windows")]
use std::os::windows::fs::OpenOptionsExt;
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

/// `WebView2` profile for recording. As long as the value lives, it keeps the lock file open
/// without sharing, thus excluding other instances. On macOS an exclusive file lock
/// (`File::try_lock`) does the same; `WKWebView` keeps its data in its own data store, the
/// folder only marks the lease.
pub struct RecordingProfile {
    path: PathBuf,
    _lock: File,
}

impl RecordingProfile {
    /// Occupies the profile under `base` and creates the folders as needed.
    ///
    /// # Errors
    ///
    /// Another instance holds the lock file, or a folder cannot be created.
    pub fn acquire(base: &Path) -> io::Result<Self> {
        fs::create_dir_all(base)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(target_os = "windows")]
        options.share_mode(0);
        let lock = options.open(base.join("recording-profile.lock"))?;
        #[cfg(target_os = "macos")]
        lock.try_lock().map_err(io::Error::from)?;
        let path = base.join("WebView2-Recording");
        fs::create_dir_all(&path)?;
        Ok(Self { path, _lock: lock })
    }

    /// Profile folder `WebView2-Recording`.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_lease_excludes_other_app_instances_and_can_be_reacquired() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("WebView2-Recording");
        std::fs::create_dir(&existing).unwrap();
        let marker = existing.join("existing-data");
        std::fs::write(&marker, b"preserved").unwrap();
        let first = RecordingProfile::acquire(dir.path()).unwrap();
        assert_eq!(first.path(), existing);
        assert_eq!(std::fs::read(marker).unwrap(), b"preserved");
        assert!(RecordingProfile::acquire(dir.path()).is_err());
        drop(first);
        assert!(RecordingProfile::acquire(dir.path()).is_ok());
    }
}
