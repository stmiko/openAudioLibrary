#![allow(
    unsafe_code,
    reason = "Windows file time and time zone conversion, localtime_r on macOS"
)]

use crate::tr;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
#[cfg(target_os = "windows")]
use windows::{
    core::HRESULT,
    Win32::{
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

/// Format in which recordings are stored. MP3 is selectable, but not yet implemented for
/// recordings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Wav,
    Flac,
    Mp3,
}

impl OutputFormat {
    /// Display name; at the same time the stored value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
        }
    }
}

/// Saved output format; no saved choice FLAC.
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
                tr!(
                    "Gespeichertes Ausgabeformat ist ungültig",
                    "Saved output format is invalid"
                ),
            )),
        },
        // Without saved choice, FLAC applies; so set by the user.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(OutputFormat::Flac),
        Err(error) => Err(error),
    }
}

/// Saves the output format.
pub fn save_format(format: OutputFormat) -> io::Result<()> {
    atomic_write(
        &app_data_dir()?.join("output-format.txt"),
        format.label().as_bytes(),
    )
}

/// Data folder of the app. In test builds, a separate temporary folder per test thread so
/// that tests never read or overwrite the real data and do not interfere with each other in
/// parallel.
#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Test version with the same signature as the Windows version"
)]
pub fn app_data_dir() -> io::Result<PathBuf> {
    let thread = format!("{:?}", std::thread::current().id());
    let thread: String = thread.chars().filter(char::is_ascii_digit).collect();
    Ok(std::env::temp_dir().join(format!("AudioLibrary-test-{}-{thread}", std::process::id())))
}

/// Data folder of the app under `%LOCALAPPDATA%`.
#[cfg(all(target_os = "windows", not(test)))]
pub fn app_data_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            crate::tr!("LOCALAPPDATA ist nicht gesetzt", "LOCALAPPDATA is not set"),
        )
    })?;
    let base = PathBuf::from(base);
    if !base.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!(
                "LOCALAPPDATA ist kein absoluter Pfad",
                "LOCALAPPDATA is not an absolute path"
            ),
        ));
    }
    Ok(base.join("AudioLibrary"))
}

/// Data folder of the app under `~/Library/Application Support`, the folder Apple's File
/// System Programming Guide names for app data. `std::env::home_dir` reads `HOME` and falls
/// back to the user database.
#[cfg(all(target_os = "macos", not(test)))]
pub fn app_data_dir() -> io::Result<PathBuf> {
    let home = std::env::home_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            crate::tr!(
                "Benutzerordner ist nicht bekannt",
                "Home folder is not known"
            ),
        )
    })?;
    if !home.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!(
                "Benutzerordner ist kein absoluter Pfad",
                "Home folder is not an absolute path"
            ),
        ));
    }
    Ok(home.join("Library/Application Support/AudioLibrary"))
}

fn settings_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("output-folder.txt"))
}

/// Stored output folder; `None` if none is selected.
///
/// # Errors
///
/// The setting is not readable or does not contain an absolute path.
pub fn load() -> io::Result<Option<PathBuf>> {
    load_from(&settings_path()?)
}

fn load_from(path: &Path) -> io::Result<Option<PathBuf>> {
    load_folder_from(path, crate::tr!("Ausgabeordner", "output folder"))
}

/// Stored folder from `path`; `what` names it in error messages.
fn load_folder_from(path: &Path, what: &str) -> io::Result<Option<PathBuf>> {
    match fs::read_to_string(path) {
        Ok(value) => {
            let folder = PathBuf::from(value);
            if !folder.is_absolute() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    crate::trf!(
                        "Gespeicherter {what} ist ungültig",
                        "Saved {what} is invalid"
                    ),
                ));
            }
            Ok(Some(folder))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Saves the output folder.
pub fn save(folder: &Path) -> io::Result<()> {
    save_to(&settings_path()?, folder)
}

fn log_settings_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("log-folder.txt"))
}

/// Self-chosen log folder; `None` if the default applies.
///
/// # Errors
///
/// The setting is not readable or does not contain an absolute path.
pub fn load_log_folder() -> io::Result<Option<PathBuf>> {
    load_folder_from(
        &log_settings_path()?,
        crate::tr!("Log-Ordner", "log folder"),
    )
}

/// Saves its own log folder.
///
/// # Errors
///
/// No absolute directory or clerical errors.
pub fn save_log_folder(folder: &Path) -> io::Result<()> {
    save_folder_to(
        &log_settings_path()?,
        folder,
        crate::tr!("Log-Ordner", "log folder"),
    )
}

/// Remove your own log folder; then the specification applies again.
///
/// # Errors
///
/// The setting cannot be deleted.
pub fn reset_log_folder() -> io::Result<()> {
    reset_log_folder_at(&log_settings_path()?)
}

fn reset_log_folder_at(settings: &Path) -> io::Result<()> {
    match fs::remove_file(settings) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Folder for the log files: your own, otherwise `<output>\log`, without output folder none.
pub fn log_dir(custom: Option<&Path>, output: Option<&Path>) -> Option<PathBuf> {
    custom
        .map(Path::to_path_buf)
        .or_else(|| output.map(|folder| folder.join("log")))
}

/// `text` as file or folder name: maximum 100 characters, Windows prohibited characters as
/// `_`, reserved device names with `_` before. `None`, if nothing useful is left.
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
    let base = name.split('.').next().unwrap_or(name);
    Some(if is_reserved(base) {
        format!("_{name}")
    } else {
        name.to_owned()
    })
}

/// Windows device names reserved under Microsoft's “Naming Files, Paths, and Namespaces”,
/// including `COM0`, `LPT0` and superscript digits ¹, ² and ³. Ignore trailing spaces.
fn is_reserved(base: &str) -> bool {
    let upper = base.trim_end().to_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper.strip_prefix(prefix).is_some_and(|rest| {
                let mut chars = rest.chars();
                matches!(
                    (chars.next(), chars.next()),
                    (Some('0'..='9' | '¹' | '²' | '³'), None)
                )
            })
        })
}

/// Choose an unused WAV path such as `<Title>.wav` or `<Title> (2).wav`. For FLAC, the
/// `.flac` path must also be available.
///
/// # Errors
///
/// `InvalidInput` if the track does not produce a valid filename.
pub fn recording_path(folder: &Path, title: &str, format: OutputFormat) -> io::Result<PathBuf> {
    let name = safe_name(title).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!(
                "Titel ergibt keinen gültigen Dateinamen",
                "Title gives no valid file name"
            ),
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
        crate::tr!(
            "Kein freier Dateiname verfügbar",
            "No free file name available"
        ),
    ))
}

/// Enabling both options creates `<day>\<playlist>` under the output folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Subfolders {
    /// One folder per recording day, e.g. `06-12-2026`.
    pub by_day: bool,
    /// Group tracks by the playlist they were queued from. Tracks without a playlist
    /// skip this subfolder.
    pub by_playlist: bool,
}

const SUBFOLDERS_FILE: &str = "output-subfolders.txt";
const BY_DAY: &str = "tag";
const BY_PLAYLIST: &str = "playlist";

/// Stored subfolders; no file.
///
/// # Errors
///
/// Unknown line in the file.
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
                    crate::tr!(
                        "Gespeicherte Unterordner-Einstellung ist ungültig",
                        "Saved subfolder setting is invalid"
                    ),
                ))
            }
        }
    }
    Ok(subfolders)
}

/// Save the subfolders.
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

/// Return the recording folder and create any missing subfolders. `day` is the local
/// date (`DD-MM-YYYY`). Skip the playlist subfolder if `playlist` contains no usable
/// characters.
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

/// Date and time in local time; `weekday` counts from Sunday = 0.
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

/// Calculates seconds since 1970 (UTC) into local time, using Windows’ time zone and
/// daylight saving time rule for that date.
#[cfg(target_os = "windows")]
pub fn local_time(unix_seconds: u64) -> io::Result<LocalTime> {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    // FILETIME counts 100-ns steps since 1601-01-01 (UTC).
    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let ticks = unix_seconds
        .checked_mul(10_000_000)
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_AS_FILETIME))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::tr!("Zeitpunkt zu groß", "Point in time too large"),
            )
        })?;
    let file_time = FILETIME {
        dwLowDateTime: u32::try_from(ticks & 0xFFFF_FFFF).unwrap_or_default(),
        dwHighDateTime: u32::try_from(ticks >> 32).unwrap_or_default(),
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Both calls write only in the transferred structures.
    unsafe {
        FileTimeToSystemTime(&raw const file_time, &raw mut utc).map_err(io::Error::other)?;
        SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local)
            .map_err(io::Error::other)?;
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

/// Calculates seconds since 1970 (UTC) into local time with the time zone and daylight
/// saving time rule of the system (`localtime_r`).
#[cfg(target_os = "macos")]
pub fn local_time(unix_seconds: u64) -> io::Result<LocalTime> {
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!("Zeitpunkt zu groß", "Point in time too large"),
        )
    };
    let time = libc::time_t::try_from(unix_seconds).map_err(|_| too_large())?;
    // SAFETY: `tm` consists of integers and a pointer, for which zero is a valid value.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: Both pointers point to valid local values during the call.
    let result = unsafe { libc::localtime_r(&raw const time, &raw mut local) };
    if result.is_null() {
        return Err(io::Error::last_os_error());
    }
    let field = |value: libc::c_int| u16::try_from(value).map_err(|_| too_large());
    Ok(LocalTime {
        year: field(local.tm_year + 1900)?,
        month: field(local.tm_mon + 1)?,
        day: field(local.tm_mday)?,
        weekday: field(local.tm_wday)?,
        hour: field(local.tm_hour)?,
        minute: field(local.tm_min)?,
        // A leap second is shown as the last regular second.
        second: field(local.tm_sec.min(59))?,
    })
}

/// Current local date in `DD-MM-YYYY` format.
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
    save_folder_to(
        settings,
        folder,
        crate::tr!("Ausgabeordner", "output folder"),
    )
}

/// Saves `folder` to `settings`; `what` identifies it in error messages.
fn save_folder_to(settings: &Path, folder: &Path, what: &str) -> io::Result<()> {
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::trf!(
                "{what} ist kein vorhandenes absolutes Verzeichnis",
                "{what} is not an existing absolute folder"
            ),
        ));
    }
    let value = folder.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::trf!(
                "{what} enthält ungültiges Unicode",
                "{what} contains invalid Unicode"
            ),
        )
    })?;
    atomic_write(settings, value.as_bytes())
}

/// Replaces `settings` completely or not at all: The content goes first to a cache file in
/// the same folder and is renamed only after `sync_all`. The folder is created when
/// necessary.
pub fn atomic_write(settings: &Path, value: &[u8]) -> io::Result<()> {
    let parent = settings.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!(
                "Einstellungspfad ohne Verzeichnis",
                "Settings path without folder"
            ),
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
        crate::safe_fs::replace(&temporary, settings)
    })();
    if let Err(error) = result {
        if let Err(cleanup_error) = fs::remove_file(&temporary) {
            return Err(io::Error::other(crate::trf!(
                "{error}; temporäre Datei konnte nicht entfernt werden: {cleanup_error}",
                "{error}; temporary file could not be removed: {cleanup_error}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
struct ComGuard;
#[cfg(target_os = "windows")]
impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: Balances the successful `CoInitializeEx` in `choose` on the same thread;
        // the guard is created only after this call.
        unsafe { CoUninitialize() }
    }
}

/// Shows the Windows folder dialog. `Ok(None)` if the user cancels.
///
/// # Errors
///
/// COM and dialog errors, except for cancellation by the user.
#[cfg(target_os = "windows")]
pub fn choose() -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: COM is initialized on this thread and released again via `ComGuard`; all
    // interfaces live only in this block. The memory supplied by `GetDisplayName` is
    // released with `CoTaskMemFree` exactly once after the text is copied.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _com = ComGuard;
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Err(error) = dialog.Show(GetActiveWindow()) {
            if error.code() == HRESULT(0x8007_04c7_u32.cast_signed()) {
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

/// Shows the folder dialog of `choose folder` (`AppleScript`, run by `/usr/bin/osascript`).
/// `Ok(None)` if the user cancels.
///
/// # Errors
///
/// `osascript` does not start or reports an error other than the cancellation.
#[cfg(target_os = "macos")]
pub fn choose() -> Result<Option<PathBuf>, String> {
    let prompt = crate::tr!("Ordner wählen", "Choose folder");
    let output = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            &format!("POSIX path of (choose folder with prompt \"{prompt}\")"),
        ])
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
    // AppleScript reports a cancellation as error -128 (`errAEUserCanceled`).
    if error.ends_with("(-128)") {
        Ok(None)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_folder_defaults_to_output_and_can_be_set_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("Output");
        let custom = dir.path().join("Logs");
        fs::create_dir(&output).unwrap();
        fs::create_dir(&custom).unwrap();
        assert_eq!(log_dir(None, None), None);
        assert_eq!(log_dir(None, Some(&output)), Some(output.join("log")));
        assert_eq!(log_dir(Some(&custom), Some(&output)), Some(custom.clone()));
        assert_eq!(log_dir(Some(&custom), None), Some(custom.clone()));

        let settings = dir.path().join("log-folder.txt");
        assert_eq!(load_folder_from(&settings, "log folder").unwrap(), None);
        save_folder_to(&settings, &custom, "log folder").unwrap();
        assert_eq!(
            load_folder_from(&settings, "log folder").unwrap(),
            Some(custom.clone())
        );
        let missing = save_folder_to(&settings, &dir.path().join("missing"), "log folder");
        assert!(missing.unwrap_err().to_string().starts_with("log folder"));
        reset_log_folder_at(&settings).unwrap();
        reset_log_folder_at(&settings).unwrap();
        assert_eq!(load_folder_from(&settings, "log folder").unwrap(), None);
    }

    #[test]
    fn all_reserved_device_names_get_a_prefix() {
        for name in [
            "CON", "prn", "Aux", "NUL.txt", "COM0", "COM9", "LPT0", "lpt5", "COM¹", "LPT³",
            "CON .wav",
        ] {
            let safe = safe_name(name).unwrap();
            assert_eq!(safe, format!("_{name}"), "{name}");
        }
        for name in ["COM", "COM10", "LPT¹2", "CONSOLE", "Comet", "NULL", "COMA"] {
            assert_eq!(safe_name(name).unwrap(), name, "{name}");
        }
    }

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
        let first = recording_path(&root, "Song: Part 1", OutputFormat::Wav).unwrap();
        assert_eq!(first.file_name().unwrap(), "Song_ Part 1.wav");
        fs::write(&first, b"existing").unwrap();
        assert_eq!(
            recording_path(&root, "Song: Part 1", OutputFormat::Wav)
                .unwrap()
                .file_name()
                .unwrap(),
            "Song_ Part 1 (2).wav"
        );
        assert_eq!(
            recording_path(&root, "CON", OutputFormat::Wav)
                .unwrap()
                .file_name()
                .unwrap(),
            "_CON.wav"
        );
        assert!(recording_path(&root, "... ", OutputFormat::Wav).is_err());
        let existing_flac = root.join("Song_ Part 1 (2).flac");
        fs::write(&existing_flac, b"existing flac").unwrap();
        assert_eq!(
            recording_path(&root, "Song: Part 1", OutputFormat::Flac)
                .unwrap()
                .file_name()
                .unwrap(),
            "Song_ Part 1 (3).wav"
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
        fs::write(&path, "week\nmonth").unwrap();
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
        // Without playlist only the day folder.
        assert_eq!(
            recording_folder(root, both, "06-12-2026", None).unwrap(),
            root.join("06-12-2026")
        );
        let playlist_only = Subfolders {
            by_day: false,
            by_playlist: true,
        };
        assert_eq!(
            recording_folder(root, playlist_only, "06-12-2026", Some("Summer")).unwrap(),
            root.join("Summer")
        );
        // Unusable name: no subfolder.
        assert_eq!(
            recording_folder(root, playlist_only, "06-12-2026", Some(" .. ")).unwrap(),
            root.to_path_buf()
        );
        assert_eq!(
            recording_folder(root, Subfolders::default(), "06-12-2026", Some("Summer")).unwrap(),
            root.to_path_buf()
        );
    }

    #[cfg(target_os = "windows")]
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
