//! Language of the user interface: German or English.
//!
//! The chosen language is the only source for every text on screen and for the names of new
//! files the app creates. It is read through [`current`] and changed only through [`set`],
//! which also saves it. Without a saved choice the Windows display language decides: German
//! if its primary language is German, English otherwise.
//!
//! The log keeps German texts for messages that are only written there; a message that is
//! shown on screen is logged in the language it was shown in.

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

    /// Value stored in the settings file.
    const fn code(self) -> &'static str {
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

// Tests run in parallel threads; each thread has its own language, German by default, so a
// test that switches to English cannot change the texts another test expects.
#[cfg(test)]
thread_local! {
    static CURRENT: AtomicU8 = const { AtomicU8::new(0) };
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

/// `true` while English is chosen; used by [`tr!`](crate::tr) and [`trf!`](crate::trf).
pub fn is_english() -> bool {
    current() == Language::English
}

/// The German or the English text, depending on the current language.
pub fn pick<'a>(german: &'a str, english: &'a str) -> &'a str {
    match current() {
        Language::German => german,
        Language::English => english,
    }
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
                format!("Sprache aus den Einstellungen: {}", language.native_name()),
            );
            language
        }
        Ok(None) => {
            let language = windows_language();
            app_log::info(
                Area::App,
                format!(
                    "Keine Sprache eingestellt; Windows-Anzeigesprache ergibt {}",
                    language.native_name()
                ),
            );
            language
        }
        Err(error) => {
            let language = windows_language();
            app_log::info(
                Area::App,
                format!(
                    "Gespeicherte Sprache nicht lesbar ({error}); verwendet wird {}",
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
        format!("Sprache umgestellt auf {}", language.native_name()),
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
                format!("unbekannter Wert „{}“", text.trim()),
            )
        })
}

fn save_to(path: &Path, language: Language) -> io::Result<()> {
    atomic_write(path, language.code().as_bytes())
}

/// Primary language of a Windows language identifier (`PRIMARYLANGID` in winnt.h: the low
/// ten bits); `LANG_GERMAN` is 0x07 there.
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
fn windows_language() -> Language {
    #[allow(unsafe_code)]
    // SAFETY: The function takes no arguments and only returns a language identifier.
    let langid = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    let language = from_langid(langid);
    app_log::debug(
        Area::App,
        format!("Windows-Anzeigesprache: LANGID {langid:#06x}"),
    );
    language
}

#[cfg(not(target_os = "windows"))]
fn windows_language() -> Language {
    Language::English
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn texts_follow_the_language_of_the_thread() {
        assert_eq!(crate::tr!("Titel", "Track"), "Titel");
        use_for_test(Language::English);
        let count = 3;
        assert_eq!(crate::tr!("Titel", "Track"), "Track");
        assert_eq!(crate::trf!("{count} Titel", "{count} tracks"), "3 tracks");
        use_for_test(Language::German);
        assert_eq!(crate::trf!("{} Titel", "{} tracks", count + 1), "4 Titel");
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
