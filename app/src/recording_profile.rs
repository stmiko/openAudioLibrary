use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub struct RecordingProfile {
    path: PathBuf,
    _lock: File,
}

impl RecordingProfile {
    pub fn acquire(base: &Path) -> io::Result<Self> {
        fs::create_dir_all(base)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(base.join("recording-profile.lock"))?;
        let path = base.join("WebView2-Recording");
        fs::create_dir_all(&path)?;
        Ok(Self { path, _lock: lock })
    }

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
        let first = RecordingProfile::acquire(dir.path()).unwrap();
        assert!(first.path().is_dir());
        assert!(RecordingProfile::acquire(dir.path()).is_err());
        drop(first);
        assert!(RecordingProfile::acquire(dir.path()).is_ok());
    }
}
