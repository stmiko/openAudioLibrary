//! Language of the user interface: German or English.
//!
//! The chosen language is the only source for every text on screen and for the names of new
//! files the app creates. It is read through [`current`] and changed only through [`set`],
//! which also saves it. Without a saved choice the Windows display language decides: German
//! if its primary language is German, English otherwise. On macOS English applies then.
//!
//! The log and the recording reports are always English. A message that is shown on screen
//! as well is built twice: in English for the log through [`in_english`] or [`logged!`], and
//! in the current language for the screen.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::app_log::{self, Area};
use crate::output_folder::{app_data_dir, atomic_write};

/// Language of the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    German,
    English,
}

impl Language {
    /// Every language the app offers, in the order of the settings list.
    pub const ALL: [Self; 2] = [Self::German, Self::English];

    /// Name of the language in that language, as offered in the settings.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::German => "Deutsch",
            Self::English => "English",
        }
    }

    /// Value stored in the settings file and passed to the web player script.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::German => "de",
            Self::English => "en",
        }
    }

    const fn index(self) -> u8 {
        match self {
            Self::German => 0,
            Self::English => 1,
        }
    }
}

const SETTING_FILE: &str = "language.txt";

/// Current language as its index; German until [`init`] runs.
#[cfg(not(test))]
static CURRENT: AtomicU8 = AtomicU8::new(0);

// Tests run in parallel threads; each thread has its own language, English by default, so a
// test that switches to German cannot change the texts another test expects.
#[cfg(test)]
thread_local! {
    static CURRENT: AtomicU8 = const { AtomicU8::new(1) };
}

#[cfg(not(test))]
fn load_index() -> u8 {
    CURRENT.load(Ordering::Relaxed)
}

#[cfg(not(test))]
fn store_index(index: u8) {
    CURRENT.store(index, Ordering::Relaxed);
}

#[cfg(test)]
fn load_index() -> u8 {
    CURRENT.with(|current| current.load(Ordering::Relaxed))
}

#[cfg(test)]
fn store_index(index: u8) {
    CURRENT.with(|current| current.store(index, Ordering::Relaxed));
}

/// Switches the calling test thread to `language` without saving anything.
#[cfg(test)]
pub fn use_for_test(language: Language) {
    store_index(language.index());
}

/// The language texts are shown in.
pub fn current() -> Language {
    if load_index() == Language::English.index() {
        Language::English
    } else {
        Language::German
    }
}

/// Script that hands the current language to `webplayer_tracks.js`: as an initialization
/// script it runs before that script, later it also relabels controls already shown.
pub fn webplayer_script() -> String {
    format!(
        "window.__audioLibraryLanguage = \"{0}\"; \
         if (window.__audioLibrarySetLanguage) window.__audioLibrarySetLanguage(\"{0}\");",
        current().code()
    )
}

thread_local! {
    /// Set while [`in_english`] runs on this thread.
    static FOR_LOG: Cell<bool> = const { Cell::new(false) };
}

/// Runs `build` with English texts on the calling thread, for messages that go to the log.
/// The chosen language, file names and other threads are not affected.
pub fn in_english<T>(build: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FOR_LOG.with(|for_log| for_log.set(self.0));
        }
    }
    let _restore = Restore(FOR_LOG.with(|for_log| for_log.replace(true)));
    build()
}

/// `true` while English is chosen or [`in_english`] runs; used by [`tr!`](crate::tr) and
/// [`trf!`](crate::trf).
pub fn is_english() -> bool {
    FOR_LOG.with(Cell::get) || current() == Language::English
}

/// The German or the English text, depending on the current language.
pub fn pick<'a>(german: &'a str, english: &'a str) -> &'a str {
    if is_english() {
        english
    } else {
        german
    }
}

/// Logs a message in English and gives it in the current language for the screen:
/// `logged!(info, Area::Tasks, "{n} Titel", "{n} tracks")` takes the same templates and
/// arguments as [`trf!`](crate::trf). The arguments are evaluated twice.
#[macro_export]
macro_rules! logged {
    ($level:ident, $area:expr, $($text:tt)+) => {{
        $crate::app_log::$level($area, $crate::i18n::in_english(|| $crate::trf!($($text)+)));
        $crate::trf!($($text)+)
    }};
}

/// Text for the current language: `tr!("Deutsch", "English")` gives a `&'static str`.
#[macro_export]
macro_rules! tr {
    ($german:literal, $english:literal $(,)?) => {
        $crate::i18n::pick($german, $english)
    };
}

/// Formatted text for the current language: `trf!("{n} Titel", "{n} tracks")` gives a
/// `String`; arguments after the two templates are passed to both, as with `format!`.
#[macro_export]
macro_rules! trf {
    ($german:literal, $english:literal $(,)?) => {
        if $crate::i18n::is_english() {
            format!($english)
        } else {
            format!($german)
        }
    };
    ($german:literal, $english:literal, $($argument:tt)+) => {
        if $crate::i18n::is_english() {
            format!($english, $($argument)+)
        } else {
            format!($german, $($argument)+)
        }
    };
}

/// Loads the saved language, otherwise takes the Windows display language, and makes it the
/// current one. A broken setting is reported and replaced by the Windows language for this
/// run; the file stays as it is until the user chooses again.
pub fn init() {
    let language = match load() {
        Ok(Some(language)) => {
            app_log::debug(
                Area::App,
                format!("Language from the settings: {}", language.native_name()),
            );
            language
        }
        Ok(None) => {
            let language = system_language();
            app_log::info(
                Area::App,
                format!(
                    "No language set; the system language gives {}",
                    language.native_name()
                ),
            );
            language
        }
        Err(error) => {
            let language = system_language();
            app_log::info(
                Area::App,
                format!(
                    "Stored language not readable ({error}); using {}",
                    language.native_name()
                ),
            );
            language
        }
    };
    store_index(language.index());
}

/// Makes `language` the current one and saves it.
///
/// # Errors
///
/// The setting cannot be written; the language is still changed for this run.
pub fn set(language: Language) -> io::Result<()> {
    store_index(language.index());
    app_log::info(
        Area::App,
        format!("Language switched to {}", language.native_name()),
    );
    save_to(&app_data_dir()?.join(SETTING_FILE), language)
}

fn load() -> io::Result<Option<Language>> {
    load_from(&app_data_dir()?.join(SETTING_FILE))
}

fn load_from(path: &Path) -> io::Result<Option<Language>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Language::ALL
        .into_iter()
        .find(|language| language.code() == text.trim())
        .map(Some)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                crate::trf!("unbekannter Wert „{}“", "unknown value “{}”", text.trim()),
            )
        })
}

fn save_to(path: &Path, language: Language) -> io::Result<()> {
    atomic_write(path, language.code().as_bytes())
}

/// Primary language of a Windows language identifier (`PRIMARYLANGID` in winnt.h: the low
/// ten bits); `LANG_GERMAN` is 0x07 there.
#[cfg(target_os = "windows")]
fn from_langid(langid: u16) -> Language {
    const LANG_GERMAN: u16 = 0x07;
    if langid & 0x3ff == LANG_GERMAN {
        Language::German
    } else {
        Language::English
    }
}

/// The Windows display language of the current user (`GetUserDefaultUILanguage`).
#[cfg(target_os = "windows")]
fn system_language() -> Language {
    #[allow(unsafe_code)]
    // SAFETY: The function takes no arguments and only returns a language identifier.
    let langid = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    let language = from_langid(langid);
    app_log::debug(
        Area::App,
        format!("Windows display language: LANGID {langid:#06x}"),
    );
    language
}

/// Language of a BCP 47 language tag as macOS reports it (`de-DE`, `de`, `en-US`): German if
/// the primary subtag is `de`, otherwise English.
#[cfg(target_os = "macos")]
fn from_language_tag(tag: &str) -> Language {
    let primary = tag.split(['-', '_']).next().unwrap_or_default();
    if primary.eq_ignore_ascii_case("de") {
        Language::German
    } else {
        Language::English
    }
}

/// The first of the user's preferred languages (`NSLocale.preferredLanguages`), which is the
/// language macOS shows its own interface in; English if the list is empty.
#[cfg(target_os = "macos")]
fn system_language() -> Language {
    let languages = objc2_foundation::NSLocale::preferredLanguages();
    let Some(first) = languages.firstObject() else {
        app_log::info(
            Area::App,
            "macOS reports no preferred language; using English",
        );
        return Language::English;
    };
    let tag = first.to_string();
    let language = from_language_tag(&tag);
    app_log::debug(Area::App, format!("macOS preferred language: {tag}"));
    language
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn german_language_ids_give_german() {
        // de-DE 0x0407, de-CH 0x0807, de-AT 0x0c07 (Microsoft, "Language Identifier Constants
        // and Strings"); en-US 0x0409, fr-FR 0x040c.
        for id in [0x0407, 0x0807, 0x0c07] {
            assert_eq!(from_langid(id), Language::German, "{id:#06x}");
        }
        for id in [0x0409, 0x040c, 0x0000] {
            assert_eq!(from_langid(id), Language::English, "{id:#06x}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn german_language_tags_give_german() {
        for tag in ["de", "de-DE", "de-CH", "de-AT", "DE-de", "de_DE"] {
            assert_eq!(from_language_tag(tag), Language::German, "{tag}");
        }
        for tag in ["en", "en-US", "en-DE", "fr-FR", "dsb", "", "-de"] {
            assert_eq!(from_language_tag(tag), Language::English, "{tag}");
        }
    }

    #[test]
    fn texts_follow_the_language_of_the_thread() {
        assert_eq!(crate::tr!("Titel", "Track"), "Track");
        use_for_test(Language::German);
        assert_eq!(crate::tr!("Titel", "Track"), "Titel");
        use_for_test(Language::English);
        let count = 3;
        assert_eq!(crate::tr!("Titel", "Track"), "Track");
        assert_eq!(crate::trf!("{count} Titel", "{count} tracks"), "3 tracks");
        use_for_test(Language::German);
        assert_eq!(crate::trf!("{} Titel", "{} tracks", count + 1), "4 Titel");
    }

    #[test]
    fn texts_for_the_log_are_english_and_the_screen_keeps_its_language() {
        use_for_test(Language::German);
        let count = 2;
        let logged = in_english(|| crate::trf!("{count} Titel", "{count} tracks"));
        assert_eq!(logged, "2 tracks");
        assert_eq!(in_english(|| crate::tr!("Titel", "Track")), "Track");
        assert_eq!(current(), Language::German);
        assert_eq!(crate::tr!("Titel", "Track"), "Titel");
        // Nested and repeated use restores the state of the thread each time.
        in_english(|| in_english(|| ()));
        assert!(!is_english());
        let shown = crate::logged!(debug, Area::App, "{count} Titel", "{count} tracks");
        assert_eq!(shown, "2 Titel");
        assert!(!is_english());
    }

    #[test]
    fn setting_is_saved_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTING_FILE);
        assert_eq!(load_from(&path).unwrap(), None);
        save_to(&path, Language::English).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(Language::English));
        save_to(&path, Language::German).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(Language::German));
        std::fs::write(&path, b"fr").unwrap();
        assert!(load_from(&path).is_err());
    }
}
