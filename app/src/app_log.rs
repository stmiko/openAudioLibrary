//! Protokoll der App: Meldungen mit Zeitstempel, Stufe und Bereich.
//!
//! Meldungen können in jedem Thread entstehen und laufen über einen Kanal zur
//! Oberfläche, die sie im [`Logbook`] sammelt. Gespeichert wird nur im
//! Arbeitsspeicher. Zeitstempel sind UTC und werden erst bei der Anzeige in
//! Ortszeit umgerechnet.
//!
//! Zugangsdaten, Cookies, Adressen mit Parametern, Profilpfade und
//! Audioinhalte gehören nicht in Meldungen.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Höchstzahl gehaltener Meldungen; ältere fallen heraus.
pub const CAPACITY: usize = 5000;

/// Stufe einer Meldung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Für Benutzer relevante Vorgänge und Fehler.
    Info,
    /// Einzelheiten zur Fehlersuche.
    Debug,
}

impl Level {
    /// Kurzbezeichnung für Anzeige und Kopie.
    pub fn label(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
        }
    }
}

/// Bereich der App, aus dem eine Meldung stammt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// Start, Einstellungen und Bedienung.
    App,
    /// Eingebetteter Webplayer und Profile.
    Webplayer,
    /// Titelerkennung und Titelgrenzen.
    Recognition,
    /// Aufgabenliste.
    Tasks,
    /// Aufnahme.
    Recording,
    /// Ausgabeordner, Format und Konvertierung.
    Output,
    /// Verlauf.
    History,
}

impl Area {
    /// Alle Bereiche in Anzeigereihenfolge.
    pub const ALL: [Area; 7] = [
        Area::App,
        Area::Webplayer,
        Area::Recognition,
        Area::Tasks,
        Area::Recording,
        Area::Output,
        Area::History,
    ];

    /// Bezeichnung für Anzeige und Kopie.
    pub fn label(self) -> &'static str {
        match self {
            Area::App => "App",
            Area::Webplayer => "Webplayer",
            Area::Recognition => "Erkennung",
            Area::Tasks => "Aufgaben",
            Area::Recording => "Aufnahme",
            Area::Output => "Ausgabe",
            Area::History => "Verlauf",
        }
    }
}

/// Eine Meldung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Millisekunden seit 1970-01-01 UTC.
    pub utc_ms: u64,
    /// Stufe.
    pub level: Level,
    /// Bereich.
    pub area: Area,
    /// Text der Meldung.
    pub text: String,
}

/// Ziel der Meldungen: Kanal zur Oberfläche und Aufruf, der sie weckt.
struct Sink {
    sender: Sender<Entry>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Verbindet das Protokoll mit einem neuen Empfänger. Nach jeder Meldung wird
/// `wake` aufgerufen, damit die Oberfläche sie sofort abholt. Ein vorher
/// verbundener Empfänger erhält danach keine Meldungen mehr.
pub fn connect(wake: impl Fn() + Send + Sync + 'static) -> Receiver<Entry> {
    let (sender, receiver) = mpsc::channel();
    if let Ok(mut sink) = SINK.lock() {
        *sink = Some(Sink {
            sender,
            wake: Arc::new(wake),
        });
    }
    receiver
}

/// Meldung der Stufe INFO.
pub fn info(area: Area, text: impl Into<String>) {
    record(Level::Info, area, text.into());
}

/// Meldung der Stufe DEBUG.
pub fn debug(area: Area, text: impl Into<String>) {
    record(Level::Debug, area, text.into());
}

fn record(level: Level, area: Area, text: String) {
    let utc_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| {
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        });
    let entry = Entry {
        utc_ms,
        level,
        area,
        text,
    };
    // Ohne verbundenen Empfänger, etwa in Tests, geht die Meldung verloren;
    // das Protokoll darf den eigentlichen Ablauf nie aufhalten.
    // Senden und Wecken erst nach dem Freigeben der Sperre, damit eine
    // Meldung aus dem Weckaufruf heraus nicht hängen bleibt.
    let target = SINK.lock().ok().and_then(|sink| {
        sink.as_ref()
            .map(|sink| (sink.sender.clone(), Arc::clone(&sink.wake)))
    });
    if let Some((sender, wake)) = target {
        if sender.send(entry).is_ok() {
            wake();
        }
    }
}

/// Gesammelte Meldungen samt Filter der Anzeige.
pub struct Logbook {
    entries: VecDeque<Entry>,
    receiver: Option<Receiver<Entry>>,
    /// Meldungen der Stufe INFO anzeigen.
    pub show_info: bool,
    /// Meldungen der Stufe DEBUG anzeigen.
    pub show_debug: bool,
    /// Nur diesen Bereich anzeigen; `None` zeigt alle.
    pub area: Option<Area>,
    /// Anzeige folgt neuen Meldungen.
    pub follow: bool,
    /// Zeit der letzten Bedienung (egui-Eingabezeit, Sekunden), solange
    /// `follow` durch Blättern ausgeschaltet ist; `None`, wenn es an ist
    /// oder von Hand ausgeschaltet wurde.
    pub follow_paused_at: Option<f64>,
    /// Protokollfenster ist geöffnet.
    pub open: bool,
    /// Das Protokollfenster bleibt über normalen Fenstern.
    pub pinned: bool,
}

impl Logbook {
    /// Leeres Protokoll ohne Empfänger.
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            receiver: None,
            show_info: true,
            show_debug: true,
            area: None,
            follow: true,
            follow_paused_at: None,
            open: false,
            pinned: false,
        }
    }

    /// Übernimmt Meldungen künftig aus `receiver`.
    pub fn attach(&mut self, receiver: Receiver<Entry>) {
        self.receiver = Some(receiver);
    }

    /// Holt alle wartenden Meldungen ab; liefert, ob neue dabei waren.
    pub fn pull(&mut self) -> bool {
        let mut received = Vec::new();
        if let Some(receiver) = &self.receiver {
            received.extend(receiver.try_iter());
        }
        let any = !received.is_empty();
        for entry in received {
            self.push(entry);
        }
        any
    }

    /// Fügt eine Meldung an und hält die Höchstzahl ein.
    pub fn push(&mut self, entry: Entry) {
        if self.entries.len() >= CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    /// Entfernt alle Meldungen.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Anzahl aller gehaltenen Meldungen.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Meldungen, die die aktuellen Filter durchlassen, neueste zuerst.
    pub fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().rev().filter(|entry| {
            let level = match entry.level {
                Level::Info => self.show_info,
                Level::Debug => self.show_debug,
            };
            level && self.area.is_none_or(|area| area == entry.area)
        })
    }

    /// Sichtbare Meldungen als Text, eine Zeile je Meldung.
    pub fn visible_text(&self, clock: impl Fn(u64) -> String) -> String {
        self.visible()
            .map(|entry| line(entry, &clock))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Default for Logbook {
    fn default() -> Self {
        Self::new()
    }
}

/// Eine Zeile in der Form `Zeit  STUFE  Bereich  Text`.
pub fn line(entry: &Entry, clock: impl Fn(u64) -> String) -> String {
    format!(
        "{}  {:<5}  {:<9}  {}",
        clock(entry.utc_ms),
        entry.level.label(),
        entry.area.label(),
        entry.text
    )
}

/// Kalenderdatum und Uhrzeit zu Millisekunden seit 1970 in UTC:
/// (Jahr, Monat 1–12, Tag 1–31, Stunde, Minute, Sekunde, Millisekunde).
pub fn utc_parts(utc_ms: u64) -> (u64, u64, u64, u64, u64, u64, u64) {
    let millis = utc_ms % 1000;
    let seconds = utc_ms / 1000;
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    // Umrechnung von Tagen in ein Datum des gregorianischen Kalenders
    // über 400-Jahres-Zyklen, die Jahre beginnen dabei am 1. März.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (
        year,
        month,
        day,
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        millis,
    )
}

/// Uhrzeit `HH:MM:SS.mmm` in UTC mit Zusatz `UTC`. Das Protokoll braucht
/// die Millisekunden, um dicht aufeinander folgende Meldungen zu trennen.
pub fn utc_clock(utc_ms: u64) -> String {
    let (_, _, _, hour, minute, second, millis) = utc_parts(utc_ms);
    format!("{hour:02}:{minute:02}:{second:02}.{millis:03} UTC")
}

/// Uhrzeit `HH:MM:SS.mmm` in der Zeitzone des Systems. Scheitert die
/// Umrechnung, wird die UTC-Zeit mit Zusatz angezeigt.
#[cfg(target_os = "windows")]
pub fn local_clock(utc_ms: u64) -> String {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;

    let (year, month, day, hour, minute, second, millis) = utc_parts(utc_ms);
    let field = |value: u64| u16::try_from(value).ok();
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second), Some(millis)) = (
        field(year),
        field(month),
        field(day),
        field(hour),
        field(minute),
        field(second),
        field(millis),
    ) else {
        return utc_clock(utc_ms);
    };
    let universal = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDayOfWeek: 0,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        wSecond: second,
        wMilliseconds: millis,
    };
    let mut local = SYSTEMTIME::default();
    // SAFETY: Beide Zeiger zeigen auf gültige, lokale Strukturen; `None`
    // wählt die aktuelle Zeitzone des Systems.
    let converted =
        unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const universal, &raw mut local) };
    if converted.is_err() {
        return utc_clock(utc_ms);
    }
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        local.wHour, local.wMinute, local.wSecond, local.wMilliseconds
    )
}

/// Ohne Windows-Zeitzonenumrechnung wird UTC angezeigt.
#[cfg(not(target_os = "windows"))]
pub fn local_clock(utc_ms: u64) -> String {
    utc_clock(utc_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn entry(utc_ms: u64, level: Level, area: Area, text: &str) -> Entry {
        Entry {
            utc_ms,
            level,
            area,
            text: text.into(),
        }
    }

    #[test]
    fn utc_parts_match_known_dates() {
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, 0, 0));
        // 29-02-2024 23:59:59 UTC
        assert_eq!(utc_parts(1_709_251_199_999), (2024, 2, 29, 23, 59, 59, 999));
        // 01-03-2024 00:00:00 UTC
        assert_eq!(utc_parts(1_709_251_200_000), (2024, 3, 1, 0, 0, 0, 0));
        // 31-12-2026 12:34:56 UTC
        assert_eq!(
            utc_parts(1_798_720_496_789),
            (2026, 12, 31, 12, 34, 56, 789)
        );
        assert_eq!(utc_clock(1_798_720_496_789), "12:34:56.789 UTC");
    }

    #[test]
    fn capacity_drops_oldest_entries() {
        let mut book = Logbook::new();
        for index in 0..CAPACITY as u64 + 3 {
            book.push(entry(index, Level::Info, Area::App, "x"));
        }
        assert_eq!(book.len(), CAPACITY);
        assert_eq!(
            book.visible().next().map(|e| e.utc_ms),
            Some(CAPACITY as u64 + 2)
        );
        assert_eq!(book.visible().last().map(|e| e.utc_ms), Some(3));
        book.clear();
        assert_eq!(book.len(), 0);
        assert_eq!(book.visible().count(), 0);
    }

    #[test]
    fn filters_by_level_and_area() {
        let mut book = Logbook::new();
        book.push(entry(1, Level::Info, Area::Recording, "a"));
        book.push(entry(2, Level::Debug, Area::Recording, "b"));
        book.push(entry(3, Level::Debug, Area::Webplayer, "c"));
        let texts = |book: &Logbook| book.visible().map(|e| e.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&book), ["c", "b", "a"]);
        book.show_debug = false;
        assert_eq!(texts(&book), ["a"]);
        book.show_debug = true;
        book.show_info = false;
        assert_eq!(texts(&book), ["c", "b"]);
        book.area = Some(Area::Webplayer);
        assert_eq!(texts(&book), ["c"]);
        book.show_debug = false;
        assert!(texts(&book).is_empty());
    }

    #[test]
    fn visible_text_has_one_aligned_line_per_entry() {
        let mut book = Logbook::new();
        book.push(entry(
            1_798_720_496_789,
            Level::Info,
            Area::Tasks,
            "Titel gespeichert",
        ));
        book.push(entry(
            1_798_720_497_000,
            Level::Debug,
            Area::Recognition,
            "Start",
        ));
        assert_eq!(
            book.visible_text(utc_clock),
            "12:34:57.000 UTC  DEBUG  Erkennung  Start\n\
             12:34:56.789 UTC  INFO   Aufgaben   Titel gespeichert"
        );
        assert_eq!(Logbook::new().visible_text(utc_clock), "");
    }

    #[test]
    fn pull_takes_waiting_entries_from_the_channel() {
        let mut book = Logbook::new();
        assert!(!book.pull());
        let (sender, receiver) = mpsc::channel();
        book.attach(receiver);
        assert!(!book.pull());
        sender
            .send(entry(5, Level::Info, Area::Output, "eins"))
            .unwrap();
        sender
            .send(entry(6, Level::Debug, Area::Output, "zwei"))
            .unwrap();
        assert!(book.pull());
        assert_eq!(book.len(), 2);
        drop(sender);
        assert!(!book.pull());
    }

    #[test]
    fn connected_receiver_gets_messages_with_current_time() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let receiver = connect(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        info(Area::App, "Protokolltest INFO");
        debug(Area::History, "Protokolltest DEBUG");
        // Andere Tests laufen parallel und können ebenfalls Meldungen senden.
        let ours: Vec<Entry> = receiver
            .try_iter()
            .filter(|entry| entry.text.starts_with("Protokolltest"))
            .collect();
        assert_eq!(ours.len(), 2);
        assert_eq!(ours[0].level, Level::Info);
        assert_eq!(ours[0].area, Area::App);
        assert_eq!(ours[1].level, Level::Debug);
        assert_eq!(ours[1].area, Area::History);
        assert!(ours.iter().all(|entry| entry.utc_ms >= before));
        // Jede angekommene Meldung weckt die Oberfläche.
        assert!(wakes.load(Ordering::Relaxed) >= 2);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn local_clock_has_clock_format() {
        let text = local_clock(1_798_720_496_789);
        let clock = text.trim_end_matches(" UTC");
        assert_eq!(clock.len(), 12, "{text}");
        assert!(clock.ends_with(".789"), "{text}");
        assert_eq!(clock.as_bytes().get(2), Some(&b':'));
        assert_eq!(clock.as_bytes().get(5), Some(&b':'));
    }
}
