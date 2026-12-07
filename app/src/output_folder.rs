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
        // Ohne gespeicherte Wahl gilt FLAC; so vom Benutzer festgelegt.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(OutputFormat::Flac),
        Err(error) => Err(error),
    }
}

pub fn save_format(format: OutputFormat) -> io::Result<()> {
    atomic_write(
        &app_data_dir()?.join("output-format.txt"),
        format.label().as_bytes(),
    )
}

/// Datenordner der App. In Testbuilds ein eigener temporärer Ordner je
/// Testthread, damit Tests nie die echten Daten lesen oder überschreiben und
/// sich parallel nicht gegenseitig stören.
#[cfg(test)]
pub fn app_data_dir() -> io::Result<PathBuf> {
    let thread = format!("{:?}", std::thread::current().id());
    let thread: String = thread.chars().filter(char::is_ascii_digit).collect();
    Ok(std::env::temp_dir().join(format!("AudioLibrary-test-{}-{thread}", std::process::id())))
}

/// Datenordner der App unter `%LOCALAPPDATA%`.
#[cfg(not(test))]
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

/// `text` als Datei- oder Ordnername: höchstens 100 Zeichen, unter Windows
/// verbotene Zeichen als `_`, reservierte Gerätenamen mit `_` davor. `None`,
/// wenn nichts Brauchbares übrig bleibt.
fn safe_name(text: &str) -> Option<String> {
    let name: String = text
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
        return None;
    }
    let base = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && matches!(base.as_bytes()[3], b'1'..=b'9'));
    Some(if reserved {
        format!("_{name}")
    } else {
        name.to_owned()
    })
}

pub fn recording_path(folder: &Path, title: &str, format: OutputFormat) -> io::Result<PathBuf> {
    let name = safe_name(title).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Titel ergibt keinen gültigen Dateinamen",
        )
    })?;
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

/// Unterordner im Ausgabeordner. Beide zusammen ergeben
/// `<Tag>\<Playlist>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Subfolders {
    /// Ein Ordner je Aufnahmetag, z. B. `06-12-2026`.
    pub by_day: bool,
    /// Ein Ordner je Playlist, in der der Titel vorgemerkt wurde; Titel ohne
    /// Playlist landen ohne diesen Unterordner.
    pub by_playlist: bool,
}

const SUBFOLDERS_FILE: &str = "output-subfolders.txt";
const BY_DAY: &str = "tag";
const BY_PLAYLIST: &str = "playlist";

pub fn load_subfolders() -> io::Result<Subfolders> {
    load_subfolders_from(&app_data_dir()?.join(SUBFOLDERS_FILE))
}

fn load_subfolders_from(path: &Path) -> io::Result<Subfolders> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Subfolders::default()),
        Err(error) => return Err(error),
    };
    let mut subfolders = Subfolders::default();
    for line in text.lines().filter(|line| !line.is_empty()) {
        match line {
            BY_DAY => subfolders.by_day = true,
            BY_PLAYLIST => subfolders.by_playlist = true,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Gespeicherte Unterordner-Einstellung ist ungültig",
                ))
            }
        }
    }
    Ok(subfolders)
}

pub fn save_subfolders(subfolders: Subfolders) -> io::Result<()> {
    save_subfolders_to(&app_data_dir()?.join(SUBFOLDERS_FILE), subfolders)
}

fn save_subfolders_to(path: &Path, subfolders: Subfolders) -> io::Result<()> {
    let mut lines = Vec::new();
    if subfolders.by_day {
        lines.push(BY_DAY);
    }
    if subfolders.by_playlist {
        lines.push(BY_PLAYLIST);
    }
    atomic_write(path, lines.join("\n").as_bytes())
}

/// Ordner, in den eine Aufnahme geschrieben wird; legt fehlende Unterordner
/// an. `day` ist das lokale Datum (`TT-MM-JJJJ`), `playlist` der Name der
/// Playlist des Titels. Ein Name ohne brauchbare Zeichen ergibt keinen
/// Unterordner.
pub fn recording_folder(
    folder: &Path,
    subfolders: Subfolders,
    day: &str,
    playlist: Option<&str>,
) -> io::Result<PathBuf> {
    let mut target = folder.to_path_buf();
    if subfolders.by_day {
        target.push(day);
    }
    if let Some(name) = playlist
        .filter(|_| subfolders.by_playlist)
        .and_then(safe_name)
    {
        target.push(name);
    }
    fs::create_dir_all(&target)?;
    Ok(target)
}

/// Datum und Uhrzeit in der Ortszeit; `weekday` zählt ab Sonntag = 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub weekday: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// Rechnet Sekunden seit 1970 (UTC) in die Ortszeit um, mit der
/// Zeitzonen- und Sommerzeitregel von Windows für dieses Datum.
pub fn local_time(unix_seconds: u64) -> io::Result<LocalTime> {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    // FILETIME zählt 100-ns-Schritte seit 1601-01-01 (UTC).
    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let ticks = unix_seconds
        .checked_mul(10_000_000)
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_AS_FILETIME))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Zeitpunkt zu groß"))?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Beide Aufrufe schreiben nur in die übergebenen Strukturen.
    unsafe {
        FileTimeToSystemTime(&file_time, &mut utc).map_err(io::Error::other)?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).map_err(io::Error::other)?;
    }
    Ok(LocalTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        weekday: local.wDayOfWeek,
        hour: local.wHour,
        minute: local.wMinute,
        second: local.wSecond,
    })
}

/// Heutiges Datum in der Ortszeit in deutscher Schreibweise `TT-MM-JJJJ`.
pub fn local_day() -> io::Result<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let local = local_time(now)?;
    Ok(format!(
        "{:02}-{:02}-{:04}",
        local.day, local.month, local.year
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
        assert_eq!(load_format_from(&path).unwrap(), OutputFormat::Flac);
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

    #[test]
    fn subfolder_setting_round_trips_and_rejects_unknown_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SUBFOLDERS_FILE);
        assert_eq!(load_subfolders_from(&path).unwrap(), Subfolders::default());
        for by_day in [false, true] {
            for by_playlist in [false, true] {
                let wanted = Subfolders {
                    by_day,
                    by_playlist,
                };
                save_subfolders_to(&path, wanted).unwrap();
                assert_eq!(load_subfolders_from(&path).unwrap(), wanted);
            }
        }
        fs::write(&path, "tag\nmonat").unwrap();
        assert!(load_subfolders_from(&path).is_err());
    }

    #[test]
    fn recording_folder_nests_day_and_playlist() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let both = Subfolders {
            by_day: true,
            by_playlist: true,
        };
        let folder = recording_folder(root, both, "06-12-2026", Some("Party: Mix?")).unwrap();
        assert_eq!(folder, root.join("06-12-2026").join("Party_ Mix_"));
        assert!(folder.is_dir());
        // Ohne Playlist nur der Tagesordner.
        assert_eq!(
            recording_folder(root, both, "06-12-2026", None).unwrap(),
            root.join("06-12-2026")
        );
        let playlist_only = Subfolders {
            by_day: false,
            by_playlist: true,
        };
        assert_eq!(
            recording_folder(root, playlist_only, "06-12-2026", Some("Sommer")).unwrap(),
            root.join("Sommer")
        );
        // Unbrauchbarer Name: kein Unterordner.
        assert_eq!(
            recording_folder(root, playlist_only, "06-12-2026", Some(" .. ")).unwrap(),
            root.to_path_buf()
        );
        assert_eq!(
            recording_folder(root, Subfolders::default(), "06-12-2026", Some("Sommer")).unwrap(),
            root.to_path_buf()
        );
    }

    #[test]
    fn local_day_has_the_expected_shape() {
        let day = local_day().unwrap();
        let parts: Vec<&str> = day.split('-').collect();
        assert_eq!(parts.len(), 3, "{day}");
        assert_eq!(
            parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
            [2, 2, 4]
        );
        assert!(day.bytes().all(|c| c.is_ascii_digit() || c == b'-'));
    }
}
