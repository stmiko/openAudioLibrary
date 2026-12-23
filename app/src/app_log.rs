//! Application log with timestamps, levels and areas.
//!
//! Messages can occur in any thread and run through a channel to the interface that collects
//! them in the [`Logbook`]. After [`open_file`], a separate thread also writes it into a
//! file (see [`crate::log_file`]); messages from before the first file are added. Time
//! stamps are UTC and are only converted into local time when displayed.
//!
//! Access data, cookies, addresses with parameters, profile paths and audio content do not
//! belong in messages.

#![allow(
    unsafe_code,
    reason = "Windows time zone conversion for local timestamps"
)]

use std::collections::VecDeque;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum number of kept messages; older ones are excluded.
pub const CAPACITY: usize = 5000;

/// Level of a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Processes and errors relevant to users.
    Info,
    /// As `Info`, but highlighted, e.g. a gap in the ongoing recording. The INFO filter
    /// hides them.
    Warn,
    /// Details of troubleshooting.
    Debug,
}

impl Level {
    /// Short name for display and copy.
    pub fn label(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Debug => "DEBUG",
        }
    }
}

/// Area of the app where a message comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// Start, settings and operation.
    App,
    /// Embedded web player and profiles.
    Webplayer,
    /// Track detection and track boundaries.
    Recognition,
    /// List of tasks.
    Tasks,
    /// Recording.
    Recording,
    /// Output folder, format and conversion.
    Output,
    /// History.
    History,
}

impl Area {
    /// All areas in display order.
    pub const ALL: [Area; 7] = [
        Area::App,
        Area::Webplayer,
        Area::Recognition,
        Area::Tasks,
        Area::Recording,
        Area::Output,
        Area::History,
    ];

    /// Name in the log lines; always English like the log.
    pub fn label(self) -> &'static str {
        match self {
            Area::App => "App",
            Area::Webplayer => "Web player",
            Area::Recognition => "Recognition",
            Area::Tasks => "Tasks",
            Area::Recording => "Recording",
            Area::Output => "Output",
            Area::History => "History",
        }
    }

    /// Name in the area filter of the log window, in the interface language.
    pub fn screen_label(self) -> &'static str {
        match self {
            Area::App => "App",
            Area::Webplayer => crate::tr!("Webplayer", "Web player"),
            Area::Recognition => crate::tr!("Erkennung", "Recognition"),
            Area::Tasks => crate::tr!("Aufgaben", "Tasks"),
            Area::Recording => crate::tr!("Aufnahme", "Recording"),
            Area::Output => crate::tr!("Ausgabe", "Output"),
            Area::History => crate::tr!("Verlauf", "History"),
        }
    }
}

/// One message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Milliseconds since 1970-01-01 UTC.
    pub utc_ms: u64,
    /// Stage.
    pub level: Level,
    /// Area.
    pub area: Area,
    /// Text of the message.
    pub text: String,
}

/// Aim of the messages: channel to the surface and call that awakens them.
struct Sink {
    sender: Sender<Entry>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Locks the target. A panic in another thread does not leave a half state here, because
/// only whole values are used; the log therefore continues after a poisoning.
fn sink() -> MutexGuard<'static, Option<Sink>> {
    SINK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Path of the messages to the log file.
enum FileTarget {
    /// No file yet: messages waiting, maximum [`CAPACITY`].
    Pending(VecDeque<Entry>),
    /// The write thread with this number accepts messages.
    Writing(SyncSender<Entry>, u64),
    /// Writing has failed; until the next file, nothing goes into a file.
    Off,
}

static FILE: Mutex<FileTarget> = Mutex::new(FileTarget::Pending(VecDeque::new()));

/// Number of the last started file; a write thread turns off the file path only as long as
/// it is still the current one.
static FILE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Messages that did not enter the file due to a full queue.
static FILE_DROPPED: AtomicU64 = AtomicU64::new(0);

/// Blocks the file path; as with [`sink`], only whole values are used.
fn file_target() -> MutexGuard<'static, FileTarget> {
    FILE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Write the log to a new file in `dir`. A maximum of five log files are retained there. If
/// a file is already running, it is completed: Your write thread writes everything already
/// handed over and ends. For the first file, the messages waiting until then come first.
///
/// # Errors
///
/// Folders or files cannot be created, or the write thread does not start. The previous file
/// path then remains unchanged.
pub fn open_file(dir: &Path) -> io::Result<PathBuf> {
    let mut target = file_target();
    let opened = crate::log_file::open(dir, &file_stamp(now_ms()))?;
    let (sender, receiver) = mpsc::sync_channel(CAPACITY);
    let generation = FILE_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    // Copy instead of extraction: If the thread does not start, the messages continue to
    // wait for the next file.
    let backlog: Vec<Entry> = match &*target {
        FileTarget::Pending(pending) => pending.iter().cloned().collect(),
        _ => Vec::new(),
    };
    let file = BufWriter::new(opened.file);
    let started = std::thread::Builder::new()
        .name("app-log-file".into())
        .spawn(move || write_file(file, &backlog, &receiver, generation));
    if let Err(error) = started {
        return Err(io::Error::new(
            error.kind(),
            crate::trf!(
                "Schreibthread für {} nicht gestartet: {error}",
                "Writing thread for {} not started: {error}",
                opened.path.display()
            ),
        ));
    }
    // The old transmitter falls away here; his thread empties the queue and ends.
    *target = FileTarget::Writing(sender, generation);
    // Only after reporting release, `record` blocks the same Mutex.
    drop(target);
    info(Area::App, format!("Log file: {}", opened.path.display()));
    for old in &opened.removed {
        debug(
            Area::App,
            format!("Older log file removed: {}", old.display()),
        );
    }
    for (old, error) in &opened.failed {
        info(
            Area::App,
            format!("Older log file not removed ({}): {error}", old.display()),
        );
    }
    Ok(opened.path)
}

/// Write thread: one line per message, an `flush` after each push, so that as little as
/// possible is missing after the app crashes.
fn write_file(
    mut out: BufWriter<std::fs::File>,
    backlog: &[Entry],
    receiver: &Receiver<Entry>,
    generation: u64,
) {
    let mut written = || -> io::Result<()> {
        for entry in backlog {
            writeln!(out, "{}", line(entry, local_date_time))?;
        }
        out.flush()?;
        while let Ok(first) = receiver.recv() {
            for entry in std::iter::once(first).chain(receiver.try_iter()) {
                writeln!(out, "{}", line(&entry, local_date_time))?;
            }
            let dropped = FILE_DROPPED.swap(0, Ordering::Relaxed);
            if dropped > 0 {
                writeln!(
                    out,
                    "{dropped} messages are missing here, the queue was full."
                )?;
            }
            out.flush()?;
        }
        Ok(())
    };
    if let Err(error) = written() {
        let mut target = file_target();
        if matches!(&*target, FileTarget::Writing(_, current) if *current == generation) {
            *target = FileTarget::Off;
        }
        drop(target);
        send_to_ui(Entry {
            utc_ms: now_ms(),
            level: Level::Info,
            area: Area::App,
            text: format!("Log file: writing stopped: {error}"),
        });
    }
}

/// Gives a message to the file path without ever waiting.
fn send_to_file(entry: &Entry) {
    let mut target = file_target();
    match &mut *target {
        FileTarget::Pending(queue) => push_bounded(queue, entry.clone()),
        FileTarget::Writing(sender, _) => match sender.try_send(entry.clone()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                FILE_DROPPED.fetch_add(1, Ordering::Relaxed);
            }
            // The write thread has ended and has already logged out.
            Err(TrySendError::Disconnected(_)) => *target = FileTarget::Off,
        },
        FileTarget::Off => {}
    }
}

/// Hangs `entry` and holds the maximum number [`CAPACITY`].
fn push_bounded(queue: &mut VecDeque<Entry>, entry: Entry) {
    if queue.len() >= CAPACITY {
        queue.pop_front();
    }
    queue.push_back(entry);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| {
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Connects the log to a new recipient. After each message, `wake` is called so that the
/// interface picks it up immediately. A previously connected receiver will then no longer
/// receive messages.
pub fn connect(wake: impl Fn() + Send + Sync + 'static) -> Receiver<Entry> {
    let (sender, receiver) = mpsc::channel();
    *sink() = Some(Sink {
        sender,
        wake: Arc::new(wake),
    });
    receiver
}

/// Reporting of level INFO.
pub fn info(area: Area, text: impl Into<String>) {
    record(Level::Info, area, text.into());
}

/// Highlighted message of level WARN.
pub fn warn(area: Area, text: impl Into<String>) {
    record(Level::Warn, area, text.into());
}

/// DEBUG level reporting.
pub fn debug(area: Area, text: impl Into<String>) {
    record(Level::Debug, area, text.into());
}

fn record(level: Level, area: Area, text: String) {
    let entry = Entry {
        utc_ms: now_ms(),
        level,
        area,
        text,
    };
    send_to_file(&entry);
    send_to_ui(entry);
}

fn send_to_ui(entry: Entry) {
    // Logging must never block the caller. Drop messages if no receiver is connected, as in
    // tests. Release the lock before sending and waking so the wake callback can log without
    // deadlocking.
    let target = sink()
        .as_ref()
        .map(|sink| (sink.sender.clone(), Arc::clone(&sink.wake)));
    if let Some((sender, wake)) = target {
        if sender.send(entry).is_ok() {
            wake();
        }
    }
}

/// Collected messages together with filters of the display.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each switch is a separate setting of the log window"
)]
pub struct Logbook {
    entries: VecDeque<Entry>,
    receiver: Option<Receiver<Entry>>,
    /// Show messages of the level INFO.
    pub show_info: bool,
    /// Show messages of the DEBUG level.
    pub show_debug: bool,
    /// Show only this area; `None` shows all of them.
    pub area: Option<Area>,
    /// The message follows new messages.
    pub follow: bool,
    /// Time of last operation (egui input time, seconds) as long as `follow` is turned off
    /// by browsing; `None` when it is on or has been turned off by hand.
    pub follow_paused_at: Option<f64>,
    /// The log window is open.
    pub open: bool,
    /// The log window remains above normal windows.
    pub pinned: bool,
}

impl Logbook {
    /// Empty log without receiver.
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

    /// Takes messages from `receiver` in the future.
    pub fn attach(&mut self, receiver: Receiver<Entry>) {
        self.receiver = Some(receiver);
    }

    /// Receive all waiting messages; provide whether new ones were present.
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

    /// Add a message and comply with the maximum number.
    pub fn push(&mut self, entry: Entry) {
        if self.entries.len() >= CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    /// Remove all messages.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of all reports held.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Messages that let the current filters through, latest first.
    pub fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().rev().filter(|entry| {
            let level = match entry.level {
                Level::Info | Level::Warn => self.show_info,
                Level::Debug => self.show_debug,
            };
            level && self.area.is_none_or(|area| area == entry.area)
        })
    }

    /// Visible messages in text, one line per message.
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

/// A line in the form `time  LEVEL  area  text`.
pub fn line(entry: &Entry, clock: impl Fn(u64) -> String) -> String {
    format!(
        "{}  {:<5}  {:<11}  {}",
        clock(entry.utc_ms),
        entry.level.label(),
        entry.area.label(),
        entry.text
    )
}

/// Calendar date and time to milliseconds since 1970 in UTC: (year, month 1–12, day 1–31,
/// hour, minute, second, millisecond).
pub fn utc_parts(utc_ms: u64) -> (u64, u64, u64, u64, u64, u64, u64) {
    let millis = utc_ms % 1000;
    let seconds = utc_ms / 1000;
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    // Conversion of days into a date of the Gregorian calendar over 400-year cycles, the
    // years beginning on the 1st. March.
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

/// Time `HH:MM:SS.mmm` in UTC with addition `UTC`. The log needs the milliseconds to
/// separate closely successive messages.
pub fn utc_clock(utc_ms: u64) -> String {
    let (_, _, _, hour, minute, second, millis) = utc_parts(utc_ms);
    format!("{hour:02}:{minute:02}:{second:02}.{millis:03} UTC")
}

/// Local time to milliseconds since 1970 in UTC, in the same parts as [`utc_parts`]; `None`
/// if the conversion fails.
#[cfg(target_os = "windows")]
fn local_parts(utc_ms: u64) -> Option<(u64, u64, u64, u64, u64, u64, u64)> {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;

    let (year, month, day, hour, minute, second, millis) = utc_parts(utc_ms);
    let field = |value: u64| u16::try_from(value).ok();
    let universal = SYSTEMTIME {
        wYear: field(year)?,
        wMonth: field(month)?,
        wDayOfWeek: 0,
        wDay: field(day)?,
        wHour: field(hour)?,
        wMinute: field(minute)?,
        wSecond: field(second)?,
        wMilliseconds: field(millis)?,
    };
    let mut local = SYSTEMTIME::default();
    // SAFETY: Both pointers point to valid, local structures; `None` selects the current
    // time zone of the system.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const universal, &raw mut local) }.ok()?;
    Some((
        u64::from(local.wYear),
        u64::from(local.wMonth),
        u64::from(local.wDay),
        u64::from(local.wHour),
        u64::from(local.wMinute),
        u64::from(local.wSecond),
        u64::from(local.wMilliseconds),
    ))
}

/// Local time from the system's time zone rules (`localtime_r` through
/// [`crate::output_folder::local_time`]).
#[cfg(target_os = "macos")]
fn local_parts(utc_ms: u64) -> Option<(u64, u64, u64, u64, u64, u64, u64)> {
    let local = crate::output_folder::local_time(utc_ms / 1000).ok()?;
    Some((
        u64::from(local.year),
        u64::from(local.month),
        u64::from(local.day),
        u64::from(local.hour),
        u64::from(local.minute),
        u64::from(local.second),
        utc_ms % 1000,
    ))
}

/// Time `HH:MM:SS.mmm` in the time zone of the system. If the conversion fails, the UTC time
/// with addition is displayed.
pub fn local_clock(utc_ms: u64) -> String {
    match local_parts(utc_ms) {
        Some((_, _, _, hour, minute, second, millis)) => {
            format!("{hour:02}:{minute:02}:{second:02}.{millis:03}")
        }
        None => utc_clock(utc_ms),
    }
}

/// Date and time `DD-MM-YYYY HH:MM:SS.mmm` in local time for the log file; excluding local
/// time in UTC with addition `UTC`.
pub fn local_date_time(utc_ms: u64) -> String {
    let (parts, zone) = match local_parts(utc_ms) {
        Some(parts) => (parts, ""),
        None => (utc_parts(utc_ms), " UTC"),
    };
    let (year, month, day, hour, minute, second, millis) = parts;
    format!("{day:02}-{month:02}-{year:04} {hour:02}:{minute:02}:{second:02}.{millis:03}{zone}")
}

/// Time share of the filename, `DD-MM-YYYY HH-MM-SS` in local time, otherwise UTC.
fn file_stamp(utc_ms: u64) -> String {
    let (year, month, day, hour, minute, second, _) =
        local_parts(utc_ms).unwrap_or_else(|| utc_parts(utc_ms));
    format!("{day:02}-{month:02}-{year:04} {hour:02}-{minute:02}-{second:02}")
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Test signals and measurements with value ranges fixed in the tests; helpers stay next to their use"
)]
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
        book.push(entry(4, Level::Warn, Area::Recording, "d"));
        let texts = |book: &Logbook| book.visible().map(|e| e.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&book), ["d", "c", "b", "a"]);
        book.show_debug = false;
        assert_eq!(texts(&book), ["d", "a"]);
        book.show_debug = true;
        book.show_info = false;
        assert_eq!(texts(&book), ["c", "b"]);
        book.area = Some(Area::Webplayer);
        assert_eq!(texts(&book), ["c"]);
        book.show_debug = false;
        assert_eq!(texts(&book), Vec::<String>::new());
    }

    #[test]
    fn visible_text_has_one_aligned_line_per_entry() {
        let mut book = Logbook::new();
        book.push(entry(
            1_798_720_496_789,
            Level::Info,
            Area::Tasks,
            "Track saved",
        ));
        book.push(entry(
            1_798_720_497_000,
            Level::Debug,
            Area::Recognition,
            "Start",
        ));
        assert_eq!(
            book.visible_text(utc_clock),
            "12:34:57.000 UTC  DEBUG  Recognition  Start\n\
             12:34:56.789 UTC  INFO   Tasks        Track saved"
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
            .send(entry(5, Level::Info, Area::Output, "one"))
            .unwrap();
        sender
            .send(entry(6, Level::Debug, Area::Output, "two"))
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
        info(Area::App, "LogTest INFO");
        debug(Area::History, "LogTest DEBUG");
        warn(Area::Recording, "LogTest WARN");
        // Other tests run in parallel and can also send messages.
        let ours: Vec<Entry> = receiver
            .try_iter()
            .filter(|entry| entry.text.starts_with("LogTest"))
            .collect();
        assert_eq!(ours.len(), 3);
        assert_eq!(ours[2].level, Level::Warn);
        assert!(line(&ours[2], utc_clock).contains("  WARN   Recording"));
        assert_eq!(ours[0].level, Level::Info);
        assert_eq!(ours[0].area, Area::App);
        assert_eq!(ours[1].level, Level::Debug);
        assert_eq!(ours[1].area, Area::History);
        assert!(ours.iter().all(|entry| entry.utc_ms >= before));
        // Every message that arrives awakens the surface.
        assert!(wakes.load(Ordering::Relaxed) >= 2);
    }

    #[test]
    fn file_lines_carry_date_and_names_parse_back() {
        let text = local_date_time(1_798_720_496_789);
        let (date, rest) = text.split_once(' ').unwrap();
        assert_eq!(date.len(), 10, "{text}");
        assert_eq!(&date[2..3], "-");
        assert_eq!(&date[5..6], "-");
        assert!(rest.starts_with(&local_clock(1_798_720_496_789).replace(" UTC", "")));
        let stamp = file_stamp(1_798_720_496_789);
        assert_eq!(stamp.len(), 19, "{stamp}");
        assert!(stamp.starts_with(date), "{stamp} / {date}");
    }

    /// Changes the global file path. The files are below `target`, the rotation holds there
    /// per folder a maximum of five.
    #[test]
    fn switching_the_folder_closes_the_old_file_and_continues_in_the_new() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-logs");
        let (first_dir, second_dir) = (base.join("first"), base.join("second"));
        let first = open_file(&first_dir).unwrap();
        info(Area::App, "SwitchTest before the switch");
        let second = open_file(&second_dir).unwrap();
        info(Area::App, "SwitchTest after the switch");
        assert_eq!(first.parent(), Some(first_dir.as_path()));
        assert_eq!(second.parent(), Some(second_dir.as_path()));
        let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !read(&second).contains("SwitchTest after the switch")
            || !read(&first).contains("SwitchTest before the switch")
        {
            assert!(std::time::Instant::now() < deadline, "files incomplete");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let (old, new) = (read(&first), read(&second));
        assert!(!old.contains("SwitchTest after the switch"), "{old}");
        assert!(!new.contains("SwitchTest before the switch"), "{new}");
        assert!(
            new.contains(&format!("Log file: {}", second.display())),
            "{new}"
        );
    }

    #[test]
    fn pending_file_messages_are_bounded() {
        let mut queue = VecDeque::new();
        for index in 0..CAPACITY as u64 + 2 {
            push_bounded(&mut queue, entry(index, Level::Debug, Area::App, "x"));
        }
        assert_eq!(queue.len(), CAPACITY);
        assert_eq!(queue.front().map(|e| e.utc_ms), Some(2));
    }

    #[test]
    fn writer_puts_backlog_first_and_one_line_per_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Test.log");
        let file = std::fs::File::create(&path).unwrap();
        let (sender, receiver) = mpsc::sync_channel(4);
        let backlog = vec![entry(1_798_720_496_000, Level::Info, Area::App, "before")];
        let writer =
            std::thread::spawn(move || write_file(BufWriter::new(file), &backlog, &receiver, 0));
        sender
            .send(entry(
                1_798_720_497_000,
                Level::Debug,
                Area::Recording,
                "after",
            ))
            .unwrap();
        drop(sender);
        writer.join().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with("INFO   App          before"), "{text}");
        assert!(lines[1].ends_with("DEBUG  Recording    after"), "{text}");
        assert!(
            lines[0].starts_with(&local_date_time(1_798_720_496_000)),
            "{text}"
        );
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
