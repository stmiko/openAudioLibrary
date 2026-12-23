//! openAudioLibrary records audio from its embedded web player's own processes and saves it
//! as WAV or FLAC: on Windows from the `WebView2` process tree, on macOS from the `WebKit`
//! processes that macOS assigns to the app. The app also provides a history, a task list and
//! a conversion page.

#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

// The app records through WASAPI or a Core Audio process tap and embeds WebView2 or
// WKWebView; there is no build for other systems. Modules that depend on Windows have a
// macOS counterpart in `macos/`.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
compile_error!("openAudioLibrary builds for Windows and macOS only");

use eframe::egui;
use std::path::PathBuf;

mod app;
mod app_log;
mod audio_tags;
mod automatic_recording;
mod browse_view;
mod convert;
mod details_view;
mod dropouts;
#[cfg_attr(target_os = "macos", path = "macos/exclusive_webview.rs")]
mod exclusive_webview;
#[cfg_attr(target_os = "macos", path = "macos/file_dialog.rs")]
mod file_dialog;
mod flac;
mod gap_log;
mod gap_repair;
mod history_covers;
mod history_store;
#[cfg_attr(target_os = "macos", path = "macos/https.rs")]
mod https;
mod i18n;
mod keep_awake;
mod level_view;
mod log_file;
#[cfg(target_os = "macos")]
mod macos;
mod numeric;
mod output_folder;
mod output_mute;
mod pcm_file;
mod play_file;
mod playback;
mod power_action;
mod process_capture;
pub mod process_loopback;
mod recording_profile;
mod recording_report;
mod safe_fs;
mod single_instance;
mod tag_editor;
mod take;
mod task_store;
mod tracks;
mod wav_trim;

/// Version of the app. `build.ps1` gives the release build the build number in
/// `OPEN_AUDIO_LIBRARY_VERSION`; otherwise the version from `Cargo.toml` applies. Thus,
/// `Cargo.toml` remains unchanged when built, and Clippy and Tests do not have to
/// retranslate the app after a build.
#[must_use]
pub fn app_version() -> &'static str {
    option_env!("OPEN_AUDIO_LIBRARY_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(15, 19, 25);
const SIDEBAR: egui::Color32 = egui::Color32::from_rgb(22, 27, 35);
const SURFACE: egui::Color32 = egui::Color32::from_rgb(35, 42, 52);
const MUTED: egui::Color32 = egui::Color32::from_rgb(159, 172, 185);
const TASK_PROGRESS: egui::Color32 = egui::Color32::from_rgb(34, 112, 78);
const TASK_DONE: egui::Color32 = egui::Color32::from_rgb(110, 210, 150);
/// rest time in seconds after which a running in the record, which has been switched off by
/// browsing, starts again.
const LOG_FOLLOW_RESUME_SECS: f64 = 10.0;
const ALERT_RED: egui::Color32 = egui::Color32::from_rgb(196, 43, 28);
const RECOGNITION_ON: egui::Color32 = TASK_PROGRESS;
const RECOGNITION_OFF: egui::Color32 = ALERT_RED;
/// Reason for cancellation when the user stops automatic recording.
const USER_ABORT: &str = "Cancelled by user";
/// Reason from `slot_not_ready`, if already a track is recorded.
fn slot_busy() -> &'static str {
    tr!(
        "Eine automatische Aufnahme läuft bereits.",
        "An automatic recording is already running."
    )
}
/// Reason if Windows does not report a default output device.
fn no_audio_output() -> &'static str {
    tr!(
        "Kein Audio-Ausgabegerät vorhanden – Aufnahme nicht möglich.",
        "No audio output device – recording is not possible."
    )
}

/// Orange for references to gaps, in task row and log.
const GAP_COLOR: egui::Color32 = egui::Color32::from_rgb(245, 181, 109);

/// Buttons of a task row: icon from the Windows icon font, name in the tooltip, subtly
/// tinted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskAction {
    /// Quiet blue, so that “receiving” is not confused with the red of “removing”.
    Record,
    /// State “remarked”: The track is recorded; one click pauses.
    Queued,
    /// State “paused”: The track is skipped; one click continues.
    Paused,
    Reset,
    /// discard the current track and record again from the front.
    Restart,
    Remove,
    /// Play the recorded file (history).
    Play,
}

impl TaskAction {
    /// Text color and background. The backgrounds are dark tones close to `SURFACE`, so that
    /// the buttons appear only slightly tinted.
    fn colors(self) -> (egui::Color32, egui::Color32) {
        match self {
            TaskAction::Record | TaskAction::Restart => (
                egui::Color32::from_rgb(150, 190, 235),
                egui::Color32::from_rgb(33, 50, 72),
            ),
            TaskAction::Paused => (GAP_COLOR, egui::Color32::from_rgb(72, 52, 30)),
            TaskAction::Queued | TaskAction::Play => {
                (TASK_DONE, egui::Color32::from_rgb(30, 64, 45))
            }
            TaskAction::Reset => (
                egui::Color32::from_gray(210),
                egui::Color32::from_rgb(45, 52, 62),
            ),
            TaskAction::Remove => (
                egui::Color32::from_rgb(226, 150, 150),
                egui::Color32::from_rgb(68, 38, 41),
            ),
        }
    }

    /// Name in the tooltip and caption if the symbol font is missing.
    fn label(self) -> &'static str {
        match self {
            TaskAction::Record => tr!("Aufnehmen", "Record"),
            TaskAction::Queued => tr!("Vorgemerkt", "Queued"),
            TaskAction::Paused => tr!("Pausiert", "Paused"),
            TaskAction::Play => tr!("Abspielen", "Play"),
            TaskAction::Reset => tr!("Zurücksetzen", "Reset"),
            TaskAction::Restart => tr!("Von vorne aufnehmen", "Record from the start"),
            TaskAction::Remove => tr!("Entfernen", "Remove"),
        }
    }

    /// Sign in the icon font, see [`icon`].
    fn symbol(self) -> &'static str {
        match self {
            TaskAction::Record => icon::RECORD,
            TaskAction::Paused => icon::PAUSE,
            TaskAction::Queued | TaskAction::Play => icon::PLAY,
            TaskAction::Reset => icon::RESET,
            TaskAction::Restart => icon::RESTART,
            TaskAction::Remove => icon::REMOVE,
        }
    }

    /// Button with symbol; without symbol font with the name as text.
    fn button(self, ui: &egui::Ui) -> egui::Button<'static> {
        let (color, fill) = self.colors();
        let icons = ui.data(|data| data.get_temp::<bool>(egui::Id::unique(CAPTION_ICONS)));
        let text = if icons == Some(true) {
            egui::RichText::new(self.symbol())
                .font(egui::FontId::new(
                    15.0,
                    egui::FontFamily::Name(CAPTION_ICONS.into()),
                ))
                .color(color)
        } else {
            egui::RichText::new(self.label()).color(color)
        };
        egui::Button::new(text)
            .fill(fill)
            .min_size(egui::vec2(34.0, 0.0))
    }

    /// Tooltip: name and explanation.
    fn hint(self, detail: &str) -> String {
        format!("{}\n{detail}", self.label())
    }
}

/// Text color of a log line according to its level.
fn log_color(level: app_log::Level) -> egui::Color32 {
    match level {
        app_log::Level::Info => egui::Color32::from_gray(225),
        app_log::Level::Warn => GAP_COLOR,
        app_log::Level::Debug => MUTED,
    }
}

/// Two connected eighth notes; the supplied scriptures have no such sign.
fn paint_note(painter: &egui::Painter, center: egui::Pos2, size: f32, color: egui::Color32) {
    let at = |x: f32, y: f32| center + egui::vec2(x, y) * size;
    let stem = egui::Stroke::new(size * 0.07, color);
    for (x, top, bottom) in [(-0.2, -0.36, 0.3), (0.36, -0.46, 0.2)] {
        painter.circle_filled(at(x - 0.11, bottom), size * 0.14, color);
        painter.line_segment([at(x, top), at(x, bottom)], stem);
    }
    painter.add(egui::Shape::convex_polygon(
        vec![
            at(-0.235, -0.38),
            at(0.395, -0.49),
            at(0.395, -0.33),
            at(-0.235, -0.22),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

/// Edge length of the covers in the history.
const HISTORY_COVER: f32 = 76.0;

/// Edge length of the covers in the recording list, matching the line height.
const TASK_COVER: f32 = 36.0;

/// Cover with round corners, otherwise an empty field with a note.
fn paint_cover(ui: &egui::Ui, rect: egui::Rect, cover: Option<&egui::TextureHandle>) {
    const RADIUS: u8 = 6;
    if let Some(texture) = cover {
        egui::Image::from_texture(texture)
            .corner_radius(RADIUS)
            .paint_at(ui, rect);
    } else {
        ui.painter().rect_filled(rect, RADIUS, BACKGROUND);
        paint_note(
            ui.painter(),
            rect.center(),
            rect.height() * 0.37,
            MUTED.gamma_multiply(0.5),
        );
    }
    ui.painter().rect_stroke(
        rect,
        RADIUS,
        egui::Stroke::new(1.0, CARD_STROKE),
        egui::StrokeKind::Inside,
    );
}

/// Cover image of the track displayed by the signal level indicator.
#[derive(Default)]
struct TakeCover {
    /// Track ID to which `texture` belongs; without ID the track text.
    key: String,
    texture: Option<egui::TextureHandle>,
    /// Next search, as long as there is no picture; the web player only reports it after the
    /// track start.
    next_check: Option<std::time::Instant>,
}

/// Contents of the recording card above the task table.
struct RecordingCard<'a> {
    title: &'a str,
    cover: Option<&'a egui::TextureHandle>,
    /// Artist, album and year; without these details album or playlist of task.
    about: Option<&'a str>,
    /// Position and duration, after the end only the duration.
    time: Option<String>,
    status: String,
    status_color: egui::Color32,
    /// Statement on the condition, such as gaps or an abort.
    hint: Option<String>,
    levels: &'a level_view::Levels,
    view: level_view::View,
}

/// Artist, album and year of a track for the ad, such as "Faithless · Forever Faithless
/// (2005)"; `None` without any indication.
fn track_about(tags: Option<&task_store::TrackTags>) -> Option<String> {
    let tags = tags?;
    about_text(
        tags.artist.as_deref(),
        tags.album.as_deref(),
        tags.year.as_deref(),
    )
}

/// Like [`track_about`], from individual specifications; tasks and history show them the
/// same.
fn about_text(artist: Option<&str>, album: Option<&str>, year: Option<&str>) -> Option<String> {
    fn filled(value: Option<&str>) -> Option<&str> {
        value.map(str::trim).filter(|value| !value.is_empty())
    }
    let year = filled(year);
    let album = match (filled(album), year) {
        (Some(album), Some(year)) => Some(format!("{album} ({year})")),
        (Some(album), None) => Some(album.to_owned()),
        (None, year) => year.map(str::to_owned),
    };
    let parts: Vec<String> = [filled(artist).map(str::to_owned), album]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// As long as it is valid to check whether a file of the history still exists.
const HISTORY_FILE_CHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// Width of the “Duration” column in the task table.
const DURATION_COLUMN: f32 = 52.0;
/// Red dot before the track that is currently being recorded.
const RECORDING_DOT: egui::Color32 = egui::Color32::from_rgb(236, 92, 84);

/// Gaps in the music that the ongoing recording has reported so far.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LiveGaps {
    count: u32,
    frames: u64,
    /// Place the last gap in the track, seconds.
    last_at: f64,
}

/// Note for the task row to the gaps of a recording. `gaps_end` is the end of the last gap
/// as a WAV frame, `trim` the cut-off lead; this results in the location in the track.
fn gap_note(
    gaps: u32,
    gap_frames: u64,
    gaps_end: Option<u64>,
    trim: Option<u64>,
    sample_rate: u32,
) -> String {
    let rate = u64::from(sample_rate.max(1));
    let first = if gaps == 0 {
        tr!(
            "Die Aufnahme meldet eine Störung (Discontinuity)",
            "The recording reports a disturbance (discontinuity)"
        )
        .to_owned()
    } else {
        trf!(
            "Die Rohaufnahme hat {gaps} {} mit zusammen {} ms Stille",
            "The raw recording has {gaps} {} with {} ms of silence in total",
            if gaps == 1 {
                tr!("Lücke", "gap")
            } else {
                tr!("Lücken", "gaps")
            },
            gap_frames * 1000 / rate
        )
    };
    let place = match gaps_end {
        Some(end) => {
            let seconds = end.saturating_sub(trim.unwrap_or(0)) / rate;
            trf!(
                "; die letzte endet bei {}:{:02} {}",
                "; the last one ends at {}:{:02} {}",
                seconds / 60,
                seconds % 60,
                if trim.is_some() {
                    tr!("im Titel", "in the track")
                } else {
                    tr!("der Aufnahme", "of the recording")
                }
            )
        }
        None => tr!("; die Stelle ist nicht bekannt", "; the spot is not known").to_owned(),
    };
    trf!(
        "{first}{place}. Deshalb bleibt der Titel zur Prüfung in den Aufgaben und kommt nicht in den Verlauf. Anhören; „Zurücksetzen“ und neu aufnehmen ergibt eine neue Datei.",
        "{first}{place}. The track therefore stays in the tasks for checking and does not go to the history. Listen to it; “Reset” and recording again gives a new file."
    )
}

/// Longest time the output device remains silent after a recording until the web player
/// reports “Paused”. Measured on 07-12-2026: 0.92 s elapsed from the command to the state
/// “Paused”.
const UNMUTE_HOLD: std::time::Duration = std::time::Duration::from_secs(5);

/// Restore sound when the player reports “Paused” or `UNMUTE_HOLD` expires. Other states are
/// inconclusive because the player can start the next track automatically (observed after 67
/// ms).
fn may_unmute(
    state: Option<tracks::PlaybackState>,
    hold: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    if state == Some(tracks::PlaybackState::Paused) {
        *hold = None;
        return true;
    }
    let until = *hold.get_or_insert(now + UNMUTE_HOLD);
    if now >= until {
        *hold = None;
        true
    } else {
        false
    }
}

/// Reason from `slot_not_ready`, as long as the web player is not paused.
fn playback_not_paused() -> &'static str {
    tr!(
        "Wiedergabe zuerst pausieren und auf den Webplayer warten.",
        "Pause the playback first and wait for the web player."
    )
}
/// This is how long a launch waits after the app has stopped the web player. Measured on
/// 07-12-2026: From command to condition “Paused” 0.92 s (12:33:06.188 to 12:33:07.112)
/// elapsed.
const PAUSE_BEFORE_START: std::time::Duration = std::time::Duration::from_secs(5);
/// Start automatic recording, which waits until the web player stopped by the app reports
/// paused.
struct PendingStart {
    /// Track with which the recording should begin.
    preferred: Option<String>,
    until: std::time::Instant,
}
#[cfg(test)]
thread_local! {
    /// Number of calls of `pause_webplayer` in tests.
    static PAUSE_REQUESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// Distance of the test on an output device as long as nothing is recorded.
const AUDIO_OUTPUT_CHECK: std::time::Duration = std::time::Duration::from_secs(3);
/// Horizontal location of a parked web view in the window, in physical pixels: far to the
/// right of any client area. The measurement for the hidden start after a navigation ran
/// with this value.
const PARKED_X: i32 = 30_000;
const ACCENT: egui::Color32 = egui::Color32::from_rgb(80, 211, 176);
/// The borders of the cards and fields on the settings page.
const CARD_STROKE: egui::Color32 = egui::Color32::from_rgb(46, 55, 66);
/// Headings on the settings page.
const HEADING: egui::Color32 = egui::Color32::from_rgb(232, 237, 242);
/// Width of the labeling column on the setting side.
const SETTINGS_LABEL_WIDTH: f32 = 140.0;
/// Maximum width of the content of the settings page.
const SETTINGS_WIDTH: f32 = 820.0;
const CAPTION_ICONS: &str = "caption_icons";

/// Symbols of the icon font: on Windows from the system's “Segoe Fluent Icons” or “Segoe MDL2
/// Assets”, in the macOS app from the Phosphor font it carries (regular). Without the font the
/// buttons show their names.
mod icon {
    #[cfg(target_os = "windows")]
    mod table {
        pub(crate) const RECORD: &str = "\u{E7C8}";
        pub(crate) const PAUSE: &str = "\u{E769}";
        pub(crate) const PLAY: &str = "\u{E768}";
        pub(crate) const RESET: &str = "\u{E7A7}";
        pub(crate) const RESTART: &str = "\u{E72C}";
        pub(crate) const REMOVE: &str = "\u{E74D}";
        // Caption buttons: Microsoft Learn, Segoe Fluent Icons, Chrome section.
        pub(crate) const CLOSE: &str = "\u{E8BB}";
        pub(crate) const MAXIMIZE: &str = "\u{E922}";
        pub(crate) const RESTORE: &str = "\u{E923}";
        pub(crate) const MINIMIZE: &str = "\u{E921}";
        pub(crate) const PIN: &str = "\u{E718}";
        pub(crate) const UNPIN: &str = "\u{E77A}";
        /// Size of the caption symbols in points.
        pub(crate) const CAPTION_SIZE: f32 = 10.0;
    }
    #[cfg(target_os = "macos")]
    mod table {
        use egui_phosphor::regular as phosphor;
        pub(crate) const RECORD: &str = phosphor::RECORD;
        pub(crate) const PAUSE: &str = phosphor::PAUSE;
        pub(crate) const PLAY: &str = phosphor::PLAY;
        pub(crate) const RESET: &str = phosphor::ARROW_U_UP_LEFT;
        pub(crate) const RESTART: &str = phosphor::ARROW_CLOCKWISE;
        pub(crate) const REMOVE: &str = phosphor::TRASH;
        pub(crate) const CLOSE: &str = phosphor::X;
        pub(crate) const MAXIMIZE: &str = phosphor::SQUARE;
        pub(crate) const RESTORE: &str = phosphor::COPY;
        pub(crate) const MINIMIZE: &str = phosphor::MINUS;
        pub(crate) const PIN: &str = phosphor::PUSH_PIN;
        pub(crate) const UNPIN: &str = phosphor::PUSH_PIN_SLASH;
        /// Phosphor draws its symbols smaller in the em box than Segoe does.
        pub(crate) const CAPTION_SIZE: f32 = 13.0;
    }
    pub(crate) use table::*;
}

/// Seconds as `m:ss`, rounded to full seconds.
fn clock_text(seconds: f64) -> String {
    let total = numeric::saturating_u64(seconds.round());
    format!("{}:{:02}", total / 60, total % 60)
}

/// Location of web view in physical pixels. Shown it fills `rect`; parked it keeps the size
/// so that the page is unchanged, and is at [`PARKED_X`].
fn webview_bounds(rect: egui::Rect, pixels_per_point: f32, parked: bool) -> wry::Rect {
    let x = if parked {
        PARKED_X
    } else {
        numeric::saturating_i32(f64::from((rect.min.x * pixels_per_point).round()))
    };
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(
            x,
            numeric::saturating_i32(f64::from((rect.min.y * pixels_per_point).round())),
        )
        .into(),
        size: wry::dpi::PhysicalSize::new(
            numeric::saturating_u32(f64::from((rect.width() * pixels_per_point).round())),
            numeric::saturating_u32(f64::from((rect.height() * pixels_per_point).round())),
        )
        .into(),
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code, reason = "DWM call for the colour of the title bar")]
fn set_window_title_bar(context: &eframe::CreationContext<'_>) -> Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };

    let handle = context.window_handle().map_err(|error| error.to_string())?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err(tr!(
            "Kein Windows-Fensterhandle verfügbar",
            "No Windows window handle available"
        )
        .into());
    };
    let hwnd = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
    let dark_mode = 1_i32;
    let caption_color = 0x0021_2530_u32;
    let text_color = 0x00ee_f2f5_u32;
    // SAFETY: The creation context keeps the window alive; DWM copies the values, the
    // pointers only need to be valid during the call.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark_mode).cast(),
            numeric::size_u32(&dark_mode),
        )
        .map_err(|error| trf!("Dunkler Fenstermodus: {error}", "Dark window mode: {error}"))?;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&raw const caption_color).cast(),
            numeric::size_u32(&caption_color),
        )
        .map_err(|error| trf!("Titelleistenfarbe: {error}", "Title bar colour: {error}"))?;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            (&raw const text_color).cast(),
            numeric::size_u32(&text_color),
        )
        .map_err(|error| trf!("Titelleistentext: {error}", "Title bar text: {error}"))?;
    }
    Ok(())
}

/// macOS draws the title bar itself in the system appearance; there is nothing to set.
#[cfg(target_os = "macos")]
#[expect(
    clippy::unnecessary_wraps,
    reason = "The Windows build returns errors here; the macOS build shares the signature"
)]
fn set_window_title_bar(_context: &eframe::CreationContext<'_>) -> Result<(), String> {
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Music,
    Tasks,
    History,
    Convert,
    TagEditor,
    Settings,
}

/// Short feedback in the header, e.g. after the addition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoticeKind {
    Success,
    /// Nothing changed, but no error (track already noted).
    Unchanged,
    Failure,
}

/// As long as a feedback remains in the header.
const NOTICE_SECONDS: u64 = 5;

/// Output worker result for FLAC encoding or WAV trimming.
#[derive(Debug)]
struct OutputDone {
    summary: process_loopback::RecordingSummary,
    /// In the beginning, frames were removed.
    trimmed: Option<u64>,
    /// Reason for skipping a planned trim.
    note: Option<String>,
    /// Result of filling gaps if intended.
    repair: Option<gap_repair::Outcome>,
}

/// First attempt of a track that is repeated because of a gap.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FirstTake {
    /// Published file; it remains unchanged.
    path: PathBuf,
    /// Recordings of the track so far, this one included.
    takes: u32,
    /// Gaps in frames of this file if all are individually known.
    gaps: Option<Vec<process_capture::Gap>>,
    /// Of these, the places that were only recognized by the content.
    silences: Vec<process_capture::Gap>,
}

/// Recordings of a track with a gap in the music, the first one included. On macOS no two
/// takes of a track are equal sample by sample, so a gap cannot be filled from an earlier
/// take there (21-12-2026); another take is the only remedy.
#[cfg(target_os = "macos")]
const GAP_TAKES: u32 = 3;
#[cfg(not(target_os = "macos"))]
const GAP_TAKES: u32 = 2;

/// Whether a silence found at the same place in two takes counts as part of the track. On
/// macOS short silences that do not belong to the track recur at nearly the same place in
/// different takes (30.153 and 30.154 s, 21-12-2026), so there it never does.
const SILENCE_CAN_BELONG: bool = cfg!(not(target_os = "macos"));

/// Length in frames of an abrupt silence that counts as part of the track without a second
/// take. On macOS every longer track had such silences of 277 to 287 frames (5.8 to 6.0 ms,
/// one block of 256 samples at 44.1 kHz) at fixed places about 10 s apart, a different one
/// in each take; Midnight Man had one in each of six takes (21-12-2026). Repeating does not
/// give a clean file there, so these are accepted and logged.
#[cfg(target_os = "macos")]
const BLOCK_SILENCE: Option<std::ops::RangeInclusive<u64>> = Some(256..=304);
#[cfg(not(target_os = "macos"))]
const BLOCK_SILENCE: Option<std::ops::RangeInclusive<u64>> = None;

/// Seconds before the reported track end within which an aborted recording is kept under a
/// marked name instead of being discarded. On macOS the web player once reported the end of
/// the track 0.17 s ahead of its clock and only then lengthened the track (257.167 to
/// 257.252 s, 21-12-2026); whether music was missing could not be checked, because the
/// recording was removed. Only until that case is settled; then every aborted recording is
/// discarded again.
#[cfg(target_os = "macos")]
const KEEP_CANCELLED_NEAR_END: Option<f64> = Some(1.0);
#[cfg(not(target_os = "macos"))]
const KEEP_CANCELLED_NEAR_END: Option<f64> = None;

/// Gaps behind the cut-off lead `trim`, in frames of the output.
fn gaps_in_output(
    gaps: Option<&[process_capture::Gap]>,
    trim: u64,
) -> Option<Vec<process_capture::Gap>> {
    gaps.map(|gaps| {
        gaps.iter()
            .filter_map(|gap| {
                Some(process_capture::Gap {
                    start: gap.start.checked_sub(trim)?,
                    frames: gap.frames,
                })
            })
            .collect()
    })
}

/// Gaps after the trimmed lead-in `trim`, in raw recording frames. Skip gaps in the
/// discarded lead-in.
fn in_music(gaps: &[process_capture::Gap], trim: Option<u64>) -> Vec<process_capture::Gap> {
    let first = trim.unwrap_or(0);
    gaps.iter()
        .filter(|gap| gap.start + gap.frames > first)
        .copied()
        .collect()
}

/// Warning about abrupt silence, which only shows the contents of the file; maximum eight
/// digits individually.
fn silence_warning(silences: &[process_capture::Gap], trim: Option<u64>) -> String {
    let rate = u64::from(process_capture::SAMPLE_RATE);
    let places: Vec<String> = silences
        .iter()
        .take(8)
        .map(|gap| {
            let at = gap.start.saturating_sub(trim.unwrap_or(0));
            trf!(
                "bei {}.{:03} s {} ms",
                "at {}.{:03} s {} ms",
                at / rate,
                at % rate * 1000 / rate,
                gap.frames * 1000 / rate
            )
        })
        .collect();
    trf!(
        "Abrupte Stille in der Musik, von der Aufnahme nicht als Lücke gemeldet: {} {} ({})",
        "Abrupt silence in the music, not reported as a gap by the capture: {} {} ({})",
        silences.len(),
        if silences.len() == 1 {
            tr!("Stelle", "spot")
        } else {
            tr!("Stellen", "spots")
        },
        places.join(", ")
    )
}

/// Before output, fill the gaps in the recording if `plan` provides it, and then output it
/// with `output`. A recording damaged during filling is not output.
fn repair_and_output(
    wav: process_capture::SealedWav,
    plan: Option<&gap_repair::Plan>,
    output: impl FnOnce(process_capture::SealedWav) -> Result<OutputDone, String>,
) -> Result<OutputDone, String> {
    let repair = plan.map(|plan| plan.apply(wav.temp_path()));
    if let Some(gap_repair::Outcome::Damaged(error)) = repair {
        return Err(process_loopback::rejected(|| error.clone(), wav));
    }
    output(wav).map(|done| OutputDone { repair, ..done })
}

/// Adds `tags` to the as yet unreleased WAV. An error does not change the result as long as
/// the file still contains `frames` frames readable afterwards; otherwise it will not be
/// published.
fn tag_wav(
    wav: &process_capture::SealedWav,
    frames: u64,
    tags: &audio_tags::Tags,
) -> Result<(), String> {
    match audio_tags::append_to_wav(wav.temp_path(), tags) {
        Ok(()) => {
            if !tags.is_empty() {
                app_log::debug(
                    app_log::Area::Output,
                    format!("Tags written: {}", wav.temp_path().display()),
                );
            }
            Ok(())
        }
        Err(error) => {
            let intact = hound::WavReader::open(wav.temp_path())
                .is_ok_and(|reader| u64::from(reader.duration()) == frames);
            if intact {
                app_log::info(
                    app_log::Area::Output,
                    format!("Tags of the WAV not written: {error}"),
                );
                Ok(())
            } else {
                Err(trf!(
                    "Tags der WAV nicht geschrieben und die Datei ist nicht mehr lesbar: {error}",
                    "WAV tags not written and the file can no longer be read: {error}"
                ))
            }
        }
    }
}

/// Cuts the recording if necessary, writes the tags and publishes them without replacing
/// them. In the event of an error, the recording is removed.
fn finish_wav(
    wav: process_capture::SealedWav,
    mut summary: process_loopback::RecordingSummary,
    skip: Option<u64>,
    tags: &audio_tags::Tags,
) -> Result<OutputDone, String> {
    let mut trimmed = None;
    let mut note = None;
    if let Some(skip) = skip {
        match wav_trim::trim_leading(wav.temp_path(), skip) {
            Ok(remaining) => {
                summary.frames = remaining;
                trimmed = Some(skip);
            }
            Err(error) => {
                note = Some(trf!(
                    "Stille am Anfang nicht entfernt: {error}.",
                    "Silence at the start not removed: {error}."
                ));
            }
        }
    }
    tag_wav(&wav, summary.frames, tags).map_err(|error| {
        trf!(
            "{error}; die Aufnahme wurde nicht gespeichert",
            "{error}; the recording was not saved"
        )
    })?;
    let path = wav.publish().map_err(|error| {
        trf!(
            "WAV-Aufnahme konnte nicht gespeichert werden: {error}",
            "WAV recording could not be saved: {error}"
        )
    })?;
    app_log::info(
        app_log::Area::Output,
        format!("WAV published: {}", path.display()),
    );
    summary.info.path = path;
    Ok(OutputDone {
        summary,
        trimmed,
        note,
        repair: None,
    })
}

/// Code the recording as FLAC next to its target name and then release the WAV. If the FLAC
/// fails, the full WAV will still be published and named in the error.
fn finish_flac(
    wav: process_capture::SealedWav,
    mut summary: process_loopback::RecordingSummary,
    frames: Option<std::ops::Range<u32>>,
    tags: &audio_tags::Tags,
) -> Result<OutputDone, String> {
    let destination = wav.destination().with_extension("flac");
    let conversion = flac::convert_wav_tagged(wav.temp_path(), &destination, frames.clone(), tags);
    if let Err(error) = conversion {
        return Err(keep_wav_after_failed_flac(
            wav,
            summary.frames,
            tags,
            &error,
        ));
    }
    // The FLAC has passed the examination of each sample; the WAV was only intermediate
    // stage and is not stored.
    let removed = wav.discard();
    if let Err(error) = &removed {
        app_log::info(
            app_log::Area::Output,
            format!("Intermediate WAV not removed after the FLAC conversion: {error}"),
        );
    }
    summary.info.path = destination;
    let trimmed = frames.map(|range| {
        summary.frames = u64::from(range.end - range.start);
        u64::from(range.start)
    });
    Ok(OutputDone {
        summary,
        trimmed,
        note: removed.err().map(|error| {
            trf!(
                "Zwischen-WAV nicht entfernt: {error}",
                "Intermediate WAV not removed: {error}"
            )
        }),
        repair: None,
    })
}

/// Without valid FLAC, the recording remains as tagged WAV; delivers the error message for
/// both parts.
fn keep_wav_after_failed_flac(
    wav: process_capture::SealedWav,
    frames: u64,
    tags: &audio_tags::Tags,
    error: &std::io::Error,
) -> String {
    let saved_wav = match tag_wav(&wav, frames, tags) {
        Ok(()) => wav.publish().map_err(|error| {
            crate::logged!(
                info,
                app_log::Area::Output,
                "WAV-Aufnahme konnte nicht gespeichert werden: {error}",
                "WAV recording could not be saved: {error}"
            )
        }),
        Err(error) => Err(crate::logged!(
            info,
            app_log::Area::Output,
            "{error}; die WAV wurde nicht gespeichert",
            "{error}; the WAV was not saved"
        )),
    };
    if let Ok(path) = &saved_wav {
        app_log::info(
            app_log::Area::Output,
            format!("WAV published: {}", path.display()),
        );
    }
    match saved_wav {
        Ok(path) => trf!(
            "FLAC-Konvertierung fehlgeschlagen: {error}. WAV-Aufnahme gespeichert: {}",
            "FLAC conversion failed: {error}. WAV recording saved: {}",
            path.display()
        ),
        Err(wav_error) => trf!(
            "FLAC-Konvertierung fehlgeschlagen: {error}. {wav_error}",
            "FLAC conversion failed: {error}. {wav_error}"
        ),
    }
}

struct TrackBoundaryObservation {
    track: tracks::Track,
    start: f64,
    end: Option<f64>,
    duration: f64,
    interrupted: bool,
    interruption_reason: Option<tracks::InterruptionReason>,
    interruption_trigger: Option<tracks::InterruptionTrigger>,
    capture_started: Option<u64>,
    start_received_frame: Option<u64>,
    end_received_frame: Option<u64>,
    media_origin: Option<MediaOrigin>,
}

impl TrackBoundaryObservation {
    /// Expiration of the track in one line; `open_end` is there as long as no end is
    /// reported.
    fn summary(&self, open_end: &str) -> String {
        let end = if self.interrupted {
            let reason = self.interruption_reason.map_or(
                tr!("Grund nicht gemeldet", "reason not reported"),
                tracks::InterruptionReason::description,
            );
            let place = self
                .interruption_trigger
                .as_ref()
                .and_then(|trigger| trigger.position)
                .map(|position| trf!(" bei {}", " at {}", clock(position)))
                .unwrap_or_default();
            trf!(
                "nicht bis zum Ende beobachtet{place}: {reason}",
                "not observed to the end{place}: {reason}"
            )
        } else {
            self.end.map_or_else(
                || open_end.to_owned(),
                |position| trf!("Ende bei {} erkannt", "end detected at {}", clock(position)),
            )
        };
        trf!(
            "„{}“ · Länge {} · Anfang bei {} erkannt · {end}",
            "“{}” · length {} · start detected at {} · {end}",
            self.track.title,
            clock(self.duration),
            clock(self.start)
        )
    }

    /// Precise values for troubleshooting.
    fn technical_details(&self) -> String {
        let seconds = |value: Option<f64>| {
            value.map_or_else(
                || tr!("nicht gemeldet", "not reported").to_owned(),
                |value| format!("{value:.3} s"),
            )
        };
        let frame = |value: Option<u64>| {
            value.map_or_else(
                || tr!("nicht gemeldet", "not reported").to_owned(),
                |value| value.to_string(),
            )
        };
        let mut lines = vec![
            tr!(
                "Technische Werte für die Fehlersuche",
                "Technical values for troubleshooting"
            )
            .to_owned(),
            trf!("Titel-ID: {}", "Track ID: {}", self.track.id),
            trf!(
                "Anfang: {}, gemeldet bei WAV-Frame {}",
                "Start: {}, reported at WAV frame {}",
                seconds(Some(self.start)),
                frame(self.start_received_frame)
            ),
            trf!(
                "Ende: {}, gemeldet bei WAV-Frame {}",
                "End: {}, reported at WAV frame {}",
                seconds(self.end),
                frame(self.end_received_frame)
            ),
            trf!("Dauer: {}", "Duration: {}", seconds(Some(self.duration))),
        ];
        if let Some(trigger) = &self.interruption_trigger {
            lines.push(trf!(
                "Auslöser: Ereignis {}, Position {}, Dauer {}",
                "Trigger: event {}, position {}, duration {}",
                trigger.event,
                seconds(trigger.position),
                seconds(trigger.duration)
            ));
        }
        if let Some(origin) = self.media_origin {
            lines.push(trf!(
                "Errechneter Titelanfang: QPC {}–{} (100 ns) aus {} Meldungen",
                "Calculated track start: QPC {}–{} (100 ns) from {} reports",
                origin.earliest,
                origin.latest,
                origin.samples
            ));
        }
        lines.push(
            tr!(
                "Die Frames nennen den Empfang der Meldung, nicht den Schnitt.",
                "The frames give the receipt of the report, not the cut."
            )
            .to_owned(),
        );
        lines.join("\n")
    }
}

/// Position and duration for the progress display of the ongoing track observation. After
/// the end, the display is on the end position; positions of other tracks are not used.
fn track_progress(
    observation: &TrackBoundaryObservation,
    latest: Option<&(String, f64)>,
) -> Option<(f64, f64)> {
    let duration = observation.duration;
    if !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let position = match (observation.end, latest) {
        (Some(end), _) => end,
        (None, Some((id, position))) if *id == observation.track.id => *position,
        (None, _) => observation.start,
    };
    if !position.is_finite() {
        return None;
    }
    Some((position.clamp(0.0, duration), duration))
}

/// Seconds as `m:ss` or `h:mm:ss`.
fn clock(seconds: f64) -> String {
    let total = numeric::saturating_u64(seconds);
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MediaOrigin {
    earliest: u64,
    latest: u64,
    samples: u64,
}

impl MediaOrigin {
    fn from_observation(position: f64, received: u64) -> Option<u64> {
        let elapsed = position * 10_000_000.0;
        if !position.is_finite()
            || position < 0.0
            || !elapsed.is_finite()
            || elapsed > numeric::f64_from_u64(received)
        {
            return None;
        }
        received.checked_sub(numeric::saturating_u64(elapsed.round()))
    }

    fn include(&mut self, value: u64) {
        self.earliest = self.earliest.min(value);
        self.latest = self.latest.max(value);
        self.samples = self.samples.saturating_add(1);
    }
}

fn received_frame(started: Option<u64>, received: Option<u64>) -> Option<u64> {
    let ticks = received?.checked_sub(started?)?;
    u64::try_from(u128::from(ticks) * u128::from(process_capture::wav::SAMPLE_RATE) / 10_000_000)
        .ok()
}

/// Column division of the track selection: Selection boxes, right-aligned number, cover,
/// track with artist below, album and right the duration.
const SELECTION_ROW_HEIGHT: f32 = 50.0;
const SELECTION_CHECK_X: f32 = 10.0;
const SELECTION_NUMBER_RIGHT: f32 = 56.0;
const SELECTION_COVER_X: f32 = 66.0;
const SELECTION_COVER_SIZE: f32 = 40.0;
const SELECTION_TITLE_X: f32 = 116.0;
const SELECTION_DURATION_WIDTH: f32 = 52.0;

/// Left edge of the album column and right edge of the duration.
fn selection_columns(rect: egui::Rect) -> (f32, f32) {
    let duration_right = rect.right() - 12.0;
    let album_x = (rect.left() + rect.width() * 0.58)
        .max(rect.left() + SELECTION_TITLE_X + 160.0)
        .min(duration_right - SELECTION_DURATION_WIDTH - 80.0);
    (album_x, duration_right)
}

/// Maximum size of a cover image: Track lines provide 64 × 64 pixels, the running track 1000
/// × 1000; everything above it is not decrypted.
const COVER_MAX_BYTES: usize = 1024 * 1024;
const COVER_MAX_SIDE: u32 = 1024;

fn decode_cover(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    decode_image(bytes, image::ImageFormat::Jpeg)
}

/// Like [`decode_cover`], however, PNG also assumes as it occurs in tags; the format is
/// derived from the identifier at the beginning of the file.
fn decode_tag_cover(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    // PNG signature: ISO/IEC 15948 or W3C PNG, Section 5.2.
    const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let format = if bytes.starts_with(PNG_SIGNATURE) {
        image::ImageFormat::Png
    } else {
        image::ImageFormat::Jpeg
    };
    decode_image(bytes, format)
}

fn decode_image(bytes: &[u8], format: image::ImageFormat) -> Result<egui::ColorImage, String> {
    if bytes.is_empty() || bytes.len() > COVER_MAX_BYTES {
        return Err(format!("{} Bytes", bytes.len()));
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(COVER_MAX_SIDE);
    limits.max_image_height = Some(COVER_MAX_SIDE);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        image.as_raw(),
    ))
}

/// Single-line text, abbreviated in the case of excess length with omission marks.
fn one_line(
    painter: &egui::Painter,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

fn selection_header(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::hover());
    let painter = ui.painter();
    let font = egui::FontId::proportional(11.5);
    let y = rect.center().y;
    let (album_x, duration_right) = selection_columns(rect);
    for (x, align, text) in [
        (
            rect.left() + SELECTION_NUMBER_RIGHT,
            egui::Align2::RIGHT_CENTER,
            "#",
        ),
        (
            rect.left() + SELECTION_TITLE_X,
            egui::Align2::LEFT_CENTER,
            "TITEL",
        ),
        (album_x, egui::Align2::LEFT_CENTER, "ALBUM"),
        (duration_right, egui::Align2::RIGHT_CENTER, "DAUER"),
    ] {
        painter.text(egui::pos2(x, y), align, text, font.clone(), MUTED);
    }
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, SURFACE),
    );
}

/// One line of track selection. The whole line switches the selection.
#[expect(
    clippy::too_many_lines,
    reason = "Builds one egui view from top to bottom; parts would only pass state around"
)]
fn selection_row(
    ui: &mut egui::Ui,
    number: usize,
    track: &tracks::Track,
    details: Option<&tracks::TrackDetails>,
    cover: Option<&egui::TextureHandle>,
    selected: &mut bool,
) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, SELECTION_ROW_HEIGHT),
        egui::Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *selected = !*selected;
    }
    let checked = *selected;
    let artist = details.and_then(|details| details.artist.as_deref());
    let album = details.and_then(|details| details.album.as_deref());
    let duration = details.and_then(|details| details.duration.as_deref());
    let label = match artist {
        Some(artist) => format!("{} – {artist}", track.title),
        None => track.title.clone(),
    };
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, checked, &label));
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 4.0, SURFACE);
    } else if checked {
        painter.rect_filled(
            rect,
            4.0,
            egui::Color32::from_rgba_unmultiplied(80, 211, 176, 14),
        );
    }
    let y = rect.center().y;

    let check = egui::Rect::from_center_size(
        egui::pos2(rect.left() + SELECTION_CHECK_X + 7.0, y),
        egui::vec2(14.0, 14.0),
    );
    if checked {
        painter.rect_filled(check, 3.0, ACCENT);
        let mark = egui::Stroke::new(2.0, BACKGROUND);
        let bend = check.center_bottom() + egui::vec2(-1.0, -3.5);
        painter.line_segment([check.left_center() + egui::vec2(3.0, 0.0), bend], mark);
        painter.line_segment([bend, check.right_top() + egui::vec2(-3.0, 3.5)], mark);
    } else {
        painter.rect_stroke(
            check,
            3.0,
            egui::Stroke::new(1.0, MUTED),
            egui::StrokeKind::Inside,
        );
    }

    painter.text(
        egui::pos2(rect.left() + SELECTION_NUMBER_RIGHT, y),
        egui::Align2::RIGHT_CENTER,
        number.to_string(),
        egui::FontId::proportional(12.5),
        MUTED,
    );

    let cover_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.left() + SELECTION_COVER_X,
            y - SELECTION_COVER_SIZE / 2.0,
        ),
        egui::vec2(SELECTION_COVER_SIZE, SELECTION_COVER_SIZE),
    );
    match cover {
        Some(texture) => {
            painter.image(
                texture.id(),
                cover_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(cover_rect, 3.0, SURFACE);
        }
    }

    let (album_x, duration_right) = selection_columns(rect);
    let title_x = rect.left() + SELECTION_TITLE_X;
    let text_width = album_x - 12.0 - title_x;
    let strong = ui.visuals().strong_text_color();
    let title = one_line(
        painter,
        &track.title,
        egui::FontId::proportional(13.5),
        strong,
        text_width,
    );
    match artist {
        Some(artist) => {
            let artist = one_line(
                painter,
                artist,
                egui::FontId::proportional(12.0),
                MUTED,
                text_width,
            );
            painter.galley(egui::pos2(title_x, y - 1.0 - title.size().y), title, strong);
            painter.galley(egui::pos2(title_x, y + 1.0), artist, MUTED);
        }
        None => painter.galley(egui::pos2(title_x, y - title.size().y / 2.0), title, strong),
    }
    if let Some(album) = album {
        let width = duration_right - SELECTION_DURATION_WIDTH - 12.0 - album_x;
        let album = one_line(
            painter,
            album,
            egui::FontId::proportional(12.5),
            MUTED,
            width,
        );
        painter.galley(egui::pos2(album_x, y - album.size().y / 2.0), album, MUTED);
    }
    if let Some(duration) = duration {
        painter.text(
            egui::pos2(duration_right, y),
            egui::Align2::RIGHT_CENTER,
            duration,
            egui::FontId::proportional(12.5),
            MUTED,
        );
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let pixels = vec![128u8; (width * height * 3) as usize];
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[test]
    fn cover_is_decoded_only_within_limits() {
        assert_eq!(decode_cover(&jpeg(64, 64)).unwrap().resolution(), [64, 64]);
        assert!(decode_cover(&jpeg(COVER_MAX_SIDE + 1, 8)).is_err());
        assert!(decode_cover(&[]).is_err());
        assert!(decode_cover(&[0xff, 0xd8, 0xff, 0x00]).is_err());
        assert!(decode_cover(&vec![0u8; COVER_MAX_BYTES + 1]).is_err());
        // PNG data is not considered a cover.
        let mut png = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(decode_cover(&png).is_err());
        // Read from tags, PNG applies, with the same limits.
        assert_eq!(decode_tag_cover(&png).unwrap().resolution(), [4, 4]);
        assert_eq!(decode_tag_cover(&jpeg(8, 8)).unwrap().resolution(), [8, 8]);
        let mut wide = Vec::new();
        image::RgbImage::new(COVER_MAX_SIDE + 1, 1)
            .write_to(
                &mut std::io::Cursor::new(&mut wide),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(decode_tag_cover(&wide).is_err());
    }

    #[test]
    fn columns_stay_in_order_for_narrow_and_wide_windows() {
        for width in [420.0, 700.0, 1400.0] {
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 50.0));
            let (album_x, duration_right) = selection_columns(rect);
            assert!(album_x > SELECTION_TITLE_X, "{width}");
            assert!(
                album_x < duration_right - SELECTION_DURATION_WIDTH,
                "{width}"
            );
        }
    }
}

/// Answer to the question at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseChoice {
    KeepRunning,
    AfterFinish,
    Now,
}

/// Work that stops the finishing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RunningWork {
    recording: bool,
    converting: bool,
}

impl RunningWork {
    fn any(self) -> bool {
        self.recording || self.converting
    }

    fn title(self) -> &'static str {
        match (self.recording, self.converting) {
            (true, true) => tr!(
                "Aufnahme und Konvertierung laufen",
                "Recording and conversion are running"
            ),
            (true, false) => tr!("Aufnahme läuft", "Recording is running"),
            (false, true) => tr!("Konvertierung läuft", "Conversion is running"),
            (false, false) => tr!("Nichts läuft", "Nothing is running"),
        }
    }

    fn describe(self) -> &'static str {
        match (self.recording, self.converting) {
            (true, true) => tr!(
                "eine Aufnahme und eine Konvertierung",
                "a recording and a conversion"
            ),
            (true, false) => tr!("eine Aufnahme", "a recording"),
            (false, true) => tr!("eine Konvertierung", "a conversion"),
            (false, false) => tr!("nichts", "nothing"),
        }
    }
}

/// Deletion process that is still waiting for the decision in the dialogue.
#[derive(Clone, Debug, PartialEq)]
enum DeleteRequest {
    /// One or more tasks, according to Track ID.
    Tasks(Vec<String>),
    /// A history entry, recognized by its file in the history folder.
    HistoryEntry(PathBuf),
    /// The entire history.
    History,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "The switches are independent states of the interface, not one shared mode"
)]
struct AudioLibraryApp {
    page: Page,
    logbook: app_log::Logbook,
    /// Why the chosen language could not be saved; shown below the choice.
    language_error: Option<String>,
    search: String,
    screenshot_path: Option<PathBuf>,
    screenshot_requested: bool,
    detected_tracks: Vec<tracks::Track>,
    tasks: Vec<tracks::Track>,
    /// Track IDs linked to the task list.
    task_selection: std::collections::HashSet<String>,
    tasks_load_error: Option<String>,
    task_outputs_path: Option<PathBuf>,
    task_outputs: task_store::Outputs,
    task_outputs_error: Option<String>,
    /// Notes on expenses that have not been included in the history.
    task_output_notes: task_store::Notes,
    /// Tracks that are automatically repeated once because of a gap in this session, with
    /// the first attempt.
    gap_retries: std::collections::HashMap<String, FirstTake>,
    /// Gaps of this session for diagnosis.
    gap_log: gap_log::GapLog,
    /// After the start, read the last stored recording for the signal level display.
    last_take: Option<std::sync::mpsc::Receiver<Result<Option<take::Take>, String>>>,
    take_cover: TakeCover,
    /// Track that could be started again in this session after `ClockMismatch`.
    clock_retries: std::collections::HashSet<String>,
    task_aborts_path: Option<PathBuf>,
    task_aborts: task_store::Aborts,
    task_aborts_error: Option<String>,
    /// Durations of the queued track; `None` as a path if the file could not be read and is
    /// therefore not overwritten.
    task_durations_path: Option<PathBuf>,
    task_durations: task_store::Durations,
    /// Playlist for each queued track for the subfolder; `None` as path as for the
    /// durations.
    task_playlists_path: Option<PathBuf>,
    /// Paused tasks; automatic recording skips them.
    task_paused_path: Option<PathBuf>,
    task_paused: task_store::Paused,
    task_playlists: task_store::Playlists,
    /// Playlist of the last page analysis, if it was on a playlist.
    selection_playlist: Option<tracks::Playlist>,
    /// Artist and album each queued track; `None` as a path as in the durations.
    task_tags_path: Option<PathBuf>,
    task_tags: task_store::Tags,
    /// Folder of the cover images of queued track.
    task_covers_dir: Option<PathBuf>,
    output_subfolders: output_folder::Subfolders,
    output_subfolders_status: String,
    history: Vec<history_store::Entry>,
    history_error: Option<String>,
    delete_request: Option<DeleteRequest>,
    /// Track ID of the running track, the cancellation of which still needs to be confirmed.
    cancel_request: Option<String>,
    /// Track ID, which the user wants to record from the front; it comes before all other
    /// tracks once the discarded recording is finished.
    restart_next: Option<String>,
    history_status: String,
    /// Whether the files of the history still exist, at the time of checking; so not every
    /// redrawing every file is checked.
    history_files: std::collections::HashMap<PathBuf, (bool, std::time::Instant)>,
    history_covers: history_covers::HistoryCovers,
    /// Read missing information from the track pages.
    details_view: Option<wry::WebView>,
    details_queue: details_view::Queue,
    /// The view could not be opened; until the restart no more attempt.
    details_failed: bool,
    convert_page: convert::ConvertPage,
    tag_editor_page: tag_editor::page::TagEditorPage,
    selection: Vec<(tracks::Track, bool)>,
    /// Artist, album and duration of selection, according to track ID.
    selection_details: std::collections::HashMap<String, tracks::TrackDetails>,
    /// Shows the web player diagnoses on the task page; off at start.
    show_task_diagnostics: bool,
    /// Folded groups of the task list; empty name for track without album or playlist.
    collapsed_task_groups: std::collections::HashSet<String>,
    /// Closed days in history (year, month, day; `None` without date).
    collapsed_history_days: std::collections::HashSet<Option<(u16, u16, u16)>>,
    /// Decrypted cover images that become textures the next time you draw.
    selection_cover_images: Vec<(String, egui::ColorImage)>,
    /// JPEG bytes of the cover images of the selection, for the recording tags.
    selection_cover_bytes: std::collections::HashMap<String, Vec<u8>>,
    selection_covers: std::collections::HashMap<String, egui::TextureHandle>,
    selection_open: bool,
    analysis_id: u32,
    analysis_started: Option<std::time::Instant>,
    analysis_error: String,
    recognition_enabled: bool,
    title_bar_error: Option<String>,
    track_status: String,
    /// Feedback in the header with time; disappears after [`NOTICE_SECONDS`].
    notice: Option<(String, NoticeKind, std::time::Instant)>,
    /// Error of the last recording; is on the music page in the header until the user clicks
    /// it away or a new recording begins.
    recording_warning: Option<String>,
    /// Reason for cancellation per track ID and when it was noticed, for display in the task
    /// list; is not saved.
    task_errors: std::collections::HashMap<String, task_store::TaskError>,
    output_folder: Option<PathBuf>,
    output_folder_status: String,
    /// Custom log folder. `None` uses `<output folder>\log`.
    log_folder: Option<PathBuf>,
    /// folder of the running log file.
    active_log_dir: Option<PathBuf>,
    log_folder_status: String,
    output_format: Option<output_folder::OutputFormat>,
    output_format_status: String,
    /// User has dialed “quit as soon as finished”; the app closes when nothing is running
    /// anymore.
    close_after_recording: bool,
    /// What should happen after the last track; applies only to this session of the app and
    /// is not saved.
    after_run: power_action::AfterRun,
    /// Whether Windows allows the sleep state is determined at startup.
    hibernate_available: bool,
    /// Selected action and time at which it is executed.
    power_countdown: Option<(power_action::AfterRun, std::time::Instant)>,
    /// Option “Keep PC and screen awake during recording”; saved.
    keep_awake: bool,
    /// Whether the app keeps Windows up right now.
    keep_awake_active: bool,
    /// Ask them when they are finished.
    close_prompt: bool,
    /// User has dialed “End Immediately”; closing is no longer stopped.
    close_now: bool,
    /// Web player with track recognition and recording.
    slot: PlayerSlot,
    /// Muting of the output device during recordings.
    output_mute: Option<output_mute::Muted>,
    output_mute_failed: bool,
    output_mute_checked: Option<std::time::Instant>,
    /// Until then, the device remains muted after a recording, as long as the web player
    /// does not report "Paused".
    unmute_hold: Option<std::time::Instant>,
    /// Reason if Windows does not report a default output device; then all recordings are
    /// locked.
    audio_output_error: Option<String>,
    /// Time of last check on an output device.
    audio_output_checked: std::time::Instant,
    /// Diagnosis: record without output device anyway, without muting. Only for this session
    /// of the app, not saved.
    record_without_output: bool,
    /// The user listens to the automatic recording. Stay on over track and runs until the
    /// user turns it off again; it is only effective over `listening_now`. Not stored.
    listening: bool,
    /// The task list is automatically recorded; the open tracks are edited one after the
    /// other.
    automatic_session: bool,
    /// Group (album or playlist) to which the current session is limited; `Some(None)` for
    /// track without group, `None` for the whole list.
    #[expect(
        clippy::option_option,
        reason = "Three cases: whole list, tracks without group, one named group"
    )]
    session_group: Option<Option<String>>,
    /// Start waiting for the web player to stop.
    pending_start: Option<PendingStart>,
    /// Track aborted in this session; they will not be started again.
    session_skipped: std::collections::HashSet<String>,
    /// View to browse as long as the web player records. After that, it remains until the
    /// user leaves the music page or switches to the web player.
    browse: Option<wry::WebView>,
    /// The browsing and the details view need the current language: it changed, or a page
    /// reported a new document, whose start script still carries the language the view was
    /// opened with. Set with `recognition_needs_sync`, read by `side_view_language`.
    side_views_need_language: bool,
    /// Page that the web player showed before the recording.
    browse_address: String,
    /// Reason why there is no view to browse in this run.
    browse_error: Option<String>,
}

/// The web player with its own profile, track recognition and recording. It runs in its own
/// browser process; only this process tree is recorded.
#[expect(
    clippy::struct_excessive_bools,
    reason = "The switches are independent states of the web player, not one shared mode"
)]
struct PlayerSlot {
    track_sender: std::sync::mpsc::Sender<Result<tracks::Message, String>>,
    track_receiver: std::sync::mpsc::Receiver<Result<tracks::Message, String>>,
    /// Addresses the page wanted to open in a new window. `WKWebView` drops such a request
    /// without a handler, so the web player opens it in its own view (see
    /// `open_new_window_requests`); there is no second web view on macOS.
    #[cfg(target_os = "macos")]
    new_window_sender: std::sync::mpsc::Sender<String>,
    #[cfg(target_os = "macos")]
    new_window_receiver: std::sync::mpsc::Receiver<String>,
    recognition_needs_sync: bool,
    /// Start of the current automatic order in seconds since 1970 (UTC).
    run_started_unix_seconds: Option<u64>,
    /// The process recording reported gaps or an error; the task then remains in the list
    /// for checking instead of migrating to the history.
    capture_problem: bool,
    /// Last lock passed to the site; `None` after a new document, then it is sent again.
    page_lock_sent: Option<bool>,
    webview: Option<wry::WebView>,
    webview_context: Option<wry::WebContext>,
    pending_recording_environment:
        Option<(exclusive_webview::PendingEnvironment, std::time::Instant)>,
    recording_environment: Option<exclusive_webview::Environment>,
    recording_profile: Option<recording_profile::RecordingProfile>,
    webview_rect: Option<egui::Rect>,
    webview_error: Option<String>,
    process_recording: Option<process_loopback::ProcessRecording>,
    automatic_recording: Option<automatic_recording::Run>,
    /// WAV path the running recording will be published under, from the start of the
    /// capture until its output is finished (`finish_recording`); follows a new name after a
    /// title change.
    output_target: Option<PathBuf>,
    process_recording_started: Option<u64>,
    process_diagnostic: bool,
    /// The ongoing recording has been aborted; its result is discarded.
    process_aborted: bool,
    /// The aborted recording is kept under a marked name instead of being discarded; see
    /// [`KEEP_CANCELLED_NEAR_END`].
    keep_cancelled: bool,
    recording_format: Option<output_folder::OutputFormat>,
    conversion: Option<std::sync::mpsc::Receiver<Result<OutputDone, String>>>,
    conversion_warning: Option<String>,
    /// Note for the task row if the recording has gaps in the music.
    output_note: Option<String>,
    /// All gaps of recording in frames of raw recording, if individually known.
    capture_gaps: Option<Vec<process_capture::Gap>>,
    /// The web player has reported a different track text for the current track; the target
    /// name is re-formed when it is published.
    retitled: bool,
    /// Gaps in the music that the current recording has already reported.
    live_gaps: Option<LiveGaps>,
    /// Ongoing or last ended recording for signal level display.
    take: take::Take,
    /// Abrupt silence in the contents of the recording in frames of the raw recording that
    /// was not reported as a gap.
    capture_silences: Vec<process_capture::Gap>,
    /// The recording has the same silence as the first attempt.
    silence_belongs: bool,
    /// Log of the last completed process recording; `finish_recording` adds to the result
    /// and saves it.
    pending_report: Option<recording_report::Report>,
    playing_title: Option<String>,
    /// Artist and album from the media metadata of the web player.
    playing_artist: Option<String>,
    playing_album: Option<String>,
    /// Cover image from the media metadata with the track text that came up.
    playing_cover: Option<(String, Vec<u8>)>,
    current_track: Option<tracks::Track>,
    playback_state: Option<tracks::PlaybackState>,
    track_boundary: Option<TrackBoundaryObservation>,
    previous_track_boundary: Option<TrackBoundaryObservation>,
    /// Recent reported playback position (track ID, seconds); for progress viewing only.
    media_progress: Option<(String, f64)>,
    recording_stopping: bool,
    recording_status: String,

    /// The playback start waits until the web view is created; only so that it is logged
    /// once.
    waiting_for_view: bool,
    /// Recent web view location (`true` = parked); only so that a change is logged once.
    parked: Option<bool>,
}

impl PlayerSlot {
    fn new() -> Self {
        let (track_sender, track_receiver) = std::sync::mpsc::channel();
        #[cfg(target_os = "macos")]
        let (new_window_sender, new_window_receiver) = std::sync::mpsc::channel();
        Self {
            track_sender,
            track_receiver,
            #[cfg(target_os = "macos")]
            new_window_sender,
            #[cfg(target_os = "macos")]
            new_window_receiver,
            recognition_needs_sync: false,
            run_started_unix_seconds: None,
            capture_problem: false,
            page_lock_sent: None,
            webview: None,
            webview_context: None,
            pending_recording_environment: None,
            recording_environment: None,
            recording_profile: None,
            webview_rect: None,
            webview_error: None,
            process_recording: None,
            automatic_recording: None,
            output_target: None,
            process_recording_started: None,
            process_diagnostic: false,
            process_aborted: false,
            keep_cancelled: false,
            recording_format: None,
            conversion: None,
            pending_report: None,
            conversion_warning: None,
            output_note: None,
            capture_gaps: None,
            retitled: false,
            live_gaps: None,
            take: take::Take::default(),
            capture_silences: Vec::new(),
            silence_belongs: false,
            playing_title: None,
            playing_artist: None,
            playing_album: None,
            playing_cover: None,
            current_track: None,
            playback_state: None,
            track_boundary: None,
            previous_track_boundary: None,
            media_progress: None,
            recording_stopping: false,
            recording_status: String::new(),
            waiting_for_view: false,
            parked: None,
        }
    }

    /// Recording, FLAC worker or automatic running is active.
    fn busy(&self) -> bool {
        self.process_recording.is_some()
            || self.conversion.is_some()
            || self.automatic_recording.is_some()
    }

    /// Track ID, playback position and duration (seconds) of the track currently playing
    /// during a running recording.
    fn recorded_track_progress(&self) -> Option<(String, f64, f64)> {
        self.process_recording.as_ref()?;
        let observation = self.track_boundary.as_ref()?;
        let (position, duration) = track_progress(observation, self.media_progress.as_ref())?;
        Some((observation.track.id.clone(), position, duration))
    }

    /// True, as soon as Windows has reported the start of recording; until then, the signal
    /// level indicator still shows the previous track.
    fn take_is_live(&self) -> bool {
        self.process_recording.is_some() && self.process_recording_started.is_some()
    }

    /// Track observation for ongoing recording. After the end of the track, the web player
    /// starts the next track by itself; in the automatic run, therefore, only the recorded
    /// one counts.
    fn observed_take(&self) -> Option<&TrackBoundaryObservation> {
        let started = self.process_recording_started?;
        [&self.track_boundary, &self.previous_track_boundary]
            .into_iter()
            .flatten()
            .find(|observation| {
                observation.capture_started == Some(started)
                    && self
                        .take
                        .track_id
                        .as_ref()
                        .is_none_or(|id| *id == observation.track.id)
            })
    }
}

impl AudioLibraryApp {
    fn configure_style(ctx: &egui::Context) {
        #[cfg(target_os = "windows")]
        let icon_font = std::env::var_os("WINDIR")
            .and_then(|windows_dir| {
                let fonts = PathBuf::from(windows_dir).join("Fonts");
                ["SegoeIcons.ttf", "segmdl2.ttf"]
                    .iter()
                    .find_map(|name| std::fs::read(fonts.join(name)).ok())
            })
            .map(egui::FontData::from_owned);
        #[cfg(target_os = "macos")]
        let icon_font = Some(egui::FontData::from_static(
            egui_phosphor::Variant::Regular.font_bytes(),
        ));
        if let Some(data) = icon_font {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert(CAPTION_ICONS.to_owned(), std::sync::Arc::new(data));
            fonts.families.insert(
                egui::FontFamily::Name(CAPTION_ICONS.into()),
                vec![CAPTION_ICONS.to_owned()],
            );
            ctx.set_fonts(fonts);
            ctx.data_mut(|data| data.insert_temp(egui::Id::unique(CAPTION_ICONS), true));
        }
        ctx.set_theme(egui::Theme::Dark);
        let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.window_fill = SURFACE;
        style.visuals.panel_fill = BACKGROUND;
        style.visuals.extreme_bg_color = BACKGROUND;
        style.visuals.faint_bg_color = SURFACE;
        style.visuals.selection.bg_fill = egui::Color32::from_rgb(38, 104, 87);
        style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
        style.visuals.widgets.inactive.bg_fill = SURFACE;
        style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(46, 61, 64);
        style.visuals.widgets.active.bg_fill = egui::Color32::from_rgb(38, 104, 87);
        style.visuals.widgets.inactive.weak_bg_fill = SURFACE;
        style.visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(49, 65, 72);
        style.visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(38, 104, 87);
        style.visuals.widgets.inactive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(54, 64, 75));
        for widget in [
            &mut style.visuals.widgets.noninteractive,
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
            &mut style.visuals.widgets.open,
        ] {
            widget.corner_radius = egui::CornerRadius::same(7);
        }
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.interact_size.y = 34.0;
        ctx.set_style_of(egui::Theme::Dark, style);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Sets every field of the app state in one place"
    )]
    fn new(screenshot_path: Option<PathBuf>) -> Self {
        let (output_folder, output_folder_status) = match output_folder::load() {
            Ok(folder) => (folder, String::new()),
            Err(error) => (
                None,
                crate::logged!(
                    info,
                    app_log::Area::Output,
                    "Ausgabeordner konnte nicht geladen werden: {error}",
                    "Output folder could not be loaded: {error}"
                ),
            ),
        };
        let (log_folder, log_folder_status) = match output_folder::load_log_folder() {
            Ok(folder) => (folder, String::new()),
            Err(error) => (
                None,
                trf!(
                    "Log-Ordner konnte nicht geladen werden, es gilt die Vorgabe: {error}",
                    "Log folder could not be loaded, the default applies: {error}"
                ),
            ),
        };
        let (output_format, output_format_status) = match output_folder::load_format() {
            Ok(format) => (Some(format), String::new()),
            Err(error) => (
                None,
                crate::logged!(
                    info,
                    app_log::Area::Output,
                    "Ausgabeformat konnte nicht geladen werden: {error}",
                    "Output format could not be loaded: {error}"
                ),
            ),
        };
        let (tasks, tasks_load_error) = match task_store::load() {
            Ok(tasks) => (tasks, None),
            Err(error) => (
                Vec::new(),
                Some(crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Aufgabenliste konnte nicht geladen werden: {error}",
                    "Task list could not be loaded: {error}"
                )),
            ),
        };
        let (task_outputs_path, task_outputs, task_outputs_error) = match task_store::outputs_path()
            .and_then(|path| task_store::load_outputs(&path).map(|outputs| (path, outputs)))
        {
            Ok((path, outputs)) => (Some(path), outputs, None),
            Err(error) => (
                None,
                task_store::Outputs::new(),
                Some(crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Aufgabenausgaben konnten nicht geladen werden: {error}",
                    "Task outputs could not be loaded: {error}"
                )),
            ),
        };
        let task_output_notes = task_store::notes_path()
            .and_then(|path| task_store::load_notes(&path))
            .unwrap_or_else(|error| {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Notes on task outputs not loaded: {error}"),
                );
                task_store::Notes::new()
            });
        let (task_aborts_path, task_aborts, task_aborts_error) = match task_store::aborts_path()
            .and_then(|path| task_store::load_aborts(&path).map(|aborts| (path, aborts)))
        {
            Ok((path, aborts)) => (Some(path), aborts, None),
            Err(error) => {
                let message = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Abbruchdiagnosen konnten nicht geladen werden: {error}",
                    "Abort diagnoses could not be loaded: {error}"
                );
                (None, task_store::Aborts::new(), Some(message))
            }
        };
        let (task_durations_path, task_durations) = match task_store::durations_path()
            .and_then(|path| task_store::load_durations(&path).map(|durations| (path, durations)))
        {
            Ok((path, durations)) => (Some(path), durations),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Durations of the tasks could not be loaded: {error}"),
                );
                (None, task_store::Durations::new())
            }
        };
        let (task_playlists_path, task_playlists) = match task_store::playlists_path()
            .and_then(|path| task_store::load_playlists(&path).map(|playlists| (path, playlists)))
        {
            Ok((path, playlists)) => (Some(path), playlists),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Playlists of the tasks could not be loaded: {error}"),
                );
                (None, task_store::Playlists::new())
            }
        };
        let (task_paused_path, task_paused) = match task_store::paused_path()
            .and_then(|path| task_store::load_paused(&path).map(|paused| (path, paused)))
        {
            Ok((path, paused)) => (Some(path), paused),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Paused tasks could not be loaded: {error}"),
                );
                (None, task_store::Paused::new())
            }
        };
        let (task_tags_path, task_tags) = match task_store::tags_path()
            .and_then(|path| task_store::load_tags(&path).map(|tags| (path, tags)))
        {
            Ok((path, tags)) => (Some(path), tags),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Track details of the tasks could not be loaded: {error}"),
                );
                (None, task_store::Tags::new())
            }
        };
        let (output_subfolders, output_subfolders_status) = match output_folder::load_subfolders() {
            Ok(subfolders) => (subfolders, String::new()),
            Err(error) => {
                let message = crate::logged!(info, app_log::Area::Output, "Unterordner-Einstellung konnte nicht geladen werden: {error}. Es werden keine Unterordner angelegt.",
                    "Subfolder setting could not be loaded: {error}. No subfolders are created.");
                (output_folder::Subfolders::default(), message)
            }
        };
        let audio_output_error = output_mute::output_device_present().err();
        if let Some(error) = &audio_output_error {
            app_log::info(
                app_log::Area::Recording,
                format!("{} ({error})", i18n::in_english(no_audio_output)),
            );
        }
        let keep_awake = keep_awake::load().unwrap_or_else(|error| {
            app_log::info(
                app_log::Area::App,
                format!("Setting “keep awake” not loaded: {error}; it is off"),
            );
            false
        });
        let (history, history_error) = match history_store::load() {
            Ok(history) => (history, None),
            Err(error) => (
                Vec::new(),
                Some(crate::logged!(
                    info,
                    app_log::Area::History,
                    "Verlauf konnte nicht geladen werden: {error}",
                    "History could not be loaded: {error}"
                )),
            ),
        };

        // After a crash during a recording, the output device can still be muted.
        let mute_status = match output_mute::state_file()
            .map_err(|error| error.to_string())
            .and_then(|file| output_mute::restore_pending(&file))
        {
            Ok(true) => {
                app_log::info(
                    app_log::Area::Recording,
                    "Output device muting from the last session lifted",
                );
                String::new()
            }
            Ok(false) => String::new(),
            Err(error) => {
                let message = crate::logged!(info, app_log::Area::Recording, "Stummschaltung des Ausgabegeräts aus der letzten Sitzung nicht aufgehoben: {error}",
                    "Muting of the output device from the last session not lifted: {error}");
                message
            }
        };
        {
            use app_log::Area;
            // Load errors were logged where they occurred.
            if let Some(folder) = &output_folder {
                app_log::debug(Area::Output, format!("Output folder: {}", folder.display()));
            } else if output_folder_status.is_empty() {
                app_log::debug(Area::Output, "No output folder set");
            }
            if let Some(format) = output_format {
                app_log::debug(Area::Output, format!("Output format: {}", format.label()));
            }
            if tasks_load_error.is_none() {
                app_log::info(Area::Tasks, format!("{} tasks loaded", tasks.len()));
            }
            if history_error.is_none() {
                app_log::debug(
                    Area::History,
                    format!("{} history entries loaded", history.len()),
                );
            }

            app_log::info(Area::Recognition, "Track recognition switched on at start");
        }
        Self {
            page: Page::Music,
            logbook: app_log::Logbook::new(),
            language_error: None,
            search: String::new(),
            screenshot_path,
            screenshot_requested: false,
            detected_tracks: Vec::new(),
            tasks,
            task_selection: std::collections::HashSet::new(),
            tasks_load_error,
            task_outputs_path,
            task_outputs,
            task_outputs_error,
            task_output_notes,
            gap_retries: std::collections::HashMap::new(),
            last_take: None,
            take_cover: TakeCover::default(),
            gap_log: gap_log::GapLog::default(),
            clock_retries: std::collections::HashSet::new(),
            task_aborts_path,
            task_aborts,
            task_aborts_error,
            task_durations_path,
            task_durations,
            task_playlists_path,
            task_playlists,
            task_paused_path,
            task_paused,
            selection_playlist: None,
            task_tags_path,
            task_tags,
            task_covers_dir: task_store::covers_dir().ok(),
            output_subfolders,
            output_subfolders_status,
            history,
            history_error,
            delete_request: None,
            cancel_request: None,
            restart_next: None,
            history_status: String::new(),
            history_files: std::collections::HashMap::new(),
            history_covers: history_covers::HistoryCovers::default(),
            details_view: None,
            details_queue: details_view::Queue::default(),
            details_failed: false,
            convert_page: convert::ConvertPage::default(),
            tag_editor_page: tag_editor::page::TagEditorPage::default(),
            selection: Vec::new(),
            selection_details: std::collections::HashMap::new(),
            show_task_diagnostics: false,
            collapsed_task_groups: std::collections::HashSet::new(),
            collapsed_history_days: std::collections::HashSet::new(),
            selection_cover_images: Vec::new(),
            selection_cover_bytes: std::collections::HashMap::new(),
            selection_covers: std::collections::HashMap::new(),
            selection_open: false,
            analysis_id: 0,
            analysis_started: None,
            analysis_error: String::new(),
            recognition_enabled: true,
            title_bar_error: None,
            track_status: mute_status,
            notice: None,
            recording_warning: None,
            task_errors: std::collections::HashMap::new(),
            output_folder,
            output_folder_status,
            log_folder,
            active_log_dir: None,
            log_folder_status,
            output_format,
            output_format_status,
            close_after_recording: false,
            after_run: power_action::AfterRun::Nothing,
            hibernate_available: power_action::hibernate_available(),
            power_countdown: None,
            keep_awake,
            keep_awake_active: false,
            close_prompt: false,
            close_now: false,
            slot: PlayerSlot::new(),
            output_mute: None,
            output_mute_failed: false,
            output_mute_checked: None,
            unmute_hold: None,
            audio_output_error,
            audio_output_checked: std::time::Instant::now(),
            record_without_output: false,
            listening: false,
            automatic_session: false,
            session_group: None,
            pending_start: None,
            session_skipped: std::collections::HashSet::new(),
            browse: None,
            side_views_need_language: false,
            browse_address: browse_view::HOME.to_owned(),
            browse_error: None,
        }
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("navigation")
            .exact_size(180.0)
            .frame(
                egui::Frame::side_top_panel(ui.style())
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ui, |ui| {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    egui::Frame::default()
                        .fill(egui::Color32::from_rgb(25, 55, 51))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(53, 117, 104),
                        ))
                        .corner_radius(9)
                        .inner_margin(egui::Margin::symmetric(5, 5))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("oAL").size(18.0).color(ACCENT).strong());
                        });
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("AUDIO LIBRARY").size(13.0).strong());
                        ui.label(
                            egui::RichText::new("Music Recorder")
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(20.0);
                ui.separator();
                ui.add_space(12.0);

                for (page, label) in [
                    (Page::Music, tr!("Musik", "Music")),
                    (Page::Tasks, tr!("Aufnahmen", "Recordings")),
                    (Page::History, tr!("Verlauf", "History")),
                    (Page::Convert, tr!("Konvertierung", "Conversion")),
                    (Page::TagEditor, tr!("Tag-Editor", "Tag editor")),
                ] {
                    let selected = self.page == page;
                    if ui
                        .add_sized(
                            [ui.available_width(), 42.0],
                            egui::Button::new(label).selected(selected).corner_radius(7),
                        )
                        .clicked()
                    {
                        if page == Page::History && self.page != Page::History {
                            self.refresh_history();
                        }
                        if self.page != page {
                            app_log::debug(app_log::Area::App, format!("Page: {page:?}"));
                        }
                        self.page = page;
                    }
                    ui.add_space(4.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if ui
                        .add_sized(
                            [ui.available_width(), 42.0],
                            egui::Button::new(tr!("Einstellungen", "Settings"))
                                .selected(self.page == Page::Settings)
                                .corner_radius(7),
                        )
                        .clicked()
                    {
                        self.page = Page::Settings;
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            [ui.available_width(), 42.0],
                            egui::Button::new(tr!("Protokoll", "Log"))
                                .selected(self.logbook.open)
                                .corner_radius(7),
                        )
                        .on_hover_text(tr!(
                            "Öffnet das Protokoll in einem eigenen Fenster.",
                            "Opens the log in a window of its own."
                        ))
                        .clicked()
                    {
                        self.logbook.open = !self.logbook.open;
                        app_log::debug(
                            app_log::Area::App,
                            if self.logbook.open {
                                "Log window opened"
                            } else {
                                "Log window closed"
                            },
                        );
                    }
                });
            });
    }

    fn render_top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar")
            .exact_size(50.0)
            .frame(egui::Frame::default().fill(SIDEBAR))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new(match self.page {
                            Page::Music => tr!("Amazon Music Webplayer", "Amazon Music web player"),
                            Page::Tasks => tr!("Aufnahmen", "Recordings"),
                            Page::History => tr!("Verlauf", "History"),
                            Page::Convert => tr!("Konvertierung", "Conversion"),
                            Page::TagEditor => tr!("Tag-Editor", "Tag editor"),
                            Page::Settings => tr!("Einstellungen", "Settings"),
                        })
                        .size(16.0)
                        .strong(),
                    );
                    ui.add_space(14.0);

                    if self.page == Page::History {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text(tr!(
                                    "Nach Titel, Künstler oder Album suchen",
                                    "Search by title, artist or album"
                                ))
                                .desired_width(360.0),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        if let Some(error) = &self.title_bar_error {
                            ui.colored_label(
                                egui::Color32::from_rgb(245, 181, 109),
                                trf!("Titelleiste: {error}", "Title bar: {error}"),
                            );
                        }
                        // A running recording shows the flashing REC light instead of a
                        // text.
                        let status = if self.close_after_recording {
                            Some(tr!(
                                "Wird nach Abschluss beendet …",
                                "Closing when finished …"
                            ))
                        } else if self.any_slot_recording() {
                            None
                        } else if self.slot.conversion.is_some() || self.convert_page.running() {
                            Some(tr!("Konvertierung läuft", "Converting"))
                        } else {
                            Some(tr!("Bereit", "Ready"))
                        };
                        match status {
                            Some(status) => {
                                ui.label(status);
                            }
                            None => {
                                Self::render_rec_led(ui);
                            }
                        }
                        ui.add_space(12.0);
                        self.render_notice(ui);
                        if self.warning_in_top_bar() {
                            ui.add_space(12.0);
                            self.render_recording_warning(ui);
                        }
                    });
                });
            });
    }

    fn render_content(&mut self, ui: &mut egui::Ui) {
        // The player is only controlled from the tag editor; it stops when any other page is
        // shown, yet the page was changed.
        if self.page != Page::TagEditor {
            self.tag_editor_page.stop_playback("page left");
        }
        let margin = if self.page == Page::Music { 0 } else { 20 };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(BACKGROUND)
                    .inner_margin(egui::Margin::same(margin)),
            )
            .show(ui, |ui| match self.page {
                Page::Music => self.render_music(ui),
                Page::Tasks => self.render_tasks(ui),
                Page::History => self.render_history(ui),
                Page::Convert => self.render_convert(ui),
                Page::TagEditor => self.render_tag_editor(ui),
                Page::Settings => self.render_settings(ui),
            });
    }

    fn show_notice(&mut self, text: &str, kind: NoticeKind) {
        self.notice = Some((text.to_owned(), kind, std::time::Instant::now()));
    }

    /// Remembers a recording error for the header. The first error remains: After a
    /// termination, the message of the finished recording usually follows, but the reason
    /// for termination is more understandable.
    fn warn_recording(&mut self, text: &str) {
        self.recording_warning
            .get_or_insert_with(|| text.to_owned());
    }

    /// Shows a recording error in the header and moves to the settings page unless the user
    /// is in the web player or in the task list.
    fn show_recording_failure(&mut self, text: &str) {
        self.warn_recording(text);
        self.leave_for_settings_after_failure();
    }

    /// Web player and task list remain in the event of a recording error; the header shows
    /// it there. From other sides it goes to the attitudes.
    fn leave_for_settings_after_failure(&mut self) {
        if !self.warning_in_top_bar() {
            self.page = Page::Settings;
        }
    }

    /// Pages whose header shows recording errors.
    fn warning_in_top_bar(&self) -> bool {
        matches!(self.page, Page::Music | Page::Tasks)
    }

    /// Red warning sign with text; one click hides both.
    fn render_recording_warning(&mut self, ui: &mut egui::Ui) {
        let Some(text) = &self.recording_warning else {
            return;
        };
        let mut shown_text: String = text.chars().take(70).collect();
        if text.chars().count() > 70 {
            shown_text.push('…');
        }
        let hover = trf!(
            "{text}\n\nKlicken zum Ausblenden.",
            "{text}\n\nClick to hide."
        );
        // Right-to-left layout: first the text, then the sign in front.
        let label = ui
            .add(
                egui::Label::new(egui::RichText::new(shown_text).color(ALERT_RED).strong())
                    .sense(egui::Sense::click()),
            )
            .on_hover_text(&hover);
        let (rect, sign) = ui.allocate_exact_size(egui::vec2(20.0, 18.0), egui::Sense::click());
        let sign = sign.on_hover_text(&hover);
        let painter = ui.painter();
        let top = egui::pos2(rect.center().x, rect.top() + 1.0);
        let left = egui::pos2(rect.left() + 1.0, rect.bottom() - 1.0);
        let right = egui::pos2(rect.right() - 1.0, rect.bottom() - 1.0);
        painter.add(egui::Shape::convex_polygon(
            vec![top, right, left],
            ALERT_RED,
            egui::Stroke::NONE,
        ));
        let mark = egui::Stroke::new(2.0, egui::Color32::WHITE);
        let x = rect.center().x;
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + 6.0),
                egui::pos2(x, rect.bottom() - 6.5),
            ],
            mark,
        );
        painter.circle_filled(
            egui::pos2(x, rect.bottom() - 3.5),
            1.2,
            egui::Color32::WHITE,
        );
        if label.clicked() || sign.clicked() {
            self.recording_warning = None;
        }
    }

    /// Feedback in the header as long as it is fresh; then it is deleted.
    fn render_notice(&mut self, ui: &mut egui::Ui) {
        let Some((text, kind, shown)) = &self.notice else {
            return;
        };
        let limit = std::time::Duration::from_secs(NOTICE_SECONDS);
        let age = shown.elapsed();
        if age >= limit {
            self.notice = None;
            return;
        }
        let color = match kind {
            NoticeKind::Success => ACCENT,
            NoticeKind::Unchanged => egui::Color32::from_rgb(245, 181, 109),
            NoticeKind::Failure => ALERT_RED,
        };
        // Long tracks are shortened so that the header does not overflow.
        let mut shown_text: String = text.chars().take(60).collect();
        if text.chars().count() > 60 {
            shown_text.push('…');
        }
        // Right-to-left layout: first the text, then the point before it.
        ui.colored_label(color, shown_text).on_hover_text(text);
        let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.0, color);
        ui.ctx().request_repaint_after(limit.saturating_sub(age));
    }

    fn render_empty_state(ui: &mut egui::Ui, title: &str, description: &str) {
        ui.add_space(28.0);
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.label(egui::RichText::new(title).size(22.0).strong());
        });
        ui.separator();
        let rect = ui.available_rect_before_wrap();
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
                    paint_note(ui.painter(), rect.center(), 40.0, ACCENT);
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(title).size(20.0));
                    ui.label(egui::RichText::new(description).color(MUTED));
                });
            });
        });
    }

    fn save_screenshot(path: &PathBuf, image: &egui::ColorImage) -> Result<(), String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let pixels: Vec<u8> = image
            .pixels()
            .iter()
            .flat_map(egui::Color32::to_array)
            .collect();
        let buffer = image::RgbaImage::from_raw(
            u32::try_from(image.resolution()[0]).map_err(|error| error.to_string())?,
            u32::try_from(image.resolution()[1]).map_err(|error| error.to_string())?,
            pixels,
        )
        .ok_or_else(|| {
            crate::tr!(
                "Screenshot-Dimensionen sind ungültig",
                "Screenshot dimensions are invalid"
            )
            .to_owned()
        })?;
        buffer.save(path).map_err(|error| error.to_string())
    }
}

impl eframe::App for AudioLibraryApp {
    // eframe calls this right before every `ui` pass, and alone while the window is hidden:
    // on macOS a window covered by another one gets no `ui` pass at all, and on 21-12-2026
    // a track end that came in during that time was only handled 23.6 s later. The web
    // player's messages request a repaint, which keeps this running.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_recording(ctx);
        self.update_take_cover(ctx);
        self.poll_tracks();
        self.drive_pending_start(ctx);
        self.drive_automatic_recording(ctx);
        self.distribute_tasks();
        self.update_output_mute(ctx);
        self.update_audio_output();
        self.update_keep_awake();
        self.guard_close(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.render_sidebar(ui);
        self.render_top_bar(ui);
        self.render_content(ui);
        if let Some(started) = self.analysis_started {
            if started.elapsed() > std::time::Duration::from_secs(10) {
                self.analysis_started = None;
                self.analysis_error = tr!(
                    "Die Seitenanalyse hat nicht geantwortet.",
                    "The page analysis did not respond."
                )
                .into();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        self.render_track_selection(ctx);
        self.render_delete_dialog(ctx);
        self.render_cancel_dialog(ctx);
        self.render_close_dialog(ctx);
        self.render_power_dialog(ctx);
        self.update_browse_view(ctx, frame);
        self.update_webview(ctx, frame);
        self.update_details_view(ctx, frame);
        self.update_side_view_language();

        // Every new message requests a redrawing via `app_log::connect`, even if it comes
        // from a different thread.
        self.logbook.pull();
        if self.logbook.open {
            self.render_log_window(ctx);
        }

        // The picture also shows the last stored recording.
        let ready = self.last_take.is_none();
        if self.screenshot_path.is_some() && ready && !self.screenshot_requested {
            self.screenshot_requested = true;
            if let Some(path) = self.screenshot_path.clone() {
                let callback_ctx = ctx.clone();
                ctx.request_screenshot(move |image| {
                    if let Err(error) = Self::save_screenshot(&path, &image) {
                        // The window closes immediately afterwards, the log in the memory is
                        // lost. If you call `--screenshot`, you can redirect the error
                        // output.
                        eprintln!(
                            "{}",
                            crate::trf!(
                                "Screenshot konnte nicht gespeichert werden: {error}",
                                "Screenshot could not be saved: {error}"
                            )
                        );
                    }
                    callback_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }
    }
}

/// Lock against a second instance. `None`, if one is already running; `Err` with reason, if
/// the lock could not be set up – then the app starts anyway.
fn claim_single_instance() -> Option<Result<single_instance::InstanceLock, String>> {
    let folder = match output_folder::app_data_dir() {
        Ok(folder) => folder,
        Err(error) => {
            return Some(Err(trf!(
                "Datenordner unbekannt: {error}",
                "Data folder unknown: {error}"
            )))
        }
    };
    if let Err(error) = std::fs::create_dir_all(&folder) {
        return Some(Err(trf!(
            "Datenordner kann nicht angelegt werden: {error}",
            "Data folder cannot be created: {error}"
        )));
    }
    match single_instance::claim(&folder.join("instance.lock")) {
        single_instance::Claim::Acquired(lock) => Some(Ok(lock)),
        single_instance::Claim::Unavailable(reason) => Some(Err(reason)),
        single_instance::Claim::Taken => None,
    }
}

/// Settings card with a heading and short description.
fn settings_card(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::default()
        .fill(SIDEBAR)
        .stroke(egui::Stroke::new(1.0, CARD_STROKE))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(title)
                    .size(17.0)
                    .strong()
                    .color(HEADING),
            );
            ui.label(egui::RichText::new(description).color(MUTED));
            ui.add_space(4.0);
            let width = ui.available_width();
            let (line, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, CARD_STROKE);
            ui.add_space(8.0);
            add(ui);
        });
    ui.add_space(16.0);
}

/// Line of the settings page: label in a fixed column on the left, contents on the right of
/// each other.
fn settings_row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(SETTINGS_LABEL_WIDTH, height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(egui::vec2(SETTINGS_LABEL_WIDTH, height));
                ui.label(label);
            },
        );
        ui.vertical(add);
    });
    ui.add_space(6.0);
}

/// Path as a read-only field. Too long paths are shortened and shown when crossing; `badge`
/// is on the right in the field.
fn path_field(ui: &mut egui::Ui, text: &str, badge: Option<&str>) {
    egui::Frame::default()
        .fill(BACKGROUND)
        .stroke(egui::Stroke::new(1.0, CARD_STROKE))
        .corner_radius(7)
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            let height = ui.text_style_height(&egui::TextStyle::Body) + 2.0;
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if let Some(badge) = badge {
                        egui::Frame::default()
                            .stroke(egui::Stroke::new(1.0, ACCENT))
                            .corner_radius(5)
                            .inner_margin(egui::Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(badge).small().color(ACCENT));
                            });
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).color(HEADING)).truncate(),
                        );
                    });
                },
            );
        });
}

/// Attenuated note under an element of the settings page.
fn settings_hint(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(MUTED));
}

/// Error message under one element of the settings page; blank shows nothing.
fn settings_error(ui: &mut egui::Ui, text: &str) {
    if !text.is_empty() {
        ui.label(egui::RichText::new(text).color(egui::Color32::LIGHT_RED));
    }
}

fn main() -> Result<(), eframe::Error> {
    i18n::init();
    let mut args = std::env::args().skip(1);
    // `--screenshot <file> [einstellungen]` captures the initial window and exits.
    // The optional `einstellungen` argument opens the settings page for the screenshot.
    let (screenshot_path, screenshot_settings) = match args.next().as_deref() {
        Some("--screenshot") => (
            args.next().map(PathBuf::from),
            args.next().as_deref() == Some("einstellungen"),
        ),
        _ => (None, false),
    };

    // Fixed starting position on the main screen: to the left of the middle, just below the
    // upper edge. The position refers to the outer window frame.
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1400.0, 908.0])
        .with_position([201.0, 68.0]);
    // The icon is embedded; if it is unreadable, the window starts with the default icon.
    if let Ok(icon) = image::load_from_memory(include_bytes!("../assets/app-icon.png")) {
        let icon = icon.into_rgba8();
        let (width, height) = icon.dimensions();
        viewport = viewport.with_icon(egui::IconData {
            rgba: icon.into_raw(),
            width,
            height,
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    // The lock is valid until the end of `main`; a second instance logs in and ends before
    // touching data or browser profile.
    let Some(instance) = claim_single_instance() else {
        single_instance::show_already_running();
        return Ok(());
    };
    let instance_note: Result<(), String> = instance.as_ref().map(|_| ()).map_err(Clone::clone);

    let title = format!("openAudioLibrary v{}", app_version());
    eframe::run_native(
        &title,
        options,
        Box::new(move |creation_context| {
            AudioLibraryApp::configure_style(&creation_context.egui_ctx);
            // Connect before creating, so that messages already arrive when loading the
            // stored data.
            let repaint = creation_context.egui_ctx.clone();
            let log = app_log::connect(move || repaint.request_repaint());
            app_log::info(
                app_log::Area::App,
                format!("openAudioLibrary v{} started", app_version()),
            );
            let mut app = AudioLibraryApp::new(screenshot_path);
            if screenshot_settings {
                app.page = Page::Settings;
            }
            app.logbook.attach(log);
            {
                app.apply_log_dir();
                app.load_last_take(&creation_context.egui_ctx);
                match &instance_note {
                    Ok(()) => app_log::debug(app_log::Area::App, "Single instance locked"),
                    Err(reason) => app_log::info(
                        app_log::Area::App,
                        format!("Started without the lock against a second instance: {reason}"),
                    ),
                }
                app.title_bar_error = set_window_title_bar(creation_context).err();
                if let Some(error) = &app.title_bar_error {
                    app_log::info(app_log::Area::App, format!("Title bar: {error}"));
                }
            }
            Ok(Box::new(app))
        }),
    )
}

/// Heading with arrow that opens and closes by click; `true` after one click. The arrow is
/// drawn because the font of the app does not contain triangles.
fn fold_heading(
    ui: &mut egui::Ui,
    text: egui::RichText,
    collapsed: bool,
    id_source: impl egui::AsIdSalt,
) -> bool {
    let row = ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter().add(egui::Shape::convex_polygon(
            fold_arrow(rect, collapsed).to_vec(),
            ui.visuals().strong_text_color(),
            egui::Stroke::NONE,
        ));
        ui.label(text);
    });
    ui.interact(
        row.response.rect,
        ui.scope_id().with(id_source),
        egui::Sense::click(),
    )
    .on_hover_text(if collapsed {
        tr!("Aufklappen", "Expand")
    } else {
        tr!("Zuklappen", "Collapse")
    })
    .clicked()
}

/// Vertices of the arrow of a group heading in `rect`: folded to the right, folded down.
fn fold_arrow(rect: egui::Rect, collapsed: bool) -> [egui::Pos2; 3] {
    let rect = rect.shrink(2.0);
    if collapsed {
        [rect.left_top(), rect.right_center(), rect.left_bottom()]
    } else {
        [rect.left_top(), rect.right_top(), rect.center_bottom()]
    }
}

/// Duration of one flashing half of the REC lamp in seconds.
const REC_BLINK_HALF: f64 = 1.0;

/// `true` in the bright half of the flashing clock; `time` is the egui time in seconds.
fn rec_led_lit(time: f64) -> bool {
    time.rem_euclid(2.0 * REC_BLINK_HALF) < REC_BLINK_HALF
}

/// Headline of a day in history, such as “Saturday, 06-12-2026”; today begins with “Today”.
fn history_day_heading(
    time: Option<output_folder::LocalTime>,
    today: Option<output_folder::LocalTime>,
) -> String {
    let weekdays: [&str; 7] = if crate::i18n::is_english() {
        [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ]
    } else {
        [
            "Sonntag",
            "Montag",
            "Dienstag",
            "Mittwoch",
            "Donnerstag",
            "Freitag",
            "Samstag",
        ]
    };
    let Some(time) = time else {
        return tr!("Datum unbekannt", "Date unknown").into();
    };
    let same_day = today.is_some_and(|today| {
        (today.year, today.month, today.day) == (time.year, time.month, time.day)
    });
    let weekday = if same_day {
        tr!("Heute", "Today")
    } else {
        weekdays
            .get(usize::from(time.weekday))
            .copied()
            .unwrap_or("")
    };
    format!(
        "{weekday}, {:02}-{:02}-{:04}",
        time.day, time.month, time.year
    )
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
mod ui_tests;
