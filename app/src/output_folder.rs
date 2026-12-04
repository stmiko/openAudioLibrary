use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows::{
    core::{HRESULT, PCWSTR},
    Win32::{
        Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_APARTMENTTHREADED,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
                SIGDN_FILESYSPATH,
            },
        },
    },
};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Wav,
    Flac,
    Mp3,
}

impl OutputFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
        }
    }
}

pub fn load_format() -> io::Result<OutputFormat> {
    load_format_from(&app_data_dir()?.join("output-format.txt"))
}

fn load_format_from(path: &Path) -> io::Result<OutputFormat> {
    match fs::read_to_string(path) {
        Ok(value) => match value.as_str() {
            "WAV" => Ok(OutputFormat::Wav),
            "FLAC" => Ok(OutputFormat::Flac),
            "MP3" => Ok(OutputFormat::Mp3),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Gespeichertes Ausgabeformat ist ungültig",
            )),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(OutputFormat::Wav),
        Err(error) => Err(error),
    }
}

pub fn save_format(format: OutputFormat) -> io::Result<()> {
    atomic_write(
        &app_data_dir()?.join("output-format.txt"),
        format.label().as_bytes(),
    )
}

pub fn app_data_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA ist nicht gesetzt"))?;
    let base = PathBuf::from(base);
    if !base.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "LOCALAPPDATA ist kein absoluter Pfad",
        ));
    }
    Ok(base.join("AudioLibrary"))
}

fn settings_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("output-folder.txt"))
}

pub fn load() -> io::Result<Option<PathBuf>> {
    load_from(&settings_path()?)
}

fn load_from(path: &Path) -> io::Result<Option<PathBuf>> {
    match fs::read_to_string(path) {
        Ok(value) => {
            let folder = PathBuf::from(value);
            if !folder.is_absolute() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Gespeicherter Ausgabeordner ist ungültig",
                ));
            }
            Ok(Some(folder))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn save(folder: &Path) -> io::Result<()> {
    save_to(&settings_path()?, folder)
}

pub fn recording_path(folder: &Path, title: &str, format: OutputFormat) -> io::Result<PathBuf> {
    let name: String = title
        .chars()
        .take(100)
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Titel ergibt keinen gültigen Dateinamen",
        ));
    }
    let base = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && matches!(base.as_bytes()[3], b'1'..=b'9'));
    let name = if reserved {
        format!("_{name}")
    } else {
        name.to_owned()
    };
    for index in 1u32.. {
        let filename = if index == 1 {
            format!("{name}.wav")
        } else {
            format!("{name} ({index}).wav")
        };
        let path = folder.join(filename);
        let output_exists =
            format == OutputFormat::Flac && path.with_extension("flac").try_exists()?;
        if !path.try_exists()? && !output_exists {
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Kein freier Dateiname verfügbar",
    ))
}

fn save_to(settings: &Path, folder: &Path) -> io::Result<()> {
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Ausgabeordner ist kein vorhandenes absolutes Verzeichnis",
        ));
    }
    let value = folder.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Ausgabeordner enthält ungültiges Unicode",
        )
    })?;
    atomic_write(settings, value.as_bytes())
}

pub fn atomic_write(settings: &Path, value: &[u8]) -> io::Result<()> {
    let parent = settings.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Einstellungspfad ohne Verzeichnis",
        )
    })?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".audio-library-{}-{}.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(value)?;
        file.sync_all()?;
        drop(file);
        let from: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = settings.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
            .map_err(io::Error::other)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        if let Err(cleanup_error) = fs::remove_file(&temporary) {
            return Err(io::Error::other(format!(
                "{error}; temporäre Datei konnte nicht entfernt werden: {cleanup_error}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

struct ComGuard;
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub fn choose() -> windows::core::Result<Option<PathBuf>> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _com = ComGuard;
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Err(error) = dialog.Show(GetActiveWindow()) {
            if error.code() == HRESULT(0x800704c7_u32 as i32) {
                return Ok(None);
            }
            return Err(error);
        }
        let item = dialog.GetResult()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = path.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(result?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_format_persists_and_rejects_invalid_data() {
        let root = std::env::temp_dir().join(format!(
            "audio-format-test-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("output-format.txt");
        assert_eq!(load_format_from(&path).unwrap(), OutputFormat::Wav);
        for format in [OutputFormat::Wav, OutputFormat::Flac, OutputFormat::Mp3] {
            atomic_write(&path, format.label().as_bytes()).unwrap();
            assert_eq!(load_format_from(&path).unwrap(), format);
        }
        fs::write(&path, b"invalid").unwrap();
        assert_eq!(
            load_format_from(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn saves_and_reloads_output_folder() {
        let root = std::env::temp_dir().join(format!("audio-folder-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let settings = root.join("settings").join("folder.txt");
        assert_eq!(load_from(&settings).unwrap(), None);
        save_to(&settings, &root).unwrap();
        assert_eq!(load_from(&settings).unwrap(), Some(root.clone()));
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        save_to(&settings, &other).unwrap();
        assert_eq!(load_from(&settings).unwrap(), Some(other.clone()));
        assert!(save_to(&settings, Path::new("relative")).is_err());
        assert_eq!(load_from(&settings).unwrap(), Some(other.clone()));
        fs::remove_file(settings).unwrap();
        fs::remove_dir(root.join("settings")).unwrap();
        fs::remove_dir(other).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn uses_safe_title_without_overwriting() {
        let root = std::env::temp_dir().join(format!("audio-name-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let first = recording_path(&root, "Lied: Teil 1", OutputFormat::Wav).unwrap();
        assert_eq!(first.file_name().unwrap(), "Lied_ Teil 1.wav");
        fs::write(&first, b"existing").unwrap();
        assert_eq!(
            recording_path(&root, "Lied: Teil 1", OutputFormat::Wav)
                .unwrap()
                .file_name()
                .unwrap(),
            "Lied_ Teil 1 (2).wav"
        );
        assert_eq!(
            recording_path(&root, "CON", OutputFormat::Wav)
                .unwrap()
                .file_name()
                .unwrap(),
            "_CON.wav"
        );
        assert!(recording_path(&root, "... ", OutputFormat::Wav).is_err());
        let existing_flac = root.join("Lied_ Teil 1 (2).flac");
        fs::write(&existing_flac, b"existing flac").unwrap();
        assert_eq!(
            recording_path(&root, "Lied: Teil 1", OutputFormat::Flac)
                .unwrap()
                .file_name()
                .unwrap(),
            "Lied_ Teil 1 (3).wav"
        );
        assert_eq!(fs::read(&existing_flac).unwrap(), b"existing flac");
        fs::remove_file(existing_flac).unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"existing");
        fs::remove_file(first).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
