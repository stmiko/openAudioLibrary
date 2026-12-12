//! openAudioLibrary records audio from its embedded web player's `WebView2` process tree on
//! Windows and saves it as WAV or FLAC. The app also provides a history, a task list and a
//! conversion page.

#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

use eframe::egui;
use std::path::PathBuf;

mod app_log;
#[cfg(target_os = "windows")]
mod audio_tags;
#[cfg(target_os = "windows")]
mod automatic_recording;
#[cfg(target_os = "windows")]
mod browse_view;
#[cfg(target_os = "windows")]
mod convert;
#[cfg(target_os = "windows")]
mod details_view;
#[cfg(target_os = "windows")]
mod dropouts;
#[cfg(target_os = "windows")]
mod exclusive_webview;
#[cfg(target_os = "windows")]
mod file_dialog;
#[cfg(target_os = "windows")]
mod flac;
#[cfg(target_os = "windows")]
mod gap_log;
#[cfg(target_os = "windows")]
mod gap_repair;
#[cfg(target_os = "windows")]
mod history_covers;
#[cfg(target_os = "windows")]
mod history_store;
#[cfg(target_os = "windows")]
mod https;
mod i18n;
#[cfg(target_os = "windows")]
mod keep_awake;
#[cfg(target_os = "windows")]
mod level_view;
mod log_file;
#[cfg(target_os = "windows")]
mod numeric;
#[cfg(target_os = "windows")]
mod output_folder;
#[cfg(target_os = "windows")]
mod output_mute;
#[cfg(target_os = "windows")]
mod pcm_file;
#[cfg(target_os = "windows")]
mod play_file;
#[cfg(target_os = "windows")]
mod playback;
#[cfg(target_os = "windows")]
mod power_action;
mod process_capture;
#[cfg(target_os = "windows")]
pub mod process_loopback;
#[cfg(target_os = "windows")]
mod recording_profile;
#[cfg(target_os = "windows")]
mod recording_report;
#[cfg(target_os = "windows")]
mod safe_fs;
#[cfg(target_os = "windows")]
mod single_instance;
#[cfg(target_os = "windows")]
mod tag_editor;
#[cfg(target_os = "windows")]
mod take;
#[cfg(target_os = "windows")]
mod task_store;
mod tracks;
#[cfg(target_os = "windows")]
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
const USER_ABORT: &str = "Vom Benutzer abgebrochen";
/// State of a paused task in the list.
const PAUSED: &str = "Pausiert";
/// Reason from `slot_not_ready`, if already a track is recorded.
#[cfg(target_os = "windows")]
fn slot_busy() -> &'static str {
    tr!(
        "Eine automatische Aufnahme läuft bereits.",
        "An automatic recording is already running."
    )
}
/// Reason if Windows does not report a default output device.
#[cfg(target_os = "windows")]
fn no_audio_output() -> &'static str {
    tr!(
        "Kein Audio-Ausgabegerät vorhanden – Aufnahme nicht möglich.",
        "No audio output device – recording is not possible."
    )
}
/// State of a task whose file has gaps in the music.
#[cfg(target_os = "windows")]
fn gap_label() -> &'static str {
    tr!("Lücke – prüfen", "Gap – check")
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

    /// Signs in “Segoe Fluent Icons” or “Segoe MDL2 Assets”.
    fn symbol(self) -> &'static str {
        match self {
            TaskAction::Record => "\u{E7C8}",
            TaskAction::Paused => "\u{E769}",
            TaskAction::Queued | TaskAction::Play => "\u{E768}",
            TaskAction::Reset => "\u{E7A7}",
            TaskAction::Restart => "\u{E72C}",
            TaskAction::Remove => "\u{E74D}",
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
#[cfg(target_os = "windows")]
const HISTORY_COVER: f32 = 76.0;

/// Edge length of the covers in the recording list, matching the line height.
#[cfg(target_os = "windows")]
const TASK_COVER: f32 = 36.0;

/// Cover with round corners, otherwise an empty field with a note.
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
const HISTORY_FILE_CHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// Width of the “Duration” column in the task table.
const DURATION_COLUMN: f32 = 52.0;
/// Red dot before the track that is currently being recorded.
const RECORDING_DOT: egui::Color32 = egui::Color32::from_rgb(236, 92, 84);

/// Gaps in the music that the ongoing recording has reported so far.
#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy, PartialEq)]
struct LiveGaps {
    count: u32,
    frames: u64,
    /// Place the last gap in the track, seconds.
    last_at: f64,
}

/// Note on ongoing recording with gap. `repeat` means that the recording is already the
/// automatic repetition.
#[cfg(target_os = "windows")]
fn live_gap_text(live: &LiveGaps, repeat: bool) -> String {
    trf!(
        "Lücke in der laufenden Aufnahme erkannt: {} {}, zusammen {} ms, zuletzt bei etwa {} im Titel. {}",
        "Gap detected in the running recording: {} {}, {} ms in total, last at about {} in the track. {}",
        live.count,
        if live.count == 1 { tr!("Lücke", "gap") } else { tr!("Lücken", "gaps") },
        live.frames * 1000 / u64::from(process_capture::SAMPLE_RATE),
        clock(live.last_at),
        if repeat {
            tr!(
                "Das ist bereits die Wiederholung. Die App füllt die Stelle aus der ersten Aufnahme, wenn beide dort übereinstimmen; sonst bleibt der Titel zur Prüfung in den Aufgaben.",
                "This is already the repetition. The app fills the spot from the first recording if both match there; otherwise the track stays in the tasks for checking."
            )
        } else {
            tr!(
                "Nach dem Titel prüft die App die Datei und nimmt ihn bei einer Lücke in der Musik einmal neu auf.",
                "After the track the app checks the file and records it once more if the music has a gap."
            )
        }
    )
}

/// Note for the task row to the gaps of a recording. `gaps_end` is the end of the last gap
/// as a WAV frame, `trim` the cut-off lead; this results in the location in the track.
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
const UNMUTE_HOLD: std::time::Duration = std::time::Duration::from_secs(5);

/// Restore sound when the player reports “Paused” or `UNMUTE_HOLD` expires. Other states are
/// inconclusive because the player can start the next track automatically (observed after 67
/// ms).
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
fn playback_not_paused() -> &'static str {
    tr!(
        "Wiedergabe zuerst pausieren und auf den Webplayer warten.",
        "Pause the playback first and wait for the web player."
    )
}
/// This is how long a launch waits after the app has stopped the web player. Measured on
/// 07-12-2026: From command to condition “Paused” 0.92 s (12:33:06.188 to 12:33:07.112)
/// elapsed.
#[cfg(target_os = "windows")]
const PAUSE_BEFORE_START: std::time::Duration = std::time::Duration::from_secs(5);
/// Start automatic recording, which waits until the web player stopped by the app reports
/// paused.
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
const AUDIO_OUTPUT_CHECK: std::time::Duration = std::time::Duration::from_secs(3);
/// Horizontal location of a parked web view in the window, in physical pixels: far to the
/// right of any client area. The measurement for the hidden start after a navigation ran
/// with this value.
#[cfg(target_os = "windows")]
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
const CAPTION_ICONS: &str = "windows_caption_icons";

/// Seconds as `m:ss`, rounded to full seconds.
#[cfg(target_os = "windows")]
fn clock_text(seconds: f64) -> String {
    let total = numeric::saturating_u64(seconds.round());
    format!("{}:{:02}", total / 60, total % 60)
}

/// Location of web view in physical pixels. Shown it fills `rect`; parked it keeps the size
/// so that the page is unchanged, and is at [`PARKED_X`].
#[cfg(target_os = "windows")]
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

#[derive(Clone, Copy, PartialEq, Eq)]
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
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct FirstTake {
    /// Published file; it remains unchanged.
    path: PathBuf,
    /// Gaps in frames of this file if all are individually known.
    gaps: Option<Vec<process_capture::Gap>>,
    /// Of these, the places that were only recognized by the content.
    silences: Vec<process_capture::Gap>,
}

/// Gaps behind the cut-off lead `trim`, in frames of the output.
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
fn in_music(gaps: &[process_capture::Gap], trim: Option<u64>) -> Vec<process_capture::Gap> {
    let first = trim.unwrap_or(0);
    gaps.iter()
        .filter(|gap| gap.start + gap.frames > first)
        .copied()
        .collect()
}

/// Warning about abrupt silence, which only shows the contents of the file; maximum eight
/// digits individually.
#[cfg(target_os = "windows")]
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
        "Abrupte Stille in der Musik, von Windows nicht als Lücke gemeldet: {} {} ({})",
        "Abrupt silence in the music, not reported as a gap by Windows: {} {} ({})",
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
#[cfg(target_os = "windows")]
fn repair_and_output(
    wav: process_capture::SealedWav,
    plan: Option<&gap_repair::Plan>,
    output: impl FnOnce(process_capture::SealedWav) -> Result<OutputDone, String>,
) -> Result<OutputDone, String> {
    let repair = plan.map(|plan| plan.apply(wav.temp_path()));
    if let Some(gap_repair::Outcome::Damaged(error)) = repair {
        return Err(process_loopback::rejected(&error, wav));
    }
    output(wav).map(|done| OutputDone { repair, ..done })
}

/// Adds `tags` to the as yet unreleased WAV. An error does not change the result as long as
/// the file still contains `frames` frames readable afterwards; otherwise it will not be
/// published.
#[cfg(target_os = "windows")]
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
                    format!("Tags geschrieben: {}", wav.temp_path().display()),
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
                    format!("Tags der WAV nicht geschrieben: {error}"),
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
#[cfg(target_os = "windows")]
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
        format!("WAV veröffentlicht: {}", path.display()),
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
#[cfg(target_os = "windows")]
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
            format!("Zwischen-WAV nach der FLAC-Umwandlung nicht entfernt: {error}"),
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
            trf!(
                "WAV-Aufnahme konnte nicht gespeichert werden: {error}",
                "WAV recording could not be saved: {error}"
            )
        }),
        Err(error) => Err(trf!(
            "{error}; die WAV wurde nicht gespeichert",
            "{error}; the WAV was not saved"
        )),
    };
    match &saved_wav {
        Ok(path) => app_log::info(
            app_log::Area::Output,
            format!("WAV veröffentlicht: {}", path.display()),
        ),
        Err(error) => app_log::info(app_log::Area::Output, error),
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

#[cfg(target_os = "windows")]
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

#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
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

#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MediaOrigin {
    earliest: u64,
    latest: u64,
    samples: u64,
}

#[cfg(target_os = "windows")]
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

#[cfg(target_os = "windows")]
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
    reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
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
#[cfg(target_os = "windows")]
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
    reason = "Die Schalter sind unabhängige Zustände der Oberfläche, kein gemeinsamer Modus"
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
    #[cfg(target_os = "windows")]
    tasks_load_error: Option<String>,
    #[cfg(target_os = "windows")]
    task_outputs_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_outputs: task_store::Outputs,
    #[cfg(target_os = "windows")]
    task_outputs_error: Option<String>,
    /// Notes on expenses that have not been included in the history.
    #[cfg(target_os = "windows")]
    task_output_notes: task_store::Notes,
    /// Tracks that are automatically repeated once because of a gap in this session, with
    /// the first attempt.
    #[cfg(target_os = "windows")]
    gap_retries: std::collections::HashMap<String, FirstTake>,
    /// Gaps of this session for diagnosis.
    #[cfg(target_os = "windows")]
    gap_log: gap_log::GapLog,
    /// After the start, read the last stored recording for the signal level display.
    #[cfg(target_os = "windows")]
    last_take: Option<std::sync::mpsc::Receiver<Result<Option<take::Take>, String>>>,
    #[cfg(target_os = "windows")]
    take_cover: TakeCover,
    /// Track that could be started again in this session after `ClockMismatch`.
    #[cfg(target_os = "windows")]
    clock_retries: std::collections::HashSet<String>,
    #[cfg(target_os = "windows")]
    task_aborts_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_aborts: task_store::Aborts,
    #[cfg(target_os = "windows")]
    task_aborts_error: Option<String>,
    /// Durations of the queued track; `None` as a path if the file could not be read and is
    /// therefore not overwritten.
    #[cfg(target_os = "windows")]
    task_durations_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_durations: task_store::Durations,
    /// Playlist for each queued track for the subfolder; `None` as path as for the
    /// durations.
    #[cfg(target_os = "windows")]
    task_playlists_path: Option<PathBuf>,
    /// Paused tasks; automatic recording skips them.
    #[cfg(target_os = "windows")]
    task_paused_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_paused: task_store::Paused,
    #[cfg(target_os = "windows")]
    task_playlists: task_store::Playlists,
    /// Playlist of the last page analysis, if it was on a playlist.
    #[cfg(target_os = "windows")]
    selection_playlist: Option<tracks::Playlist>,
    /// Artist and album each queued track; `None` as a path as in the durations.
    #[cfg(target_os = "windows")]
    task_tags_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_tags: task_store::Tags,
    /// Folder of the cover images of queued track.
    #[cfg(target_os = "windows")]
    task_covers_dir: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    output_subfolders: output_folder::Subfolders,
    #[cfg(target_os = "windows")]
    output_subfolders_status: String,
    #[cfg(target_os = "windows")]
    history: Vec<history_store::Entry>,
    #[cfg(target_os = "windows")]
    history_error: Option<String>,
    #[cfg(target_os = "windows")]
    delete_request: Option<DeleteRequest>,
    /// Track ID of the running track, the cancellation of which still needs to be confirmed.
    #[cfg(target_os = "windows")]
    cancel_request: Option<String>,
    /// Track ID, which the user wants to record from the front; it comes before all other
    /// tracks once the discarded recording is finished.
    #[cfg(target_os = "windows")]
    restart_next: Option<String>,
    #[cfg(target_os = "windows")]
    history_status: String,
    /// Whether the files of the history still exist, at the time of checking; so not every
    /// redrawing every file is checked.
    #[cfg(target_os = "windows")]
    history_files: std::collections::HashMap<PathBuf, (bool, std::time::Instant)>,
    #[cfg(target_os = "windows")]
    history_covers: history_covers::HistoryCovers,
    /// Read missing information from the track pages.
    #[cfg(target_os = "windows")]
    details_view: Option<wry::WebView>,
    #[cfg(target_os = "windows")]
    details_queue: details_view::Queue,
    /// The view could not be opened; until the restart no more attempt.
    #[cfg(target_os = "windows")]
    details_failed: bool,
    #[cfg(target_os = "windows")]
    convert_page: convert::ConvertPage,
    #[cfg(target_os = "windows")]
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
    #[cfg(target_os = "windows")]
    title_bar_error: Option<String>,
    track_status: String,
    /// Feedback in the header with time; disappears after [`NOTICE_SECONDS`].
    notice: Option<(String, NoticeKind, std::time::Instant)>,
    /// Error of the last recording; is on the music page in the header until the user clicks
    /// it away or a new recording begins.
    recording_warning: Option<String>,
    /// Reason for cancellation per track ID for display in the task list; is not saved.
    #[cfg(target_os = "windows")]
    task_errors: std::collections::HashMap<String, String>,
    #[cfg(target_os = "windows")]
    output_folder: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    output_folder_status: String,
    /// Custom log folder. `None` uses `<output folder>\log`.
    #[cfg(target_os = "windows")]
    log_folder: Option<PathBuf>,
    /// folder of the running log file.
    #[cfg(target_os = "windows")]
    active_log_dir: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    log_folder_status: String,
    #[cfg(target_os = "windows")]
    output_format: Option<output_folder::OutputFormat>,
    #[cfg(target_os = "windows")]
    output_format_status: String,
    #[cfg(target_os = "windows")]
    /// User has dialed “quit as soon as finished”; the app closes when nothing is running
    /// anymore.
    close_after_recording: bool,
    /// What should happen after the last track; applies only to this session of the app and
    /// is not saved.
    #[cfg(target_os = "windows")]
    after_run: power_action::AfterRun,
    /// Whether Windows allows the sleep state is determined at startup.
    #[cfg(target_os = "windows")]
    hibernate_available: bool,
    /// Selected action and time at which it is executed.
    #[cfg(target_os = "windows")]
    power_countdown: Option<(power_action::AfterRun, std::time::Instant)>,
    /// Option “Keep PC and screen awake during recording”; saved.
    #[cfg(target_os = "windows")]
    keep_awake: bool,
    /// Whether the app keeps Windows up right now.
    #[cfg(target_os = "windows")]
    keep_awake_active: bool,
    /// Ask them when they are finished.
    close_prompt: bool,
    /// User has dialed “End Immediately”; closing is no longer stopped.
    close_now: bool,
    /// Web player with track recognition and recording.
    #[cfg(target_os = "windows")]
    slot: PlayerSlot,
    /// Muting of the output device during recordings.
    #[cfg(target_os = "windows")]
    output_mute: Option<output_mute::Muted>,
    #[cfg(target_os = "windows")]
    output_mute_failed: bool,
    #[cfg(target_os = "windows")]
    output_mute_checked: Option<std::time::Instant>,
    /// Until then, the device remains muted after a recording, as long as the web player
    /// does not report "Paused".
    #[cfg(target_os = "windows")]
    unmute_hold: Option<std::time::Instant>,
    /// Reason if Windows does not report a default output device; then all recordings are
    /// locked.
    #[cfg(target_os = "windows")]
    audio_output_error: Option<String>,
    /// Time of last check on an output device.
    #[cfg(target_os = "windows")]
    audio_output_checked: std::time::Instant,
    /// Diagnosis: record without output device anyway, without muting. Only for this session
    /// of the app, not saved.
    #[cfg(target_os = "windows")]
    record_without_output: bool,
    /// The user listens to the automatic recording. Stay on over track and runs until the
    /// user turns it off again; it is only effective over `listening_now`. Not stored.
    #[cfg(target_os = "windows")]
    listening: bool,
    /// The task list is automatically recorded; the open tracks are edited one after the
    /// other.
    #[cfg(target_os = "windows")]
    automatic_session: bool,
    /// Group (album or playlist) to which the current session is limited; `Some(None)` for
    /// track without group, `None` for the whole list.
    #[cfg(target_os = "windows")]
    #[expect(
        clippy::option_option,
        reason = "Drei Fälle: ganze Liste, Titel ohne Gruppe, eine benannte Gruppe"
    )]
    session_group: Option<Option<String>>,
    /// Start waiting for the web player to stop.
    #[cfg(target_os = "windows")]
    pending_start: Option<PendingStart>,
    /// Track aborted in this session; they will not be started again.
    #[cfg(target_os = "windows")]
    session_skipped: std::collections::HashSet<String>,
    /// View to browse as long as the web player records. After that, it remains until the
    /// user leaves the music page or switches to the web player.
    #[cfg(target_os = "windows")]
    browse: Option<wry::WebView>,
    /// Page that the web player showed before the recording.
    #[cfg(target_os = "windows")]
    browse_address: String,
    /// Reason why there is no view to browse in this run.
    #[cfg(target_os = "windows")]
    browse_error: Option<String>,
}

/// The web player with its own profile, track recognition and recording. It runs in its own
/// browser process; only this process tree is recorded.
#[cfg(target_os = "windows")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Die Schalter sind unabhängige Zustände des Webplayers, kein gemeinsamer Modus"
)]
struct PlayerSlot {
    track_sender: std::sync::mpsc::Sender<Result<tracks::Message, String>>,
    track_receiver: std::sync::mpsc::Receiver<Result<tracks::Message, String>>,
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
    recording_environment:
        Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>,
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
    #[cfg(target_os = "windows")]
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

#[cfg(target_os = "windows")]
impl PlayerSlot {
    fn new() -> Self {
        let (track_sender, track_receiver) = std::sync::mpsc::channel();
        Self {
            track_sender,
            track_receiver,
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
            recording_format: None,
            conversion: None,
            pending_report: None,
            conversion_warning: None,
            output_note: None,
            capture_gaps: None,
            retitled: false,
            #[cfg(target_os = "windows")]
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
        let system_icons = std::env::var_os("WINDIR").and_then(|windows_dir| {
            let fonts = PathBuf::from(windows_dir).join("Fonts");
            ["SegoeIcons.ttf", "segmdl2.ttf"]
                .iter()
                .find_map(|name| std::fs::read(fonts.join(name)).ok())
        });
        if let Some(bytes) = system_icons {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                CAPTION_ICONS.to_owned(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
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
        reason = "Setzt jedes Feld des App-Zustands an einer Stelle"
    )]
    fn new(screenshot_path: Option<PathBuf>) -> Self {
        #[cfg(target_os = "windows")]
        let (output_folder, output_folder_status) = match output_folder::load() {
            Ok(folder) => (folder, String::new()),
            Err(error) => (
                None,
                trf!(
                    "Ausgabeordner konnte nicht geladen werden: {error}",
                    "Output folder could not be loaded: {error}"
                ),
            ),
        };
        #[cfg(target_os = "windows")]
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
        #[cfg(target_os = "windows")]
        let (output_format, output_format_status) = match output_folder::load_format() {
            Ok(format) => (Some(format), String::new()),
            Err(error) => (
                None,
                trf!(
                    "Ausgabeformat konnte nicht geladen werden: {error}",
                    "Output format could not be loaded: {error}"
                ),
            ),
        };
        #[cfg(target_os = "windows")]
        let (tasks, tasks_load_error) = match task_store::load() {
            Ok(tasks) => (tasks, None),
            Err(error) => (
                Vec::new(),
                Some(trf!(
                    "Aufgabenliste konnte nicht geladen werden: {error}",
                    "Task list could not be loaded: {error}"
                )),
            ),
        };
        #[cfg(target_os = "windows")]
        let (task_outputs_path, task_outputs, task_outputs_error) = match task_store::outputs_path()
            .and_then(|path| task_store::load_outputs(&path).map(|outputs| (path, outputs)))
        {
            Ok((path, outputs)) => (Some(path), outputs, None),
            Err(error) => (
                None,
                task_store::Outputs::new(),
                Some(trf!(
                    "Aufgabenausgaben konnten nicht geladen werden: {error}",
                    "Task outputs could not be loaded: {error}"
                )),
            ),
        };
        #[cfg(target_os = "windows")]
        let task_output_notes = task_store::notes_path()
            .and_then(|path| task_store::load_notes(&path))
            .unwrap_or_else(|error| {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Hinweise zu Aufgabenausgaben nicht geladen: {error}"),
                );
                task_store::Notes::new()
            });
        #[cfg(target_os = "windows")]
        let (task_aborts_path, task_aborts, task_aborts_error) = match task_store::aborts_path()
            .and_then(|path| task_store::load_aborts(&path).map(|aborts| (path, aborts)))
        {
            Ok((path, aborts)) => (Some(path), aborts, None),
            Err(error) => {
                let message = trf!(
                    "Abbruchdiagnosen konnten nicht geladen werden: {error}",
                    "Abort diagnoses could not be loaded: {error}"
                );
                app_log::info(app_log::Area::Tasks, &message);
                (None, task_store::Aborts::new(), Some(message))
            }
        };
        #[cfg(target_os = "windows")]
        let (task_durations_path, task_durations) = match task_store::durations_path()
            .and_then(|path| task_store::load_durations(&path).map(|durations| (path, durations)))
        {
            Ok((path, durations)) => (Some(path), durations),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Laufzeiten der Aufgaben konnten nicht geladen werden: {error}"),
                );
                (None, task_store::Durations::new())
            }
        };
        #[cfg(target_os = "windows")]
        let (task_playlists_path, task_playlists) = match task_store::playlists_path()
            .and_then(|path| task_store::load_playlists(&path).map(|playlists| (path, playlists)))
        {
            Ok((path, playlists)) => (Some(path), playlists),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Playlists der Aufgaben konnten nicht geladen werden: {error}"),
                );
                (None, task_store::Playlists::new())
            }
        };
        #[cfg(target_os = "windows")]
        let (task_paused_path, task_paused) = match task_store::paused_path()
            .and_then(|path| task_store::load_paused(&path).map(|paused| (path, paused)))
        {
            Ok((path, paused)) => (Some(path), paused),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Pausierte Aufgaben konnten nicht geladen werden: {error}"),
                );
                (None, task_store::Paused::new())
            }
        };
        #[cfg(target_os = "windows")]
        let (task_tags_path, task_tags) = match task_store::tags_path()
            .and_then(|path| task_store::load_tags(&path).map(|tags| (path, tags)))
        {
            Ok((path, tags)) => (Some(path), tags),
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("Titelangaben der Aufgaben konnten nicht geladen werden: {error}"),
                );
                (None, task_store::Tags::new())
            }
        };
        #[cfg(target_os = "windows")]
        let (output_subfolders, output_subfolders_status) = match output_folder::load_subfolders() {
            Ok(subfolders) => (subfolders, String::new()),
            Err(error) => {
                let message = trf!(
                    "Unterordner-Einstellung konnte nicht geladen werden: {error}. Es werden keine Unterordner angelegt.",
                    "Subfolder setting could not be loaded: {error}. No subfolders are created."
                );
                app_log::info(app_log::Area::Output, &message);
                (output_folder::Subfolders::default(), message)
            }
        };
        #[cfg(target_os = "windows")]
        let audio_output_error = output_mute::output_device_present().err();
        #[cfg(target_os = "windows")]
        if let Some(error) = &audio_output_error {
            app_log::info(
                app_log::Area::Recording,
                format!("{} ({error})", no_audio_output()),
            );
        }
        #[cfg(target_os = "windows")]
        let keep_awake = keep_awake::load().unwrap_or_else(|error| {
            app_log::info(
                app_log::Area::App,
                format!("Einstellung „wach halten“ nicht geladen: {error}; sie ist aus"),
            );
            false
        });
        #[cfg(target_os = "windows")]
        let (history, history_error) = match history_store::load() {
            Ok(history) => (history, None),
            Err(error) => (
                Vec::new(),
                Some(trf!(
                    "Verlauf konnte nicht geladen werden: {error}",
                    "History could not be loaded: {error}"
                )),
            ),
        };

        // After a crash during a recording, the output device can still be muted.
        #[cfg(target_os = "windows")]
        let mute_status = match output_mute::state_file()
            .map_err(|error| error.to_string())
            .and_then(|file| output_mute::restore_pending(&file))
        {
            Ok(true) => {
                app_log::info(
                    app_log::Area::Recording,
                    "Stummschaltung des Ausgabegeräts aus der letzten Sitzung aufgehoben",
                );
                String::new()
            }
            Ok(false) => String::new(),
            Err(error) => {
                let message = trf!(
                    "Stummschaltung des Ausgabegeräts aus der letzten Sitzung nicht aufgehoben: {error}",
                    "Muting of the output device from the last session not lifted: {error}"
                );
                app_log::info(app_log::Area::Recording, &message);
                message
            }
        };
        #[cfg(not(target_os = "windows"))]
        let mute_status = String::new();
        #[cfg(not(target_os = "windows"))]
        let tasks = Vec::new();
        #[cfg(target_os = "windows")]
        {
            use app_log::Area;
            match &output_folder {
                Some(folder) => {
                    app_log::debug(Area::Output, format!("Ausgabeordner: {}", folder.display()));
                }
                None if output_folder_status.is_empty() => {
                    app_log::debug(Area::Output, "Kein Ausgabeordner festgelegt");
                }
                None => app_log::info(Area::Output, &output_folder_status),
            }
            match output_format {
                Some(format) => {
                    app_log::debug(Area::Output, format!("Ausgabeformat: {}", format.label()));
                }
                None => app_log::info(Area::Output, &output_format_status),
            }
            match &tasks_load_error {
                Some(error) => app_log::info(Area::Tasks, error),
                None => app_log::info(Area::Tasks, format!("{} Aufgaben geladen", tasks.len())),
            }
            if let Some(error) = &task_outputs_error {
                app_log::info(Area::Tasks, error);
            }
            match &history_error {
                Some(error) => app_log::info(Area::History, error),
                None => app_log::debug(
                    Area::History,
                    format!("{} Verlaufseinträge geladen", history.len()),
                ),
            }

            app_log::info(Area::Recognition, "Titelerkennung beim Start eingeschaltet");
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
            #[cfg(target_os = "windows")]
            tasks_load_error,
            #[cfg(target_os = "windows")]
            task_outputs_path,
            #[cfg(target_os = "windows")]
            task_outputs,
            #[cfg(target_os = "windows")]
            task_outputs_error,
            #[cfg(target_os = "windows")]
            task_output_notes,
            #[cfg(target_os = "windows")]
            gap_retries: std::collections::HashMap::new(),
            #[cfg(target_os = "windows")]
            last_take: None,
            #[cfg(target_os = "windows")]
            take_cover: TakeCover::default(),
            #[cfg(target_os = "windows")]
            gap_log: gap_log::GapLog::default(),
            #[cfg(target_os = "windows")]
            clock_retries: std::collections::HashSet::new(),
            #[cfg(target_os = "windows")]
            task_aborts_path,
            #[cfg(target_os = "windows")]
            task_aborts,
            #[cfg(target_os = "windows")]
            task_aborts_error,
            #[cfg(target_os = "windows")]
            task_durations_path,
            #[cfg(target_os = "windows")]
            task_durations,
            #[cfg(target_os = "windows")]
            task_playlists_path,
            #[cfg(target_os = "windows")]
            task_playlists,
            #[cfg(target_os = "windows")]
            task_paused_path,
            #[cfg(target_os = "windows")]
            task_paused,
            #[cfg(target_os = "windows")]
            selection_playlist: None,
            #[cfg(target_os = "windows")]
            task_tags_path,
            #[cfg(target_os = "windows")]
            task_tags,
            #[cfg(target_os = "windows")]
            task_covers_dir: task_store::covers_dir().ok(),
            #[cfg(target_os = "windows")]
            output_subfolders,
            #[cfg(target_os = "windows")]
            output_subfolders_status,
            #[cfg(target_os = "windows")]
            history,
            #[cfg(target_os = "windows")]
            history_error,
            #[cfg(target_os = "windows")]
            delete_request: None,
            #[cfg(target_os = "windows")]
            cancel_request: None,
            #[cfg(target_os = "windows")]
            restart_next: None,
            #[cfg(target_os = "windows")]
            history_status: String::new(),
            #[cfg(target_os = "windows")]
            history_files: std::collections::HashMap::new(),
            #[cfg(target_os = "windows")]
            history_covers: history_covers::HistoryCovers::default(),
            #[cfg(target_os = "windows")]
            details_view: None,
            #[cfg(target_os = "windows")]
            details_queue: details_view::Queue::default(),
            #[cfg(target_os = "windows")]
            details_failed: false,
            #[cfg(target_os = "windows")]
            convert_page: convert::ConvertPage::default(),
            #[cfg(target_os = "windows")]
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
            #[cfg(target_os = "windows")]
            title_bar_error: None,
            track_status: mute_status,
            notice: None,
            recording_warning: None,
            #[cfg(target_os = "windows")]
            task_errors: std::collections::HashMap::new(),
            #[cfg(target_os = "windows")]
            output_folder,
            #[cfg(target_os = "windows")]
            output_folder_status,
            #[cfg(target_os = "windows")]
            log_folder,
            #[cfg(target_os = "windows")]
            active_log_dir: None,
            #[cfg(target_os = "windows")]
            log_folder_status,
            #[cfg(target_os = "windows")]
            output_format,
            #[cfg(target_os = "windows")]
            output_format_status,
            #[cfg(target_os = "windows")]
            close_after_recording: false,
            #[cfg(target_os = "windows")]
            after_run: power_action::AfterRun::Nothing,
            #[cfg(target_os = "windows")]
            hibernate_available: power_action::hibernate_available(),
            #[cfg(target_os = "windows")]
            power_countdown: None,
            #[cfg(target_os = "windows")]
            keep_awake,
            #[cfg(target_os = "windows")]
            keep_awake_active: false,
            close_prompt: false,
            close_now: false,
            #[cfg(target_os = "windows")]
            slot: PlayerSlot::new(),
            #[cfg(target_os = "windows")]
            output_mute: None,
            #[cfg(target_os = "windows")]
            output_mute_failed: false,
            #[cfg(target_os = "windows")]
            output_mute_checked: None,
            #[cfg(target_os = "windows")]
            unmute_hold: None,
            #[cfg(target_os = "windows")]
            audio_output_error,
            #[cfg(target_os = "windows")]
            audio_output_checked: std::time::Instant::now(),
            #[cfg(target_os = "windows")]
            record_without_output: false,
            #[cfg(target_os = "windows")]
            listening: false,
            #[cfg(target_os = "windows")]
            automatic_session: false,
            #[cfg(target_os = "windows")]
            session_group: None,
            #[cfg(target_os = "windows")]
            pending_start: None,
            #[cfg(target_os = "windows")]
            session_skipped: std::collections::HashSet::new(),
            #[cfg(target_os = "windows")]
            browse: None,
            #[cfg(target_os = "windows")]
            browse_address: browse_view::HOME.to_owned(),
            #[cfg(target_os = "windows")]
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
                        #[cfg(target_os = "windows")]
                        if page == Page::History && self.page != Page::History {
                            self.refresh_history();
                        }
                        if self.page != page {
                            app_log::debug(app_log::Area::App, format!("Seite: {label}"));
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
                                "Protokollfenster geöffnet"
                            } else {
                                "Protokollfenster geschlossen"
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
                        #[cfg(target_os = "windows")]
                        if let Some(error) = &self.title_bar_error {
                            ui.colored_label(
                                egui::Color32::from_rgb(245, 181, 109),
                                trf!("Titelleiste: {error}", "Title bar: {error}"),
                            );
                        }
                        // A running recording shows the flashing REC light instead of a
                        // text.
                        #[cfg(target_os = "windows")]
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
                        #[cfg(not(target_os = "windows"))]
                        let status = Some(tr!("Bereit", "Ready"));
                        match status {
                            Some(status) => {
                                ui.label(status);
                            }
                            #[cfg(target_os = "windows")]
                            None => {
                                Self::render_rec_led(ui);
                            }
                            #[cfg(not(target_os = "windows"))]
                            None => {}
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
        #[cfg(target_os = "windows")]
        if self.page != Page::TagEditor {
            self.tag_editor_page.stop_playback("Seite verlassen");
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

    fn render_music(&mut self, ui: &mut egui::Ui) {
        egui::Frame::default()
            .fill(SIDEBAR)
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    #[cfg(target_os = "windows")]
                    let recording = self.any_slot_recording();
                    #[cfg(not(target_os = "windows"))]
                    let recording = false;
                    #[cfg(target_os = "windows")]
                    let browsing = self.browse.is_some();
                    #[cfg(target_os = "windows")]
                    let ready = browsing || (self.slot.webview.is_some() && !recording);
                    #[cfg(not(target_os = "windows"))]
                    let ready = false;
                    for (label, tooltip, action) in [
                        (tr!("Start", "Home"), tr!("Webplayer-Startseite", "Web player start page"), "home"),
                        (tr!("Zurück", "Back"), tr!("Zurück", "Back"), "back"),
                        (tr!("Vorwärts", "Forward"), tr!("Vorwärts", "Forward"), "forward"),
                        (tr!("Neu laden", "Reload"), tr!("Neu laden", "Reload"), "reload"),
                    ] {
                        if ui
                            .add_enabled(ready, egui::Button::new(label))
                            .on_hover_text(tooltip)
                            .on_disabled_hover_text(if recording {
                                tr!(
                                    "Während einer Aufnahme gesperrt, sonst bricht die Wiedergabe ab.",
                                    "Locked during a recording, otherwise playback stops."
                                )
                            } else {
                                tooltip
                            })
                            .clicked()
                        {
                            // egui 0.38 (context.rs, `FAKE_PRIMARY_CLICKED`) also reports a
                            // click for spacebar or input on the focused button and for a
                            // click request of the operating aids.
                            let source = if ui.input(|input| input.pointer.any_click()) {
                                "Maus"
                            } else {
                                "Tastatur oder Bedienungshilfe"
                            };
                            app_log::debug(
                                app_log::Area::Webplayer,
                                format!("Knopf „{label}“ ausgelöst über {source}"),
                            );
                            self.browser_action(action);
                        }
                    }
                    #[cfg(target_os = "windows")]
                    if browsing {
                        self.render_browse_hint(ui);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.render_recognition_toggle(ui);
                    });
                });
            });
        #[cfg(target_os = "windows")]
        if !self.slot.recording_status.is_empty() {
            ui.label(&self.slot.recording_status);
        }
        if !self.track_status.is_empty() {
            ui.label(&self.track_status);
        }
        let rect = ui.available_rect_before_wrap();
        #[cfg(target_os = "windows")]
        {
            self.slot.webview_rect = Some(rect);
        }
        ui.painter()
            .rect_filled(rect, 4.0, egui::Color32::from_rgb(20, 20, 20));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.centered_and_justified(|ui| {
                let message = self.webview_placeholder();
                ui.label(
                    egui::RichText::new(message)
                        .size(22.0)
                        .color(egui::Color32::from_gray(190)),
                );
            });
        });
    }

    /// Text shown in place of the web player while it is not visible.
    #[cfg(target_os = "windows")]
    fn webview_placeholder(&self) -> &str {
        if self.screenshot_path.is_some() {
            tr!(
                "Screenshot-Modus: Webplayer nicht gestartet.",
                "Screenshot mode: web player not started."
            )
        } else if self.slot.webview.is_some() && (self.selection_open || self.close_prompt) {
            // The web view is above all egui windows; as long as a dialogue is open,
            // it is therefore set aside.
            tr!(
                "Webplayer ausgeblendet, solange das Fenster offen ist.",
                "Web player hidden while the window is open."
            )
        } else {
            self.slot
                .webview_error
                .as_deref()
                .unwrap_or(tr!("Webplayer wird geladen …", "Loading web player …"))
        }
    }

    /// Text shown in place of the web player, which needs Windows.
    #[cfg(not(target_os = "windows"))]
    fn webview_placeholder(&self) -> &str {
        tr!(
            "Der eingebettete Webplayer ist nur unter Windows verfügbar.",
            "The embedded web player is only available on Windows."
        )
    }

    /// Note next to the navigation buttons, as long as the view is visible for browsing
    /// instead of the web player.
    #[cfg(target_os = "windows")]
    fn render_browse_hint(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        if self.automatic_active() {
            ui.label(
                egui::RichText::new(tr!(
                    "Aufnahme läuft: Stöbern und Hinzufügen möglich, Abspielen nicht",
                    "Recording: browsing and adding possible, playing not"
                ))
                .color(level_view::FAULT),
            );
        } else if ui
            .button(tr!("Zum Webplayer", "To the web player"))
            .on_hover_text(tr!(
                "Ansicht zum Stöbern schließen; im Webplayer lässt sich wieder abspielen",
                "Close the browsing view; the web player can play again"
            ))
            .clicked()
        {
            self.close_browse_view();
        }
    }

    #[cfg(target_os = "windows")]
    fn close_browse_view(&mut self) {
        if self.browse.take().is_some() {
            app_log::info(app_log::Area::Webplayer, "Ansicht zum Stöbern geschlossen");
        }
    }

    fn browser_action(&mut self, action: &str) {
        #[cfg(target_os = "windows")]
        if let Some(webview) = self.used_view() {
            let result = match action {
                "home" => webview.load_url(browse_view::HOME),
                "back" => webview.evaluate_script("history.back()"),
                "forward" => webview.evaluate_script("history.forward()"),
                "reload" => webview.evaluate_script("location.reload()"),
                _ => return,
            };
            app_log::debug(app_log::Area::Webplayer, format!("Navigation: {action}"));
            if let Err(error) = result {
                self.track_status = trf!(
                    "Webplayer-Navigation fehlgeschlagen: {error}",
                    "Web player navigation failed: {error}"
                );
                app_log::info(app_log::Area::Webplayer, &self.track_status);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = action;
    }

    fn start_analysis(&mut self) {
        self.analysis_id = self.analysis_id.wrapping_add(1);
        self.selection.clear();
        self.analysis_error.clear();
        self.selection_open = true;
        #[cfg(target_os = "windows")]
        {
            if let Some(webview) = self.used_view() {
                let script = format!(
                    "if (window.__audioLibraryAnalyze) window.__audioLibraryAnalyze({});",
                    self.analysis_id
                );
                match webview.evaluate_script(&script) {
                    Ok(()) => {
                        self.analysis_started = Some(std::time::Instant::now());
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Seitenanalyse {} gestartet", self.analysis_id),
                        );
                    }
                    Err(error) => {
                        self.analysis_started = None;
                        self.analysis_error = trf!(
                            "Analyse konnte nicht gestartet werden: {error}",
                            "Analysis could not be started: {error}"
                        );
                        app_log::info(app_log::Area::Recognition, &self.analysis_error);
                    }
                }
            } else {
                self.analysis_started = None;
                self.analysis_error = tr!(
                    "Webplayer ist nicht verfügbar.",
                    "Web player is not available."
                )
                .into();
                app_log::info(app_log::Area::Recognition, &self.analysis_error);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.analysis_error = tr!(
                "Webplayer ist nur unter Windows verfügbar.",
                "Web player is only available on Windows."
            )
            .into();
        }
    }

    /// Name of the playlist or album under which `id` was queued.
    fn task_group(&self, id: &str) -> Option<&str> {
        #[cfg(target_os = "windows")]
        return self.task_playlists.get(id).map(String::as_str);
        #[cfg(not(target_os = "windows"))]
        {
            let _ = id;
            None
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
    )]
    fn render_tasks(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        self.history_covers.poll(ui.ctx());
        #[cfg(target_os = "windows")]
        if let Some(error) = &self.tasks_load_error {
            ui.heading(tr!("Aufnahmen", "Recordings"));
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            Self::render_recording_card(ui, &self.recording_card());
            return;
        }
        if self.tasks.is_empty() {
            // After the last track, the list is empty; its signal levels remain.
            #[cfg(target_os = "windows")]
            Self::render_recording_card(ui, &self.recording_card());
            #[cfg(target_os = "windows")]
            {
                ui.checkbox(
                    &mut self.show_task_diagnostics,
                    tr!("Diagnose anzeigen", "Show diagnostics"),
                );
                if self.show_task_diagnostics {
                    self.render_gap_diagnostics(ui);
                }
            }
            Self::render_empty_state(
                ui,
                tr!("Keine aktiven Aufgaben", "No active tasks"),
                tr!(
                    "Füge Titel aus dem Webplayer hinzu.",
                    "Add tracks from the web player."
                ),
            );
            return;
        }
        ui.heading(tr!("Aufnahmen", "Recordings"));
        #[cfg(target_os = "windows")]
        {
            self.render_audio_output_warning(ui);
            if let Some(error) = &self.task_outputs_error {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
            if let Some(error) = &self.task_aborts_error {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
            ui.horizontal(|ui| {
                if self.automatic_active() {
                    if ui
                        .button(tr!(
                            "Automatische Aufnahme abbrechen",
                            "Cancel automatic recording"
                        ))
                        .clicked()
                    {
                        self.abort_all_automatic(USER_ABORT);
                    }
                } else if ui
                    .add_enabled(
                        !self.audio_output_blocks(),
                        egui::Button::new(tr!("Liste abarbeiten", "Work through list")),
                    )
                    .clicked()
                {
                    self.session_group = None;
                    self.start_automatic_recording(None);
                }
                self.render_listen_button(ui);
                ui.add_space(16.0);
                self.render_after_run_choice(ui);
                ui.add_space(16.0);
                self.render_keep_awake_choice(ui);
            });
            if !self.automatic_active()
                && self
                    .tasks
                    .iter()
                    .any(|track| self.task_outputs.contains_key(&track.id))
                && ui
                    .button(tr!(
                        "Aufgenommene Titel erneut vormerken",
                        "Queue recorded tracks again"
                    ))
                    .clicked()
            {
                self.retry_unverified_tasks();
            }
            if self
                .tasks
                .iter()
                .any(|track| self.task_output_notes.contains_key(&track.id))
            {
                ui.label(
                    egui::RichText::new(trf!(
                        "„{}“: Die Datei ist gespeichert, enthält aber eine Lücke \
                         (kurz mit Stille aufgefüllt). Solche Titel bleiben zur Prüfung hier und \
                         kommen nicht in den Verlauf. Einzelheiten beim Überfahren; \
                         „Zurücksetzen“ und neu aufnehmen ergibt eine neue Datei.",
                        "“{}”: The file is saved but contains a gap (briefly filled with \
                         silence). Such tracks stay here for checking and do not go to the \
                         history. Details on hover; “Reset” and recording again gives a new file.",
                        gap_label()
                    ))
                    .color(MUTED),
                );
            }
        }
        if !self.track_status.is_empty() {
            ui.label(&self.track_status);
        }
        // Web player observations and back calculations are diagnoses; they only appear on
        // request.
        ui.checkbox(
            &mut self.show_task_diagnostics,
            tr!("Diagnose anzeigen", "Show diagnostics"),
        );
        if self.show_task_diagnostics {
            #[cfg(target_os = "windows")]
            self.render_gap_diagnostics(ui);
            #[cfg(target_os = "windows")]
            self.render_player_diagnostics(ui);
        }
        #[cfg(target_os = "windows")]
        {
            ui.add_space(6.0);
            Self::render_recording_card(ui, &self.recording_card());
        }
        ui.separator();
        #[cfg(target_os = "windows")]
        let mut start = None;
        #[cfg(target_os = "windows")]
        let mut reset: Option<String> = None;
        #[cfg(target_os = "windows")]
        let mut restart: Option<String> = None;
        let mut remove: Option<Vec<String>> = None;
        #[cfg(target_os = "windows")]
        let mut cancel: Option<String> = None;
        // Without ongoing recording, all tracks can be edited, while one recording all but
        // the current one.
        #[cfg(target_os = "windows")]
        let idle = !self.automatic_active();
        #[cfg(target_os = "windows")]
        let can_record = idle && !self.audio_output_blocks();
        #[cfg(target_os = "windows")]
        let mut pause: Option<String> = None;
        #[cfg(target_os = "windows")]
        let mut pause_selection: Option<(Vec<String>, bool)> = None;
        // Track that is currently being recorded.
        #[cfg(target_os = "windows")]
        let running: Vec<String> = self
            .slot
            .automatic_recording
            .iter()
            .map(|run| run.track().id.clone())
            .collect();
        #[cfg(not(target_os = "windows"))]
        let idle = true;
        #[cfg(not(target_os = "windows"))]
        let running: Vec<String> = Vec::new();
        let editable: Vec<String> = self
            .tasks
            .iter()
            .filter(|track| !running.contains(&track.id))
            .map(|track| track.id.clone())
            .collect();
        let tasks = &self.tasks;
        self.task_selection
            .retain(|id| tasks.iter().any(|track| &track.id == id) && !running.contains(id));
        #[cfg(target_os = "windows")]
        self.task_errors
            .retain(|id, _| tasks.iter().any(|track| &track.id == id));
        let selected = self.task_selection.len();
        // Progress of the line whose track is currently being recorded.
        #[cfg(target_os = "windows")]
        let recorded: Vec<(String, f64, f64)> =
            self.slot.recorded_track_progress().into_iter().collect();
        #[cfg(not(target_os = "windows"))]
        let recorded: Vec<(String, f64, f64)> = Vec::new();
        if !recorded.is_empty() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        // With a narrow window, the rear buttons slide into the next line.
        ui.horizontal_wrapped(|ui| {
            let mut all = !editable.is_empty() && selected == editable.len();
            if ui
                .add_enabled(
                    !editable.is_empty(),
                    egui::Checkbox::new(&mut all, tr!("Alle auswählen", "Select all")),
                )
                .changed()
            {
                self.task_selection = if all {
                    editable.iter().cloned().collect()
                } else {
                    std::collections::HashSet::new()
                };
            }
            if ui
                .add_enabled(
                    selected > 0,
                    egui::Button::new(trf!("Auswahl entfernen ({selected})", "Remove selection ({selected})")),
                )
                .clicked()
            {
                remove = Some(
                    self.tasks
                        .iter()
                        .filter(|track| self.task_selection.contains(&track.id))
                        .map(|track| track.id.clone())
                        .collect(),
                );
            }
            #[cfg(target_os = "windows")]
            for (label, hint, pausing) in [
                (
                    tr!("Auswahl pausieren", "Pause selection"),
                    tr!(
                        "Die automatische Aufnahme überspringt die ausgewählten Titel, bis sie fortgesetzt werden",
                        "Automatic recording skips the selected tracks until they are resumed"
                    ),
                    true,
                ),
                (
                    tr!("Auswahl fortsetzen", "Resume selection"),
                    tr!(
                        "Die automatische Aufnahme nimmt die ausgewählten pausierten Titel wieder auf",
                        "Automatic recording takes up the selected paused tracks again"
                    ),
                    false,
                ),
            ] {
                // The number only mentions the track on which something changes.
                let ids = self.pause_changes(&self.task_selection, pausing);
                if ui
                    .add_enabled(
                        !ids.is_empty(),
                        egui::Button::new(format!("{label} ({})", ids.len())),
                    )
                    .on_hover_text(hint)
                    .on_disabled_hover_text(hint)
                    .clicked()
                {
                    pause_selection = Some((ids, pausing));
                }
            }
            let everything = if idle {
                tr!("Alle entfernen", "Remove all")
            } else {
                tr!("Alle anderen entfernen", "Remove all others")
            };
            if ui
                .add_enabled(!editable.is_empty(), egui::Button::new(everything))
                .clicked()
            {
                remove = Some(editable.clone());
            }
        });
        // Tracks of the same playlist or album are under a common heading; without any
        // assignment, there is none.
        let grouped = self
            .tasks
            .iter()
            .any(|track| self.task_group(&track.id).is_some());
        let mut toggle_group: Option<String> = None;
        #[cfg(target_os = "windows")]
        let mut start_group: Option<Option<String>> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut previous_group: Option<Option<String>> = None;
            // Number per group in the order of the list; excluding groups, count through the
            // whole list.
            let mut numbers: std::collections::HashMap<Option<String>, usize> =
                std::collections::HashMap::new();
            for track in &self.tasks {
                let group = self.task_group(&track.id).map(str::to_owned);
                let number = {
                    let next = numbers.entry(group.clone()).or_insert(0);
                    *next += 1;
                    *next
                };
                let key = group.clone().unwrap_or_default();
                let collapsed = grouped && self.collapsed_task_groups.contains(&key);
                if grouped && previous_group.as_ref() != Some(&group) {
                    previous_group = Some(group.clone());
                    let count = self
                        .tasks
                        .iter()
                        .filter(|other| self.task_group(&other.id) == group.as_deref())
                        .count();
                    let label = format!(
                        "{} ({count})",
                        group
                            .as_deref()
                            .unwrap_or(tr!("Ohne Album oder Playlist", "Without album or playlist"))
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if fold_heading(
                            ui,
                            egui::RichText::new(label).strong(),
                            collapsed,
                            ("task_group", &key),
                        ) {
                            toggle_group = Some(key.clone());
                        }
                        #[cfg(target_os = "windows")]
                        {
                            let open = self.tasks.iter().any(|other| {
                                self.task_group(&other.id) == group.as_deref()
                                    && !self.task_outputs.contains_key(&other.id)
                                    && !self.task_paused.contains(&other.id)
                            });
                            let hint = if !idle {
                                tr!("Während der automatischen Aufnahme nicht möglich", "Not possible during automatic recording")
                            } else if open {
                                tr!("Die offenen Titel dieser Gruppe nacheinander aufnehmen", "Record the open tracks of this group one after another")
                            } else {
                                tr!("Keine offenen Titel in dieser Gruppe", "No open tracks in this group")
                            };
                            let hint = trf!("Gruppe aufnehmen\n{hint}", "Record group\n{hint}");
                            if ui
                                .add_enabled(can_record && open, TaskAction::Record.button(ui))
                                .on_hover_text(&hint)
                                .on_disabled_hover_text(&hint)
                                .clicked()
                            {
                                start_group = Some(group.clone());
                            }
                        }
                    });
                }
                // The running track remains visible so that its progress does not disappear.
                if collapsed && !running.contains(&track.id) {
                    continue;
                }
                #[cfg(target_os = "windows")]
                let output = self.task_outputs.get(&track.id).map(|path| {
                    (
                        path,
                        self.task_output_notes.get(&track.id).map(String::as_str),
                    )
                });
                #[cfg(not(target_os = "windows"))]
                let output: Option<(&PathBuf, Option<&str>)> = None;
                let removable = !running.contains(&track.id);
                ui.horizontal(|ui| {
                    let mut checked = self.task_selection.contains(&track.id);
                    if ui
                        .add_enabled(removable, egui::Checkbox::without_text(&mut checked))
                        .changed()
                    {
                        if checked {
                            self.task_selection.insert(track.id.clone());
                        } else {
                            self.task_selection.remove(&track.id);
                        }
                    }
                    // Fixed width, so that the buttons are also standing with two-digit
                    // numbers among each other.
                    ui.add_sized(
                        [32.0, ui.spacing().interact_size.y],
                        egui::Label::new(egui::RichText::new(format!("{number}.")).color(MUTED)),
                    );
                    #[cfg(target_os = "windows")]
                    {
                        let hint = TaskAction::Record.hint(if output.is_some() {
                            tr!("Bereits aufgenommen", "Already recorded")
                        } else if !idle {
                            tr!("Während der automatischen Aufnahme nicht möglich", "Not possible during automatic recording")
                        } else if !can_record {
                            no_audio_output()
                        } else {
                            tr!("Diesen Titel jetzt aufnehmen", "Record this track now")
                        });
                        if ui
                            .add_enabled(
                                output.is_none() && can_record,
                                TaskAction::Record.button(ui),
                            )
                            .on_hover_text(&hint)
                            .on_disabled_hover_text(&hint)
                            .clicked()
                        {
                            start = Some(track.id.clone());
                        }
                    }
                    #[cfg(target_os = "windows")]
                    {
                        // The icon shows the state of the track, the tooltip, which causes a
                        // click.
                        let paused = self.task_paused.contains(&track.id);
                        let (action, detail) = if paused {
                            (
                                TaskAction::Paused,
                                tr!("Wird nicht aufgenommen. Klick: fortsetzen, die automatische Aufnahme nimmt ihn wieder auf", "Not recorded. Click: resume, automatic recording takes it up again"),
                            )
                        } else if !removable {
                            (
                                TaskAction::Queued,
                                tr!("Wird gerade aufgenommen und lässt sich nicht pausieren", "Being recorded and cannot be paused"),
                            )
                        } else if output.is_some() {
                            (TaskAction::Queued, tr!("Bereits aufgenommen", "Already recorded"))
                        } else {
                            (
                                TaskAction::Queued,
                                tr!("Wird aufgenommen. Klick: pausieren, er wird übersprungen, bis er fortgesetzt wird", "Will be recorded. Click: pause, it is skipped until resumed"),
                            )
                        };
                        let hint = action.hint(detail);
                        if ui
                            .add_enabled(
                                removable && (paused || output.is_none()),
                                action.button(ui),
                            )
                            .on_hover_text(&hint)
                            .on_disabled_hover_text(&hint)
                            .clicked()
                        {
                            pause = Some(track.id.clone());
                        }
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let resettable = output.is_some()
                            || self.task_errors.contains_key(&track.id)
                            || self.task_aborts.contains_key(&track.id);
                        let recording = running.contains(&track.id);
                        let saving =
                            self.slot.conversion.is_some() || !self.automatic_session;
                        let action = if recording {
                            TaskAction::Restart
                        } else {
                            TaskAction::Reset
                        };
                        let hint = action.hint(if recording && saving {
                            tr!("Die Aufnahme wird gerade gespeichert", "The recording is being saved")
                        } else if recording {
                            tr!("Angefangene Aufnahme löschen und diesen Titel sofort neu aufnehmen", "Delete the started recording and record this track again now")
                        } else if resettable {
                            tr!("Wieder auf „Vorgemerkt“ setzen; vorhandene Dateien bleiben erhalten", "Set back to “Queued”; existing files are kept")
                        } else {
                            tr!("Die Aufgabe ist bereits vorgemerkt", "The task is already queued")
                        });
                        if ui
                            .add_enabled(
                                if recording { !saving } else { resettable },
                                action.button(ui),
                            )
                            .on_hover_text(&hint)
                            .on_disabled_hover_text(&hint)
                            .clicked()
                        {
                            if recording {
                                restart = Some(track.id.clone());
                            } else {
                                reset = Some(track.id.clone());
                            }
                        }
                    }
                    // The running track can be canceled as long as its recording is not
                    // already saved.
                    #[cfg(target_os = "windows")]
                    let cancellable = !removable && self.slot.conversion.is_none();
                    #[cfg(not(target_os = "windows"))]
                    let cancellable = false;
                    let hint = TaskAction::Remove.hint(if removable {
                        tr!("Aufgabe aus der Liste nehmen; Dateien bleiben erhalten", "Take the task off the list; files are kept")
                    } else if cancellable {
                        tr!("Aufnahme dieses Titels abbrechen; die angefangene Datei wird gelöscht, danach folgt der nächste Titel", "Cancel recording this track; the started file is deleted, then the next track follows")
                    } else {
                        tr!("Die Aufnahme wird gerade gespeichert und lässt sich nicht mehr abbrechen", "The recording is being saved and can no longer be cancelled")
                    });
                    if ui
                        .add_enabled(removable || cancellable, TaskAction::Remove.button(ui))
                        .on_hover_text(&hint)
                        .on_disabled_hover_text(&hint)
                        .clicked()
                    {
                        if removable {
                            remove = Some(vec![track.id.clone()]);
                        }
                        #[cfg(target_os = "windows")]
                        if cancellable {
                            cancel = Some(track.id.clone());
                        }
                    }
                    let progress = recorded
                        .iter()
                        .find(|(id, _, _)| *id == track.id)
                        .map(|(_, position, duration)| (*position, *duration));
                    #[cfg(target_os = "windows")]
                    let error = self.task_errors.get(&track.id).map(String::as_str);
                    #[cfg(not(target_os = "windows"))]
                    let error: Option<&str> = None;
                    #[cfg(target_os = "windows")]
                    let diagnosis = self.task_aborts.get(&track.id).filter(|_| {
                        output.is_none() && error.is_none() && !running.contains(&track.id)
                    });
                    #[cfg(target_os = "windows")]
                    let diagnosis =
                        diagnosis.map(|abort| (abort.summary(), abort.details(&track.id)));
                    #[cfg(target_os = "windows")]
                    let diagnosis = diagnosis
                        .as_ref()
                        .map(|(summary, details)| (*summary, details.as_str()));
                    #[cfg(not(target_os = "windows"))]
                    let diagnosis = None;
                    #[cfg(target_os = "windows")]
                    let length = self.task_durations.get(&track.id).copied();
                    #[cfg(not(target_os = "windows"))]
                    let length = None;
                    // Pauses are displayed like a state as long as nothing more important
                    // (recording, output, error) is pending.
                    #[cfg(target_os = "windows")]
                    let error = error.or_else(|| {
                        (self.task_paused.contains(&track.id) && output.is_none()).then_some(PAUSED)
                    });
                    #[cfg(target_os = "windows")]
                    let live_gap = self
                        .slot
                        .live_gaps
                        .as_ref()
                        .filter(|_| running.contains(&track.id))
                        .map(|live| live_gap_text(live, self.gap_retries.contains_key(&track.id)));
                    #[cfg(not(target_os = "windows"))]
                    let live_gap: Option<String> = None;
                    let progress = progress
                        .map(|(position, duration)| (position, duration, live_gap.as_deref()));
                    #[cfg(target_os = "windows")]
                    let details = track_about(self.task_tags.get(&track.id));
                    #[cfg(not(target_os = "windows"))]
                    let details: Option<String> = None;
                    #[cfg(target_os = "windows")]
                    {
                        let side = egui::vec2(TASK_COVER, TASK_COVER);
                        let (rect, _) = ui.allocate_exact_size(side, egui::Sense::hover());
                        let file = self
                            .task_covers_dir
                            .as_deref()
                            .and_then(|folder| task_store::cover_file(folder, &track.id).ok());
                        if ui.is_rect_visible(rect) {
                            let cover = file
                                .and_then(|file| self.history_covers.get(ui.ctx(), &file));
                            paint_cover(ui, rect, cover);
                        }
                    }
                    Self::render_task_row(
                        ui,
                        track,
                        output,
                        (length, details.as_deref()),
                        progress,
                        error,
                        diagnosis,
                    );
                });
            }
        });
        #[cfg(target_os = "windows")]
        if let Some(group) = start_group {
            self.start_group_recording(group);
        }
        if let Some(key) = toggle_group {
            if !self.collapsed_task_groups.remove(&key) {
                self.collapsed_task_groups.insert(key);
            }
        }
        #[cfg(target_os = "windows")]
        if let Some(id) = start {
            self.start_automatic_recording(Some(&id));
        }
        #[cfg(target_os = "windows")]
        if let Some(id) = reset {
            self.reset_task(&id);
        }
        #[cfg(target_os = "windows")]
        if let Some(id) = restart {
            self.restart_running_task(&id);
        }
        #[cfg(target_os = "windows")]
        if let Some(id) = pause {
            self.toggle_pause(&id);
        }
        #[cfg(target_os = "windows")]
        if let Some((ids, pausing)) = pause_selection {
            self.set_paused(&ids, pausing);
        }
        #[cfg(target_os = "windows")]
        if let Some(id) = cancel {
            self.cancel_request = Some(id);
        }
        if let Some(ids) = remove {
            // Multiple tasks or one with an existing output go through the dialog; a single
            // queued task is removed directly.
            #[cfg(target_os = "windows")]
            if ids.len() > 1 || ids.iter().any(|id| self.task_outputs.contains_key(id)) {
                self.delete_request = Some(DeleteRequest::Tasks(ids));
                return;
            }
            self.remove_tasks(&ids, false);
        }
    }

    /// Takes track from the task list. Already created output files are only deleted with
    /// `with_audio`, otherwise only their status expires. If a file cannot be deleted, its
    /// task remains.
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
    fn remove_tasks(&mut self, ids: &[String], with_audio: bool) {
        #[cfg(target_os = "windows")]
        {
            if let Some(error) = &self.tasks_load_error {
                self.track_status = format!("{error} Es wurde nichts entfernt.");
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
        }
        #[cfg(target_os = "windows")]
        let running = self.running_task_id().map(str::to_owned);
        #[cfg(not(target_os = "windows"))]
        let running: Option<String> = None;
        let mut targets: Vec<&String> = ids
            .iter()
            .filter(|id| self.tasks.iter().any(|track| &track.id == *id))
            .filter(|id| running.as_ref() != Some(*id))
            .collect();
        #[allow(unused_mut)]
        let mut notes: Vec<String> = Vec::new();
        // The running track remains; all others can be removed.
        let kept_running = running.as_ref().is_some_and(|id| ids.contains(id));
        if kept_running {
            notes.push(tr!("der laufende Titel bleibt", "the running track stays").into());
        }
        if targets.is_empty() {
            if kept_running {
                self.track_status = tr!(
                    "Der gerade aufgenommene Titel kann nicht entfernt werden.",
                    "The track being recorded cannot be removed."
                )
                .into();
                #[cfg(target_os = "windows")]
                app_log::info(app_log::Area::Tasks, &self.track_status);
            }
            return;
        }
        #[cfg(target_os = "windows")]
        if with_audio {
            let mut deleted = 0;
            let mut missing = 0;
            let mut failed = Vec::new();
            for id in &targets {
                let Some(output) = self.task_outputs.get(*id) else {
                    continue;
                };
                match history_store::remove_audio_file(output) {
                    Ok(true) => deleted += 1,
                    Ok(false) => missing += 1,
                    Err(error) => {
                        failed.push((*id).clone());
                        app_log::info(
                            app_log::Area::Tasks,
                            format!(
                                "Audiodatei {} konnte nicht gelöscht werden: {error}",
                                output.display()
                            ),
                        );
                    }
                }
            }
            targets.retain(|id| !failed.contains(id));
            notes.push(trf!(
                "{deleted} Audiodatei(en) gelöscht",
                "{deleted} audio file(s) deleted"
            ));
            if missing > 0 {
                notes.push(trf!(
                    "{missing} war(en) nicht mehr vorhanden",
                    "{missing} no longer existed"
                ));
            }
            if !failed.is_empty() {
                notes.push(trf!(
                    "{} Aufgabe(n) bleiben, weil ihre Audiodatei nicht gelöscht werden konnte (siehe Protokoll)", "{} task(s) remain because their audio file could not be deleted (see log)",
                    failed.len()
                ));
            }
        }
        let targets: Vec<String> = targets.into_iter().cloned().collect();
        let removed = match self.drop_tasks(&targets) {
            Ok(removed) => removed,
            Err(error) => {
                self.track_status = error;
                #[cfg(target_os = "windows")]
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
        };
        let removed_ids = targets;
        let mut status = trf!("{removed} Aufgabe(n) entfernt", "{removed} task(s) removed");
        for note in notes {
            status.push_str(", ");
            status.push_str(&note);
        }
        status.push('.');
        self.track_status = status;
        app_log::info(app_log::Area::Tasks, &self.track_status);
        app_log::debug(
            app_log::Area::Tasks,
            format!("Entfernte Titel-IDs: {}", removed_ids.join(", ")),
        );
    }

    /// Takes `targets` with all related information (output, runtime, playlist, tags, cover,
    /// break) from the task list and saves it. Provides the number of removed tasks or the
    /// reason why the list could not be saved; then everything remains unchanged.
    fn drop_tasks(&mut self, targets: &[String]) -> Result<usize, String> {
        let updated: Vec<tracks::Track> = self
            .tasks
            .iter()
            .filter(|track| !targets.contains(&track.id))
            .cloned()
            .collect();
        let removed = self.tasks.len() - updated.len();
        #[cfg(target_os = "windows")]
        {
            if let Err(error) = task_store::save(&updated) {
                return Err(trf!(
                    "Aufgabenliste konnte nicht gespeichert werden: {error}",
                    "Task list could not be saved: {error}"
                ));
            }
            if targets.iter().any(|id| self.task_outputs.contains_key(id)) {
                let mut outputs = self.task_outputs.clone();
                outputs.retain(|id, _| !targets.contains(id));
                let saved = self
                    .task_outputs_path
                    .as_ref()
                    .ok_or_else(|| {
                        tr!(
                            "Aufgabenstatus ist nicht verfügbar",
                            "Task status is not available"
                        )
                        .to_owned()
                    })
                    .and_then(|path| {
                        task_store::save_outputs(path, &outputs).map_err(|error| error.to_string())
                    });
                match saved {
                    Ok(()) => self.task_outputs = outputs,
                    Err(error) => app_log::info(
                        app_log::Area::Tasks,
                        trf!(
                            "Aufgabenstatus konnte nicht gespeichert werden: {error}",
                            "Task status could not be saved: {error}"
                        ),
                    ),
                }
            }
            let before = self.task_aborts.len();
            self.task_aborts.retain(|id, _| !targets.contains(id));
            if self.task_aborts.len() != before {
                self.save_task_aborts();
            }
            let before = self.task_durations.len();
            self.task_durations.retain(|id, _| !targets.contains(id));
            let changed = self.task_durations.len() != before;
            self.save_task_durations(changed);
            let before = self.task_playlists.len();
            self.task_playlists.retain(|id, _| !targets.contains(id));
            let changed = self.task_playlists.len() != before;
            self.save_task_playlists(changed);
            let before = self.task_tags.len();
            self.task_tags.retain(|id, _| !targets.contains(id));
            let changed = self.task_tags.len() != before;
            self.save_task_tags(changed);
            let before = self.task_paused.len();
            self.task_paused.retain(|id| !targets.contains(id));
            if self.task_paused.len() != before {
                if let Some(path) = &self.task_paused_path {
                    if let Err(error) = task_store::save_paused(path, &self.task_paused) {
                        app_log::info(
                            app_log::Area::Tasks,
                            format!("Pausierte Aufgaben konnten nicht gespeichert werden: {error}"),
                        );
                    }
                }
            }
            if let Some(run) = &mut self.slot.automatic_recording {
                for id in targets {
                    run.forget(id);
                }
            }
            self.details_queue.forget(targets);
            if let Some(folder) = &self.task_covers_dir {
                for id in targets {
                    if let Err(error) = task_store::remove_cover(folder, id) {
                        app_log::info(
                            app_log::Area::Tasks,
                            format!("Coverbild für {id} nicht gelöscht: {error}"),
                        );
                    }
                }
            }
        }
        self.tasks = updated;
        for id in targets {
            self.task_selection.remove(id);
        }
        Ok(removed)
    }

    /// Draws a task row. Behind the track is the known running time (`length`, seconds) in
    /// brackets. `progress` (playback position and duration) fills the line bottom from left
    /// green as long as the track is recorded; then both times are in the bracket. The third
    /// value is the indication of gaps that the current recording has already reported. On
    /// the right is "Recorded" (issue available), "Error", the reason for discontinuation or
    /// "Noted".
    #[expect(
        clippy::too_many_lines,
        reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
    )]
    fn render_task_row(
        ui: &mut egui::Ui,
        track: &tracks::Track,
        output: Option<(&PathBuf, Option<&str>)>,
        about: (Option<f64>, Option<&str>),
        progress: Option<(f64, f64, Option<&str>)>,
        error: Option<&str>,
        diagnosis: Option<(&str, &str)>,
    ) -> egui::Response {
        let live_gap = progress.and_then(|(_, _, gap)| gap);
        // The time and signal level of the running track are in the recording card; the
        // table only mentions the duration.
        let (length, details) = about;
        let length = progress.map(|(_, duration, _)| duration).or(length);
        let progress =
            progress.map(|(position, duration, _)| numeric::f32_from_f64(position / duration));
        // The reason is set according to the content, but lies behind it.
        let background = ui.painter().add(egui::Shape::Noop);
        let response = egui::Frame::default()
            .corner_radius(7)
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                // The line is in the task list in a horizontal arrangement; the content
                // therefore gets its own line.
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let spacing = ui.spacing().item_spacing.x;
                        // Reasons for termination are longer than the other conditions.
                        let wide = (progress.is_some() && live_gap.is_some())
                            || (progress.is_none()
                                && output.is_none()
                                && (error == Some(USER_ABORT)
                                    || (error.is_none() && diagnosis.is_some())));
                        let status_max = if wide { 240.0 } else { 100.0 };
                        let status_width = (ui.available_width() - spacing).clamp(0.0, status_max);
                        let duration_width = DURATION_COLUMN.min(
                            (ui.available_width() - 2.0 * spacing - status_width).max(0.0),
                        );
                        let title_width = (ui.available_width()
                            - 2.0 * spacing
                            - status_width
                            - duration_width)
                            .max(0.0);
                        // Track left flush, with the current track with red recording point
                        // in front of it. The clue text shows the full track if it is cut
                        // off.
                        ui.allocate_ui_with_layout(
                            egui::vec2(title_width, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_size(egui::vec2(title_width, 28.0));
                                if progress.is_some() {
                                    let (dot, _) = ui.allocate_exact_size(
                                        egui::vec2(10.0, 10.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(dot.center(), 4.0, RECORDING_DOT);
                                }
                                // Track strong, artist, album and year muted behind it;
                                // shortened at the end.
                                let body = egui::TextStyle::Body.resolve(ui.style());
                                let mut text = egui::text::LayoutJob::default();
                                text.append(
                                    &track.title,
                                    0.0,
                                    egui::TextFormat::simple(
                                        body.clone(),
                                        ui.visuals().strong_text_color(),
                                    ),
                                );
                                if let Some(details) = details {
                                    text.append(
                                        details,
                                        10.0,
                                        egui::TextFormat::simple(body, MUTED),
                                    );
                                }
                                let full = match details {
                                    Some(details) => format!("{}
{details}", track.title),
                                    None => track.title.clone(),
                                };
                                ui.add(egui::Label::new(text).truncate()).on_hover_text(full);
                            },
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(duration_width, 28.0),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.set_min_size(egui::vec2(duration_width, 28.0));
                                ui.label(
                                    egui::RichText::new(length.map(clock).unwrap_or_default())
                                        .monospace()
                                        .color(MUTED),
                                );
                            },
                        );
                        let (label, hint) = match (progress, output, error) {
                            (Some(fraction), _, _) => match live_gap {
                                Some(text) => (
                                    egui::RichText::new(trf!(
                                        "Aufnahme {:.0} % · Lücke", "Recording {:.0} % · gap",
                                        fraction * 100.0
                                    ))
                                    .strong()
                                    .color(GAP_COLOR),
                                    Some(text.to_owned()),
                                ),
                                None => (
                                    egui::RichText::new(trf!(
                                        "Aufnahme {:.0} %", "Recording {:.0} %",
                                        fraction * 100.0
                                    ))
                                    .strong(),
                                    None,
                                ),
                            },
                            (None, Some((path, Some(note))), _) => (
                                egui::RichText::new(gap_label())
                                    .color(egui::Color32::from_rgb(245, 181, 109)),
                                Some(trf!(
                                    "{note}\nAusgabe: {}",
                                    "{note}\nOutput: {}",
                                    path.display()
                                )),
                            ),
                            (None, Some((path, None)), _) => (
                                egui::RichText::new(tr!("Aufgenommen", "Recorded")).color(TASK_DONE),
                                Some(trf!(
                                    "Ausgabe: {}\nNicht in den Verlauf übernommen; den Grund nennt das Protokoll unter „Ausgabe nicht abgeschlossen“.", "Output: {}\nNot added to the history; the log gives the reason under “Ausgabe nicht abgeschlossen”.",
                                    path.display()
                                )),
                            ),
                            (None, None, Some(USER_ABORT)) => {
                                (egui::RichText::new(tr!("Vom Benutzer abgebrochen", "Cancelled by user")).color(MUTED), None)
                            }
                            (None, None, Some(PAUSED)) => (
                                egui::RichText::new(tr!("Pausiert", "Paused"))
                                    .color(egui::Color32::from_rgb(245, 181, 109)),
                                Some(tr!("Wird bei der automatischen Aufnahme übersprungen", "Skipped by automatic recording").to_owned()),
                            ),
                            (None, None, Some(reason)) => (
                                egui::RichText::new(tr!("Fehler", "Error")).color(egui::Color32::LIGHT_RED),
                                Some(reason.to_owned()),
                            ),
                            (None, None, None) => match diagnosis {
                                Some((reason, details)) => (
                                    egui::RichText::new(reason).color(egui::Color32::LIGHT_RED),
                                    Some(details.to_owned()),
                                ),
                                None => (egui::RichText::new(tr!("Vorgemerkt", "Queued")).color(MUTED), None),
                            },
                        };
                        let response = ui.add_sized(
                            [status_width, 28.0],
                            egui::Label::new(label)
                                .truncate()
                                .halign(egui::Align::RIGHT),
                        );
                        if let Some(hint) = hint {
                            response.on_hover_text(hint);
                        }
                    });
                });
            })
            .response;
        let rect = response.rect;
        // All lines have the same reason; the running track is marked by a fine green frame.
        // The progress is shown by the recording card.
        let mut shapes = vec![egui::Shape::rect_filled(rect, 7, SURFACE)];
        if progress.is_some() {
            shapes.push(egui::Shape::rect_stroke(
                rect,
                7,
                egui::Stroke::new(1.0, TASK_DONE.gamma_multiply(0.55)),
                egui::StrokeKind::Inside,
            ));
        }
        ui.painter().set(background, egui::Shape::Vec(shapes));
        response
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
    )]
    fn render_history(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        {
            if let Some(error) = &self.history_error {
                ui.heading(tr!("Verlauf", "History"));
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                return;
            }
            if !self.history.is_empty() {
                self.history_covers.poll(ui.ctx());
                ui.heading(tr!("Verlauf", "History"));
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(tr!("Abgeschlossene Aufnahmen", "Finished recordings"))
                            .color(MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr!("Verlauf leeren", "Clear history")).clicked() {
                            self.delete_request = Some(DeleteRequest::History);
                        }
                    });
                });
                if !self.history_status.is_empty() {
                    ui.label(&self.history_status);
                }
                ui.separator();
                let query = self.search.trim().to_lowercase();
                let mut count = 0;
                let mut remove = None;
                let mut restore = None;
                let mut play: Option<PathBuf> = None;
                let checked_at = std::time::Instant::now();
                let mut toggle_day = None;
                let today = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|now| output_folder::local_time(now.as_secs()).ok());
                egui::ScrollArea::vertical().show(ui, |ui| {
                    // Group history by day, newest first.
                    let mut shown_day = None;
                    for entry in &self.history {
                        let name = entry
                            .path
                            .file_name()
                            .unwrap_or(entry.path.as_os_str())
                            .to_string_lossy();
                        let title = entry.title.as_deref().unwrap_or(&name);
                        let about = about_text(
                            entry.artist.as_deref(),
                            entry.album.as_deref(),
                            entry.year.as_deref(),
                        );
                        // We are also looking for artists, album and year.
                        if !title.to_lowercase().contains(&query)
                            && !name.to_lowercase().contains(&query)
                            && !about
                                .as_deref()
                                .is_some_and(|about| about.to_lowercase().contains(&query))
                        {
                            continue;
                        }
                        count += 1;
                        // The start of the order is displayed; older entries only know the
                        // end.
                        let started = entry.started_unix_seconds;
                        let when = output_folder::local_time(
                            started.unwrap_or(entry.completed_unix_seconds),
                        )
                        .ok();
                        let day = when.map(|time| (time.year, time.month, time.day));
                        let collapsed = self.collapsed_history_days.contains(&day);
                        if count == 1 || day != shown_day {
                            if count > 1 {
                                ui.add_space(10.0);
                            }
                            if fold_heading(
                                ui,
                                egui::RichText::new(history_day_heading(when, today))
                                    .size(15.0)
                                    .strong(),
                                collapsed,
                                ("history_day", day),
                            ) {
                                toggle_day = Some(day);
                            }
                            shown_day = day;
                        }
                        if collapsed {
                            continue;
                        }
                        ui.group(|ui| {
                            ui.horizontal_top(|ui| {
                                let side = egui::vec2(HISTORY_COVER, HISTORY_COVER);
                                let (rect, _) =
                                    ui.allocate_exact_size(side, egui::Sense::hover());
                                // Only files of visible entries are read.
                                if ui.is_rect_visible(rect) {
                                    let cover = self.history_covers.get(ui.ctx(), &entry.path);
                                    paint_cover(ui, rect, cover);
                                }
                                ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let time = when.map_or_else(
                                    || "--:--:--".to_owned(),
                                    |time| {
                                        format!(
                                            "{}{:02}:{:02}:{:02}",
                                            if started.is_some() { "" } else { tr!("Ende ", "End ") },
                                            time.hour,
                                            time.minute,
                                            time.second
                                        )
                                    },
                                );
                                ui.label(egui::RichText::new(time).color(MUTED));
                                ui.label(egui::RichText::new(title).strong());
                                if let Some(about) = &about {
                                    ui.label(egui::RichText::new(about).color(MUTED));
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.button(tr!("Entfernen", "Remove")).clicked() {
                                            remove = Some(entry.file.clone());
                                        }
                                        // Play only as long as the file is still on the disk.
                                        let present = match self.history_files.get(&entry.path) {
                                            Some((present, at))
                                                if checked_at.duration_since(*at)
                                                    < HISTORY_FILE_CHECK =>
                                            {
                                                *present
                                            }
                                            _ => {
                                                let present = entry.path.is_file();
                                                self.history_files.insert(
                                                    entry.path.clone(),
                                                    (present, checked_at),
                                                );
                                                present
                                            }
                                        };
                                        if present
                                            && ui
                                                .add(TaskAction::Play.button(ui))
                                                .on_hover_text(TaskAction::Play.hint(
                                                    tr!("Im Standardplayer von Windows öffnen", "Open in the Windows default player"),
                                                ))
                                                .clicked()
                                        {
                                            play = Some(entry.path.clone());
                                        }
                                        let hint = if entry.track_id.is_some() {
                                            tr!("Wieder in die Aufgabenliste übernehmen; die Audiodatei bleibt erhalten", "Put back into the task list; the audio file is kept")
                                        } else {
                                            tr!("Nur Aufnahmen aus der Aufgabenliste lassen sich zurücksetzen", "Only recordings from the task list can be reset")
                                        };
                                        if ui
                                            .add_enabled(
                                                entry.track_id.is_some(),
                                                egui::Button::new(tr!("Zurücksetzen", "Reset")),
                                            )
                                            .on_hover_text(hint)
                                            .on_disabled_hover_text(hint)
                                            .clicked()
                                        {
                                            restore = Some(entry.file.clone());
                                        }
                                    },
                                );
                            });
                            ui.label(entry.path.display().to_string());
                            ui.label(
                                egui::RichText::new(trf!(
                                    "{} · {} Hz · {} Kanäle · {:.1} s", "{} · {} Hz · {} channels · {:.1} s",
                                    entry
                                        .path
                                        .extension()
                                        .and_then(|ext| ext.to_str())
                                        .unwrap_or("Audio")
                                        .to_uppercase(),
                                    entry.sample_rate,
                                    entry.channels,
                                    numeric::f64_from_u64(entry.frames)
                                        / f64::from(entry.sample_rate)
                                ))
                                .color(MUTED),
                            );
                                });
                            });
                            // Technical notes are in the recording log, not in the history.
                        });
                    }
                });
                if count == 0 {
                    ui.label(tr!("Keine passenden Aufnahmen.", "No matching recordings."));
                }
                if let Some(day) = toggle_day {
                    if !self.collapsed_history_days.remove(&day) {
                        self.collapsed_history_days.insert(day);
                    }
                }
                if let Some(file) = remove {
                    self.delete_request = Some(DeleteRequest::HistoryEntry(file));
                }
                if let Some(path) = play {
                    match play_file::open(&path) {
                        Ok(()) => app_log::info(
                            app_log::Area::History,
                            format!("Im Standardplayer geöffnet: {}", path.display()),
                        ),
                        Err(error) => {
                            self.history_status = trf!(
                                "„{}“ ließ sich nicht abspielen: {error}",
                                "“{}” could not be played: {error}",
                                path.display()
                            );
                            app_log::info(app_log::Area::History, &self.history_status);
                        }
                    }
                }
                if let Some(file) = restore {
                    self.restore_from_history(&file);
                }
                return;
            }
        }
        Self::render_empty_state(
            ui,
            tr!("Noch kein Verlauf", "No history yet"),
            tr!(
                "Abgeschlossene Vorgänge werden hier angezeigt.",
                "Finished tasks are shown here."
            ),
        );
    }

    fn render_tag_editor(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        {
            let recording = self.automatic_active() || self.slot.busy();
            // While a recording is captured or converted, its target names are taken.
            let reserved: Vec<PathBuf> = self
                .slot
                .output_target
                .as_ref()
                .filter(|_| self.slot.busy())
                .map(|target| vec![target.with_extension("wav"), target.with_extension("flac")])
                .unwrap_or_default();
            if let Some(saved) = self.tag_editor_page.show(
                ui,
                self.output_folder.as_deref(),
                recording,
                &reserved,
                MUTED,
            ) {
                self.apply_tag_edit(&saved);
            }
        }
        #[cfg(not(target_os = "windows"))]
        Self::render_empty_state(
            ui,
            tr!("Tag-Editor", "Tag editor"),
            tr!(
                "Der Tag-Editor ist nur unter Windows verfügbar.",
                "The tag editor is only available on Windows."
            ),
        );
    }

    /// Takes the information stored in the tag editor into all history entries of the same
    /// file and reloads their cover. If the file has been renamed, the entries then show the
    /// new name.
    #[cfg(target_os = "windows")]
    fn apply_tag_edit(&mut self, saved: &tag_editor::page::SavedFile) {
        // After a rename the old path no longer exists and cannot be canonicalised; folder
        // and name are compared instead, the name without case as Windows does.
        let old = saved.previous.as_deref().unwrap_or(&saved.path);
        let key = |path: &std::path::Path| {
            let folder = std::fs::canonicalize(path.parent()?).ok()?;
            let name = path.file_name()?.to_string_lossy().to_lowercase();
            Some((folder, name))
        };
        let target = key(old);
        let same = |path: &std::path::Path| match (&target, key(path)) {
            (Some(target), Some(path)) => *target == path,
            _ => path == old,
        };
        let fields = &saved.fields;
        let mut updated = 0;
        let mut errors = Vec::new();
        for entry in self.history.iter_mut().filter(|entry| same(&entry.path)) {
            entry.title.clone_from(&fields.title);
            entry.artist.clone_from(&fields.artist);
            entry.album.clone_from(&fields.album);
            entry.year.clone_from(&fields.year);
            if saved.previous.is_some() {
                entry.path.clone_from(&saved.path);
            }
            match history_store::update(entry) {
                Ok(()) => updated += 1,
                Err(error) => errors.push(error.to_string()),
            }
        }
        self.history_covers.refresh(&saved.path);
        if let Some(previous) = &saved.previous {
            self.history_covers.refresh(previous);
        }
        if updated > 0 {
            app_log::info(
                app_log::Area::History,
                format!("Tag-Editor: {updated} Verlaufseintrag/-einträge aktualisiert"),
            );
        }
        if let Some(first) = errors.first() {
            app_log::info(
                app_log::Area::History,
                format!(
                    "Tag-Editor: {} Verlaufseintrag/-einträge nicht aktualisiert, zuerst: {first}",
                    errors.len()
                ),
            );
        }
    }

    fn render_convert(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        {
            let recording = self.automatic_active() || self.slot.busy();
            self.convert_page
                .show(ui, self.output_folder.as_deref(), recording, MUTED);
        }
        #[cfg(not(target_os = "windows"))]
        Self::render_empty_state(
            ui,
            tr!("Konvertierung", "Conversion"),
            tr!(
                "Die Umwandlung ist nur unter Windows verfügbar.",
                "Conversion is only available on Windows."
            ),
        );
    }

    /// Removes a history entry (`only`) or all. With `with_audio`, the recording is deleted
    /// beforehand; if this fails, the entry remains standing so that the file can still be
    /// found.
    #[cfg(target_os = "windows")]
    fn remove_history(&mut self, only: Option<&std::path::Path>, with_audio: bool) {
        let mut kept = Vec::new();
        let mut removed = 0;
        let mut audio_removed = 0;
        let mut audio_missing = 0;
        let mut errors = Vec::new();
        for entry in std::mem::take(&mut self.history) {
            if only.is_some_and(|file| file != entry.file) {
                kept.push(entry);
                continue;
            }
            if with_audio {
                match history_store::remove_audio_file(&entry.path) {
                    Ok(true) => audio_removed += 1,
                    Ok(false) => audio_missing += 1,
                    Err(error) => {
                        errors.push(format!("{}: {error}", entry.path.display()));
                        kept.push(entry);
                        continue;
                    }
                }
            }
            match history_store::remove(&entry) {
                Ok(()) => removed += 1,
                Err(error) => {
                    errors.push(format!("{}: {error}", entry.file.display()));
                    kept.push(entry);
                }
            }
        }
        self.history = kept;
        let mut status = trf!(
            "{removed} Verlaufseintrag/-einträge entfernt",
            "{removed} history entry/entries removed"
        );
        if with_audio {
            status = trf!(
                "{status}, {audio_removed} Audiodatei(en) gelöscht",
                "{status}, {audio_removed} audio file(s) deleted"
            );
            if audio_missing > 0 {
                status = trf!(
                    "{status}, {audio_missing} war(en) nicht mehr vorhanden",
                    "{status}, {audio_missing} no longer existed"
                );
            }
        } else {
            status.push_str(", Audiodateien bleiben erhalten");
        }
        status.push('.');
        if let Some(first) = errors.first() {
            status = trf!(
                "{status} {} Fehler, zuerst: {first}",
                "{status} {} error(s), first: {first}",
                errors.len()
            );
        }
        self.history_status = status;
        app_log::info(app_log::Area::History, &self.history_status);
        for error in errors.iter().skip(1) {
            app_log::debug(app_log::Area::History, error);
        }
    }

    /// Ask what you want to delete: only the entry or the recording. Without a decision,
    /// nothing happens. What is still going on at the end.
    #[cfg(target_os = "windows")]
    #[must_use]
    fn running_work(&self) -> RunningWork {
        RunningWork {
            recording: self.automatic_active() || self.any_slot_recording(),
            converting: self.slot.conversion.is_some() || self.convert_page.running(),
        }
    }

    /// Stop closing while something is going on and ask. If the user has selected “End as
    /// soon as finished”, the app closes as soon as nothing runs anymore.
    #[cfg(target_os = "windows")]
    fn guard_close(&mut self, ctx: &egui::Context) {
        let running = self.running_work();
        let requested = ctx.input(|input| input.viewport().close_requested());
        if requested && running.any() && !self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.close_prompt {
                self.close_prompt = true;
                app_log::info(
                    app_log::Area::App,
                    format!(
                        "Beenden angefordert, während {} läuft; Rückfrage angezeigt",
                        running.describe()
                    ),
                );
            }
        }
        if self.close_after_recording && !running.any() {
            self.close_after_recording = false;
            self.close_now = true;
            app_log::info(
                app_log::Area::App,
                "Aufnahmen und Konvertierungen abgeschlossen; die App wird beendet",
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Ask when quitting during a recording or conversion.
    #[cfg(target_os = "windows")]
    fn render_close_dialog(&mut self, ctx: &egui::Context) {
        if !self.close_prompt {
            return;
        }
        let running = self.running_work();
        if !running.any() {
            // In the meantime, everything is finished; nothing stands in the way of the end.
            self.apply_close_choice(ctx, CloseChoice::Now);
            return;
        }
        let waiting = self.close_after_recording;
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::unique("close_dialog")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.heading(running.title());
            if waiting {
                ui.label(tr!("Die App wartet bereits auf den Abschluss und schließt danach.", "The app is already waiting for completion and closes afterwards."));
            } else {
                ui.label(tr!("Beim sofortigen Beenden bleiben unvollständige Dateien zurück.", "Quitting immediately leaves incomplete files behind."));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(tr!("Weiterlaufen lassen", "Keep running")).clicked() {
                    choice = Some(CloseChoice::KeepRunning);
                }
                if ui
                    .add_enabled(!waiting, egui::Button::new(tr!("Beenden, sobald fertig", "Quit when finished")))
                    .on_hover_text(
                        tr!("Aufnahmen werden gestoppt und gespeichert, eine Konvertierung läuft zu Ende. Danach schließt die App.", "Recordings are stopped and saved, a conversion runs to the end. Then the app closes."),
                    )
                    .clicked()
                {
                    choice = Some(CloseChoice::AfterFinish);
                }
                if ui
                    .button(egui::RichText::new(tr!("Sofort beenden", "Quit now")).color(egui::Color32::LIGHT_RED))
                    .on_hover_text(tr!("Bricht alles ab; unvollständige Dateien bleiben zurück.", "Cancels everything; incomplete files remain."))
                    .clicked()
                {
                    choice = Some(CloseChoice::Now);
                }
            });
        });
        if let Some(choice) = choice {
            self.apply_close_choice(ctx, choice);
        } else if response.should_close() {
            // Escape or click next to it: just close the query.
            self.close_prompt = false;
            app_log::debug(app_log::Area::App, "Rückfrage beim Beenden geschlossen");
        }
    }

    #[cfg(target_os = "windows")]
    fn apply_close_choice(&mut self, ctx: &egui::Context, choice: CloseChoice) {
        self.close_prompt = false;
        match choice {
            CloseChoice::KeepRunning => {
                self.close_after_recording = false;
                app_log::info(
                    app_log::Area::App,
                    "Beenden abgebrochen; alles läuft weiter",
                );
            }
            CloseChoice::AfterFinish => {
                self.close_after_recording = true;
                app_log::info(
                    app_log::Area::App,
                    "Beenden nach Abschluss gewählt; Aufnahmen werden gestoppt, Konvertierungen laufen zu Ende",
                );
                // No further tracks begin; a run that is not yet recording ends immediately,
                // a running recording is completed.
                self.automatic_session = false;
                let capturing = self.slot.process_recording.is_some();
                if capturing {
                    if !self.slot.recording_stopping {
                        self.stop_recording();
                    }
                } else {
                    self.abort_automatic_recording(tr!(
                        "Die App wird beendet",
                        "The app is closing"
                    ));
                }
            }
            CloseChoice::Now => {
                self.close_after_recording = false;
                self.close_now = true;
                app_log::info(app_log::Area::App, "Sofort beenden gewählt");
                self.convert_page.cancel();
                if let Some(muted) = self.output_mute.take() {
                    if let Err(error) = muted.release() {
                        // The safe state is restored at the next start.
                        app_log::info(
                            app_log::Area::Recording,
                            format!("Stummschaltung beim Beenden nicht aufgehoben: {error}"),
                        );
                    }
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Security query before the running track is canceled.
    #[cfg(target_os = "windows")]
    fn render_cancel_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.cancel_request.clone() else {
            return;
        };
        // If another track is now running, the request is no longer valid.
        let title = self
            .tasks
            .iter()
            .find(|track| track.id == id && self.running_task_id() == Some(id.as_str()))
            .map(|track| track.title.clone());
        let Some(title) = title else {
            self.cancel_request = None;
            return;
        };
        let mut confirmed = false;
        let response = egui::Modal::new(egui::Id::unique("cancel_dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading(tr!("Aufnahme abbrechen", "Cancel recording"));
            ui.label(trf!(
                "„{title}“ nicht weiter aufnehmen?",
                "Stop recording “{title}”?"
            ));
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(tr!(
                    "Die angefangene Aufnahme wird gelöscht und die Aufgabe entfernt. \
                         Danach geht es mit dem nächsten Titel weiter.",
                    "The started recording is deleted and the task removed. \
                         Then the next track follows."
                ))
                .color(MUTED),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .button(
                        egui::RichText::new(tr!("Abbrechen und löschen", "Cancel and delete"))
                            .color(egui::Color32::LIGHT_RED),
                    )
                    .clicked()
                {
                    confirmed = true;
                }
                if ui
                    .button(tr!("Weiter aufnehmen", "Keep recording"))
                    .clicked()
                {
                    self.cancel_request = None;
                }
            });
        });
        if response.should_close() {
            self.cancel_request = None;
        }
        if confirmed {
            self.cancel_request = None;
            self.cancel_running_task(&id);
        }
    }

    /// Finish the running track and stop the web player. The file is discarded at the end of
    /// the recording, even if the stop was already requested. Delivers the error if the web
    /// player did not stop.
    #[cfg(target_os = "windows")]
    fn discard_running_take(&mut self) -> Option<String> {
        self.follow_take();
        if self.slot.take_is_live() && self.slot.take.end == take::End::Recording {
            self.slot.take.end = take::End::Cancelled;
        }
        self.slot.automatic_recording = None;
        let pause_error = self.pause_webplayer().err();
        if self.slot.process_recording.is_some() {
            self.slot.process_aborted = true;
            if !self.slot.recording_stopping {
                self.stop_recording();
            }
        }
        pause_error
    }

    /// Discard the started recording of the current track and record it again from scratch.
    /// Upon repetition after a gap, the first file remains.
    #[cfg(target_os = "windows")]
    fn restart_running_task(&mut self, id: &str) {
        let refused = if self.running_task_id() != Some(id) {
            Some(tr!(
                "Der Titel wird nicht mehr aufgenommen; es wurde nichts verworfen.",
                "The track is no longer being recorded; nothing was discarded."
            ))
        } else if self.slot.conversion.is_some() {
            Some(tr!(
                "Die Aufnahme wird gerade gespeichert und beginnt nicht von vorne.",
                "The recording is being saved and does not start over."
            ))
        } else if !self.automatic_session {
            // When quitting after completion, no track starts anymore.
            Some(tr!(
                "Die automatische Aufnahme endet gerade; es wurde nichts verworfen.",
                "Automatic recording is ending; nothing was discarded."
            ))
        } else {
            None
        };
        if let Some(reason) = refused {
            self.track_status = reason.into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        let title = self
            .tasks
            .iter()
            .find(|track| track.id == id)
            .map_or_else(|| id.to_owned(), |track| track.title.clone());
        self.restart_next = Some(id.to_owned());
        self.cancel_request = None;
        let pause_error = self.discard_running_take();
        self.track_status = trf!(
            "„{title}“ wird von vorne aufgenommen; die angefangene Aufnahme wird gelöscht.",
            "“{title}” is recorded from the start; the started recording is deleted."
        );
        if let Some(error) = pause_error {
            self.track_status = format!("{} {error}", self.track_status);
        }
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    /// Break off the running track at the user's request: the started recording is
    /// discarded, the task is removed, and the automatic recording continues to the next
    /// open track.
    #[cfg(target_os = "windows")]
    fn cancel_running_task(&mut self, id: &str) {
        if self.running_task_id() != Some(id) {
            self.track_status = tr!(
                "Der Titel wird nicht mehr aufgenommen; es wurde nichts abgebrochen.",
                "The track is no longer being recorded; nothing was cancelled."
            )
            .into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        if self.slot.conversion.is_some() {
            self.track_status = tr!(
                "Die Aufnahme wird gerade gespeichert und lässt sich nicht mehr abbrechen.",
                "The recording is being saved and can no longer be cancelled."
            )
            .into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        let title = self
            .tasks
            .iter()
            .find(|track| track.id == id)
            .map_or_else(|| id.to_owned(), |track| track.title.clone());
        if self.gap_retries.contains_key(id) {
            self.gap_log.settle_first(
                id,
                gap_log::Outcome::Unrepaired(
                    tr!(
                        "Wiederholung vom Benutzer abgebrochen",
                        "Repeat cancelled by the user"
                    )
                    .into(),
                ),
            );
        }
        self.session_skipped.insert(id.to_owned());
        let pause_error = self.discard_running_take();
        self.task_errors.remove(id);
        self.track_status = match self.drop_tasks(&[id.to_owned()]) {
            Ok(_) => trf!(
                "„{title}“ abgebrochen und entfernt; die angefangene Aufnahme wird gelöscht. Es geht mit dem nächsten Titel weiter.", "“{title}” cancelled and removed; the started recording is deleted. Continuing with the next track."
            ),
            Err(error) => trf!("„{title}“ abgebrochen; {error}", "“{title}” cancelled; {error}"),
        };
        if let Some(error) = pause_error {
            self.track_status = format!("{} {error}", self.track_status);
        }
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    #[cfg(target_os = "windows")]
    #[expect(
        clippy::too_many_lines,
        reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
    )]
    fn render_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(request) = self.delete_request.clone() else {
            return;
        };
        let (title, subject, audio): (&str, String, Vec<PathBuf>) = match &request {
            DeleteRequest::Tasks(ids) => {
                let names: Vec<&str> = self
                    .tasks
                    .iter()
                    .filter(|track| ids.contains(&track.id))
                    .map(|track| track.title.as_str())
                    .collect();
                let subject = match names.as_slice() {
                    [] => {
                        self.delete_request = None;
                        return;
                    }
                    [name] => trf!("„{name}“", "“{name}”"),
                    names => trf!("{} Aufgaben", "{} tasks", names.len()),
                };
                let audio = ids
                    .iter()
                    .filter_map(|id| self.task_outputs.get(id).cloned())
                    .collect();
                let title = if names.len() == 1 {
                    tr!("Aufgabe entfernen", "Remove task")
                } else {
                    tr!("Aufgaben entfernen", "Remove tasks")
                };
                (title, subject, audio)
            }
            DeleteRequest::HistoryEntry(file) => {
                let Some(entry) = self.history.iter().find(|entry| &entry.file == file) else {
                    self.delete_request = None;
                    return;
                };
                let name = entry
                    .path
                    .file_name()
                    .unwrap_or(entry.path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                (
                    tr!("Verlaufseintrag entfernen", "Remove history entry"),
                    trf!("„{name}“", "“{name}”"),
                    vec![entry.path.clone()],
                )
            }
            DeleteRequest::History => (
                tr!("Verlauf leeren", "Clear history"),
                trf!(
                    "Alle {} Verlaufseinträge",
                    "All {} history entries",
                    self.history.len()
                ),
                self.history
                    .iter()
                    .map(|entry| entry.path.clone())
                    .collect(),
            ),
        };
        // Only recordings that are actually still on the data carrier can be deleted.
        let present = audio.iter().filter(|path| path.is_file()).count();
        let tasks = matches!(request, DeleteRequest::Tasks(_));
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::unique("delete_dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading(title);
            if audio.is_empty() {
                ui.label(trf!("{subject} entfernen?", "Remove {subject}?"));
            } else {
                ui.label(trf!(
                    "{subject} – was soll gelöscht werden?",
                    "{subject}: what should be deleted?"
                ));
                ui.add_space(6.0);
                let missing = audio.len() - present;
                let text = match audio.as_slice() {
                    [path] if present == 1 => path.display().to_string(),
                    [path] => trf!(
                        "{} (nicht mehr vorhanden)",
                        "{} (no longer exists)",
                        path.display()
                    ),
                    paths if missing > 0 => trf!(
                        "{} Audiodateien, davon {missing} nicht mehr vorhanden",
                        "{} audio files, {missing} of them no longer exist",
                        paths.len()
                    ),
                    paths => trf!("{} Audiodateien", "{} audio files", paths.len()),
                };
                ui.label(egui::RichText::new(text).color(MUTED));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let only = match (audio.is_empty(), tasks) {
                    (true, _) => tr!("Entfernen", "Remove"),
                    (false, true) => tr!("Nur Aufgabe", "Task only"),
                    (false, false) => tr!("Nur Eintrag", "Entry only"),
                };
                let keep = ui.button(only);
                let keep = if audio.is_empty() {
                    keep
                } else {
                    keep.on_hover_text(tr!(
                        "Die Audiodatei bleibt erhalten.",
                        "The audio file is kept."
                    ))
                };
                if keep.clicked() {
                    choice = Some(false);
                }
                if !audio.is_empty() {
                    let label = if present == 1 {
                        tr!("Auch Audiodatei löschen", "Also delete audio file")
                    } else {
                        tr!("Auch Audiodateien löschen", "Also delete audio files")
                    };
                    if ui
                        .add_enabled(
                            present > 0,
                            egui::Button::new(
                                egui::RichText::new(label).color(egui::Color32::LIGHT_RED),
                            ),
                        )
                        .on_hover_text(tr!(
                            "Löscht die Aufnahme endgültig vom Datenträger.",
                            "Deletes the recording permanently from disk."
                        ))
                        .on_disabled_hover_text(tr!(
                            "Die Audiodatei ist nicht mehr vorhanden.",
                            "The audio file no longer exists."
                        ))
                        .clicked()
                    {
                        choice = Some(true);
                    }
                }
                if ui.button(tr!("Abbrechen", "Cancel")).clicked() {
                    self.delete_request = None;
                }
            });
        });
        if response.should_close() {
            self.delete_request = None;
        }
        let Some(with_audio) = choice else {
            return;
        };
        self.delete_request = None;
        match request {
            DeleteRequest::Tasks(ids) => self.remove_tasks(&ids, with_audio),
            DeleteRequest::HistoryEntry(file) => self.remove_history(Some(&file), with_audio),
            DeleteRequest::History => self.remove_history(None, with_audio),
        }
    }

    #[cfg(target_os = "windows")]
    fn refresh_history(&mut self) {
        match history_store::load() {
            Ok(mut history) => {
                // Entries from before version 0.2.0 do not have a track ID; the recording
                // log of the same file names them.
                if let Ok(folder) = output_folder::app_data_dir() {
                    let reports = folder.join("Aufnahmeprotokolle");
                    for entry in &mut history {
                        // This note was written by older versions in each entry; it no
                        // longer applies.
                        if entry.note.as_deref()
                            == Some("Titelanfang und -ende sind nicht samplegenau geprüft.")
                        {
                            entry.note = None;
                        }
                    }
                    for entry in history.iter_mut().filter(|entry| entry.track_id.is_none()) {
                        if let Some((id, title)) =
                            recording_report::track_for_output(&reports, &entry.path)
                        {
                            entry.track_id = Some(id);
                            if entry.title.is_none() {
                                entry.title = title;
                            }
                        }
                    }
                }
                self.history = history;
                self.history_error = None;
            }
            Err(error) => {
                let message = trf!(
                    "Verlauf konnte nicht geladen werden: {error}",
                    "History could not be loaded: {error}"
                );
                app_log::info(app_log::Area::History, &message);
                self.history_error = Some(message);
            }
        }
    }

    fn add_tracks(&mut self, candidates: impl IntoIterator<Item = tracks::Track>) -> bool {
        #[cfg(target_os = "windows")]
        if let Some(error) = &self.tasks_load_error {
            self.track_status = trf!(
                "{error} Neue Titel wurden nicht gespeichert.",
                "{error} New tracks were not saved."
            );
            app_log::info(app_log::Area::Tasks, &self.track_status);
            self.show_notice(
                "Nicht hinzugefügt: Aufgabenliste nicht geladen",
                NoticeKind::Failure,
            );
            return false;
        }
        let mut updated = self.tasks.clone();
        let mut added = Vec::new();
        let mut first_title = None;
        for track in candidates {
            let id = track.id.clone();
            let title = track.title.clone();
            if tracks::add_unique(&mut updated, track) {
                first_title.get_or_insert(title);
                added.push(id);
            }
        }
        let count = added.len();
        if count == 0 {
            self.track_status =
                tr!("Keine neuen Titel hinzugefügt.", "No new tracks added.").into();
            app_log::debug(app_log::Area::Tasks, &self.track_status);
            self.show_notice("Schon in der Aufgabenliste", NoticeKind::Unchanged);
            return true;
        }
        #[cfg(target_os = "windows")]
        if let Err(error) = task_store::save(&updated) {
            self.track_status = trf!(
                "Aufgabenliste konnte nicht gespeichert werden: {error}",
                "Task list could not be saved: {error}"
            );
            app_log::info(app_log::Area::Tasks, &self.track_status);
            self.show_notice(
                "Nicht hinzugefügt: Aufgabenliste nicht gespeichert",
                NoticeKind::Failure,
            );
            return false;
        }
        self.tasks = updated;
        // durations from the page analysis, as far as the page has displayed them.
        #[cfg(target_os = "windows")]
        {
            let known: Vec<(String, f64)> = added
                .iter()
                .filter_map(|id| {
                    let details = self.selection_details.get(id)?;
                    let seconds = tracks::duration_seconds(details.duration.as_deref()?)?;
                    Some((id.clone(), seconds))
                })
                .collect();
            self.remember_durations(known);
        }
        self.track_status = trf!(
            "{count} Titel zur Aufgabenliste hinzugefügt.",
            "{count} track(s) added to the task list."
        );
        app_log::info(app_log::Area::Tasks, &self.track_status);
        let notice = match (count, first_title) {
            (1, Some(title)) => trf!("Hinzugefügt: {title}", "Added: {title}"),
            _ => trf!("{count} Titel hinzugefügt", "{count} track(s) added"),
        };
        self.show_notice(&notice, NoticeKind::Success);
        app_log::debug(
            app_log::Area::Tasks,
            format!("Hinzugefügte Titel-IDs: {}", added.join(", ")),
        );
        true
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
        let hover = format!("{text}\n\nKlicken zum Ausblenden.");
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

    #[expect(
        clippy::too_many_lines,
        reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
    )]
    fn render_track_selection(&mut self, ctx: &egui::Context) {
        if !self.selection_open {
            return;
        }
        for (id, image) in self.selection_cover_images.drain(..) {
            let texture =
                ctx.load_texture(format!("cover-{id}"), image, egui::TextureOptions::LINEAR);
            self.selection_covers.insert(id, texture);
        }
        let mut open = true;
        let mut add = false;
        let mut cancel = false;
        egui::Window::new(if self.analysis_started.is_some() {
            tr!("Seite wird analysiert …", "Analysing page …")
        } else {
            tr!("Erkannte Titel", "Recognised tracks")
        })
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(780.0)
        .show(ctx, |ui| {
            if self.analysis_started.is_some() {
                ui.label(tr!("music.amazon.de – aktuelle Seite", "music.amazon.de – current page"));
                ui.spinner();
                ui.label(tr!("Titel werden analysiert, bitte warten …", "Analysing tracks, please wait …"));
                if ui.button(tr!("Abbrechen", "Cancel")).clicked() {
                    cancel = true;
                }
                return;
            }
            if !self.analysis_error.is_empty() {
                ui.label(egui::RichText::new(&self.analysis_error).color(egui::Color32::LIGHT_RED));
            }
            let selected = self
                .selection
                .iter()
                .filter(|(_, selected)| *selected)
                .count();
            ui.label(trf!(
                "{} Titel, davon {} ausgewählt", "{} tracks, {} of them selected",
                self.selection.len(),
                selected
            ));
            ui.label(egui::RichText::new(tr!("Momentaufnahme der bereits geladenen Seite; weitere Titel können später nachgeladen werden.", "Snapshot of the page loaded so far; more tracks can be loaded later.")).color(MUTED));
            if self.selection.is_empty() {
                ui.label(tr!("Keine Titel auf der aktuellen Seite erkannt.", "No tracks recognised on the current page."));
            } else {
                let mut all = selected == self.selection.len();
                if ui.checkbox(&mut all, tr!("Alle auswählen", "Select all")).changed() {
                    for (_, selected) in &mut self.selection {
                        *selected = all;
                    }
                }
                selection_header(ui);
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (index, (track, selected)) in self.selection.iter_mut().enumerate() {
                            selection_row(
                                ui,
                                index + 1,
                                track,
                                self.selection_details.get(&track.id),
                                self.selection_covers.get(&track.id),
                                selected,
                            );
                        }
                    });
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(selected > 0, egui::Button::new(tr!("Hinzufügen", "Add")))
                    .clicked()
                {
                    add = true;
                }
                if ui.button(tr!("Abbrechen", "Cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if add {
            let selected: Vec<_> = self
                .selection
                .iter()
                .filter(|(_, selected)| *selected)
                .map(|(track, _)| track.clone())
                .collect();
            let ids: Vec<String> = selected.iter().map(|track| track.id.clone()).collect();
            if self.add_tracks(selected) {
                #[cfg(target_os = "windows")]
                {
                    self.remember_selection_tags(&ids);
                    if let Some(playlist) = self.selection_playlist.clone() {
                        let rows: Vec<String> = ids
                            .into_iter()
                            .filter(|id| playlist.tracks.contains(id))
                            .collect();
                        self.remember_playlist(rows, &playlist);
                    }
                }
                #[cfg(not(target_os = "windows"))]
                let _ = ids;
            } else {
                self.analysis_error = self.track_status.clone();
                add = false;
            }
        }
        if add || cancel || !open {
            self.selection_open = false;
            self.analysis_started = None;
        }
    }

    fn render_recognition_toggle(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let (label, fill) = if self.recognition_enabled {
            (tr!("Erkennung an", "Recognition on"), RECOGNITION_ON)
        } else {
            (tr!("Erkennung aus", "Recognition off"), RECOGNITION_OFF)
        };
        let response = ui.add(
            egui::Button::new(egui::RichText::new(label).color(egui::Color32::WHITE)).fill(fill),
        );
        if response.clicked() {
            self.recognition_enabled = !self.recognition_enabled;
            app_log::info(
                app_log::Area::Recognition,
                if self.recognition_enabled {
                    "Titelerkennung eingeschaltet"
                } else {
                    "Titelerkennung ausgeschaltet"
                },
            );
            #[cfg(target_os = "windows")]
            {
                self.slot.recognition_needs_sync = true;
            }
            if !self.recognition_enabled {
                self.detected_tracks.clear();
            }
        }
        response
    }

    #[cfg(target_os = "windows")]
    #[expect(
        clippy::too_many_lines,
        reason = "Ein Ablauf in fester Reihenfolge; eine Aufteilung nur nach Zeilenzahl trennt zusammengehörende Zustandswechsel"
    )]
    fn poll_tracks(&mut self) {
        while let Ok(message) = self.slot.track_receiver.try_recv() {
            match message {
                Ok(tracks::Message::Detected { tracks }) => {
                    if !self.recognition_enabled {
                        continue;
                    }
                    let mut unique = Vec::new();
                    let mut ids = std::collections::HashSet::new();
                    for track in tracks {
                        if track.valid() && ids.insert(track.id.clone()) {
                            unique.push(track);
                        }
                    }
                    let changed = unique.len() != self.detected_tracks.len()
                        || unique
                            .iter()
                            .zip(&self.detected_tracks)
                            .any(|(new, old)| new.id != old.id);
                    if changed {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("{} Titel auf der Seite erkannt", unique.len()),
                        );
                    }
                    self.detected_tracks = unique;
                }
                Ok(tracks::Message::Add {
                    track,
                    duration,
                    playlist,
                    details,
                }) => {
                    app_log::debug(
                        app_log::Area::Tasks,
                        format!(
                            "Titel {} über den Webplayer vorgemerkt, Länge auf der Seite: {}",
                            track.id,
                            duration.as_deref().unwrap_or("–")
                        ),
                    );
                    let id = track.id.clone();
                    let added = self.add_tracks(std::iter::once(track));
                    if let Some(playlist) = &playlist {
                        self.remember_playlist([id.clone()], playlist);
                    }
                    // Artist, album and year of the line, only for the ID of the queued
                    // track and after the same checks as in the page analysis.
                    if let Some(details) = details
                        .and_then(tracks::TrackDetails::checked)
                        .filter(|details| details.id == id && added)
                    {
                        self.remember_tags(&id, &details);
                    }
                    // The length reported by the web player is more accurate than the
                    // display rounded to full seconds. If it is much shorter, it was a
                    // section; then the advertisement applies.
                    let played = self.played_duration(&id);
                    let shown = duration.as_deref().and_then(tracks::duration_seconds);
                    let length = match (played, shown) {
                        (Some(played), Some(shown)) if played + 2.0 < shown => Some(shown),
                        (played, shown) => played.or(shown),
                    };
                    if let Some(seconds) = length {
                        app_log::debug(
                            app_log::Area::Tasks,
                            format!(
                                "Länge für {id}: {seconds:.3} s ({})",
                                if length == played {
                                    "Wiedergabe"
                                } else {
                                    "Seite"
                                }
                            ),
                        );
                        self.remember_durations([(id.clone(), seconds)]);
                    }
                    if added && self.slot.automatic_recording.is_none() {
                        self.start_automatic_recording(Some(&id));
                    }
                }
                Ok(tracks::Message::NowPlaying {
                    title,
                    artist,
                    album,
                    artwork,
                }) => {
                    let usable = |text: &String| {
                        !text.trim().is_empty()
                            && text.len() <= 1024
                            && !text.chars().any(char::is_control)
                    };
                    let title = title.filter(usable);
                    let artist = artist.filter(usable);
                    let album = album.filter(usable);
                    if (&artist, &album) != (&self.slot.playing_artist, &self.slot.playing_album) {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!(
                                "Medien-Metadaten: Künstler {}, Album {}, Bild {}",
                                artist.as_deref().unwrap_or("–"),
                                album.as_deref().unwrap_or("–"),
                                artwork.as_deref().unwrap_or("–")
                            ),
                        );
                    }
                    self.slot.playing_artist = artist;
                    self.slot.playing_album = album;
                    if title != self.slot.playing_title {
                        app_log::debug(
                            app_log::Area::Recognition,
                            match &title {
                                Some(title) => format!("Aktueller Titel: {title}"),
                                None => "Kein aktueller Titel".into(),
                            },
                        );
                    }
                    self.slot.playing_title = title;
                }
                Ok(tracks::Message::CurrentTrack { track }) => {
                    let track = track.filter(tracks::Track::valid);
                    let id = track.as_ref().map(|track| track.id.as_str());
                    if id
                        != self
                            .slot
                            .current_track
                            .as_ref()
                            .map(|track| track.id.as_str())
                    {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Aktuelle Titel-ID: {}", id.unwrap_or("keine")),
                        );
                    }
                    self.slot.current_track = track;
                }
                Ok(tracks::Message::Playback { state }) => {
                    if state != self.slot.playback_state {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Wiedergabezustand: {state:?}"),
                        );
                    }
                    if state.is_none() {
                        // Only one navigation does not report a state: new document.
                        self.slot.track_boundary = None;
                        self.slot.previous_track_boundary = None;
                        // A new document ends the ongoing playback. The own navigation to
                        // the track is before `Playing`.
                        let playing = self.slot.automatic_recording.as_ref().is_some_and(|run| {
                            matches!(run.phase(), automatic_recording::Phase::Playing(_))
                        });
                        if playing {
                            self.abort_automatic_recording(tr!(
                                "Die Seite wurde während der Aufnahme neu geladen oder verlassen",
                                "The page was reloaded or left during the recording"
                            ));
                        }
                    }
                    self.slot.playback_state = state;
                    if state == Some(tracks::PlaybackState::Playing) {
                        match self
                            .slot
                            .automatic_recording
                            .as_ref()
                            .map(automatic_recording::Run::phase)
                        {
                            Some(automatic_recording::Phase::Preroll(_)) => {
                                self.abort_automatic_recording(tr!(
                                    "Während des Vorlaufs wurde eine Wiedergabe gestartet",
                                    "Playback was started during the pre-roll"
                                ));
                            }
                            Some(automatic_recording::Phase::WaitingForSilence { .. }) => {
                                if let Err(error) = self.pause_webplayer() {
                                    self.abort_automatic_recording(&error);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(tracks::Message::MediaPosition {
                    track,
                    position,
                    received_at,
                }) => {
                    let origin = received_at
                        .and_then(|received| MediaOrigin::from_observation(position, received));
                    if !track.valid() || origin.is_none() {
                        app_log::info(
                            app_log::Area::Recognition,
                            "Ungültige Medienzeitbeobachtung verworfen",
                        );
                        continue;
                    }
                    self.slot.media_progress = Some((track.id.clone(), position));
                    if let (Some(observation), Some(origin)) =
                        (&mut self.slot.track_boundary, origin)
                    {
                        if observation.track.id == track.id
                            && observation.track.title == track.title
                            && !observation.interrupted
                            && observation.end.is_none()
                        {
                            if let Some(current) = &mut observation.media_origin {
                                current.include(origin);
                            } else {
                                observation.media_origin = Some(MediaOrigin {
                                    earliest: origin,
                                    latest: origin,
                                    samples: 1,
                                });
                                app_log::debug(
                                    app_log::Area::Recognition,
                                    format!(
                                        "Medienzeit-Rückrechnung für Titel {} begonnen",
                                        track.id
                                    ),
                                );
                            }
                        } else {
                            app_log::debug(
                                app_log::Area::Recognition,
                                "Medienzeitbeobachtung passt nicht zum aktiven Titel",
                            );
                        }
                    } else {
                        app_log::debug(
                            app_log::Area::Recognition,
                            "Medienzeitbeobachtung ohne aktiven Titel",
                        );
                    }
                }
                Ok(tracks::Message::TrackBoundary {
                    boundary,
                    track,
                    position,
                    duration,
                    reason,
                    trigger,
                    received_at,
                }) => {
                    let valid = track.valid()
                        && position.is_finite()
                        && duration.is_finite()
                        && position >= 0.0
                        && duration > 0.0;
                    if valid {
                        app_log::debug(app_log::Area::Recognition,
                            format!(
                                "Titelgrenze {boundary:?}: Titel {}, Position {position:.3} s, Dauer {duration:.3} s{}{}",
                                track.id,
                                reason
                                    .map(|reason| format!(", Grund {reason:?}"))
                                    .unwrap_or_default(),
                                trigger
                                    .as_ref()
                                    .map(|trigger| format!(", Ereignis {:.32}", trigger.event))
                                    .unwrap_or_default(),
                            ),
                        );
                    } else {
                        app_log::info(
                            app_log::Area::Recognition,
                            format!("Titelgrenze {boundary:?} mit ungültigen Werten verworfen"),
                        );
                    }
                    let shortened = (valid && matches!(boundary, tracks::TrackBoundary::Start))
                        .then(|| self.shortened_playback(&track.id, duration))
                        .flatten();
                    if let Some(reason) = &shortened {
                        let current = self
                            .slot
                            .automatic_recording
                            .as_ref()
                            .is_some_and(|run| run.track().id == track.id);
                        if current {
                            self.abort_automatic_recording(reason);
                        } else {
                            app_log::info(app_log::Area::Webplayer, reason);
                        }
                    }
                    if valid {
                        let mut retitled = None;
                        let stop = match (self.slot.automatic_recording.as_mut(), boundary) {
                            (Some(run), tracks::TrackBoundary::Start) => {
                                if run.playback_started(&track, std::time::Instant::now(), duration)
                                {
                                    retitled = run.retitle(&track.title);
                                } else if matches!(
                                    run.phase(),
                                    automatic_recording::Phase::WaitingForPlayback(_)
                                        | automatic_recording::Phase::Playing(_)
                                ) {
                                    self.abort_automatic_recording(tr!(
                                        "Wiedergabe gehört nicht zur aktuellen Aufgabe",
                                        "Playback does not belong to the current task"
                                    ));
                                }
                                false
                            }
                            (Some(run), tracks::TrackBoundary::End) => run.playback_ended(&track),
                            (Some(run), tracks::TrackBoundary::Interrupted)
                                if run.interrupted(&track) =>
                            {
                                self.abort_automatic_recording_with_media(
                                    tr!(
                                        "Wiedergabe wurde vor dem Titelende unterbrochen",
                                        "Playback was interrupted before the end of the track"
                                    ),
                                    Some((reason, trigger.as_ref())),
                                );
                                false
                            }
                            _ => false,
                        };
                        if let Some(old) = retitled {
                            self.apply_player_title(&track.id, &old, &track.title);
                        }
                        if stop {
                            if let Err(error) = self.pause_webplayer() {
                                self.abort_automatic_recording(&error);
                            } else {
                                self.stop_recording();
                            }
                        }
                        match boundary {
                            tracks::TrackBoundary::Start => {
                                // A cutout is not intended to replace the known length.
                                if shortened.is_none() {
                                    self.remember_durations([(track.id.clone(), duration)]);
                                }
                                self.slot.previous_track_boundary =
                                    self.slot.track_boundary.replace(TrackBoundaryObservation {
                                        track,
                                        start: position,
                                        end: None,
                                        duration,
                                        interrupted: false,
                                        interruption_reason: None,
                                        interruption_trigger: None,
                                        capture_started: self.slot.process_recording_started,
                                        start_received_frame: received_frame(
                                            self.slot.process_recording_started,
                                            received_at,
                                        ),
                                        end_received_frame: None,
                                        media_origin: None,
                                    });
                            }
                            tracks::TrackBoundary::End => {
                                if let Some(observation) = &mut self.slot.track_boundary {
                                    if observation.track.id == track.id
                                        && observation.track.title == track.title
                                        && !observation.interrupted
                                    {
                                        observation.end = Some(position);
                                        observation.duration = duration;
                                        if let Some(origin) = observation.media_origin {
                                            app_log::debug(app_log::Area::Recognition,
                                                format!(
                                                    "Medienzeit-Rückrechnung für Titel {}: {} Werte, QPC {}–{} (100 ns)",
                                                    track.id,
                                                    origin.samples,
                                                    origin.earliest,
                                                    origin.latest
                                                ),
                                            );
                                        }
                                        if observation.capture_started
                                            == self.slot.process_recording_started
                                        {
                                            observation.end_received_frame = received_frame(
                                                self.slot.process_recording_started,
                                                received_at,
                                            );
                                        }
                                    }
                                }
                            }
                            tracks::TrackBoundary::Interrupted => {
                                if let Some(observation) = &mut self.slot.track_boundary {
                                    if observation.track.id == track.id
                                        && observation.track.title == track.title
                                    {
                                        observation.interrupted = true;
                                        observation.interruption_reason = reason;
                                        if let Some(trigger) = trigger {
                                            let valid = !trigger.event.is_empty()
                                                && trigger.event.len() <= 32
                                                && trigger
                                                    .event
                                                    .chars()
                                                    .all(|c| c.is_ascii_lowercase())
                                                && trigger.position.is_none_or(|value| {
                                                    value.is_finite() && value >= 0.0
                                                })
                                                && trigger.duration.is_none_or(|value| {
                                                    value.is_finite() && value >= 0.0
                                                });
                                            if valid {
                                                observation.interruption_trigger = Some(trigger);
                                            } else {
                                                observation.interruption_trigger = None;
                                                self.track_status = tr!(
                                                    "Ungültige Diagnose zum Medienereignis.",
                                                    "Invalid diagnosis for the media event."
                                                )
                                                .into();
                                                app_log::info(
                                                    app_log::Area::Recognition,
                                                    &self.track_status,
                                                );
                                            }
                                        } else {
                                            observation.interruption_trigger = None;
                                        }
                                        observation.end = None;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(tracks::Message::MediaEvent {
                    event,
                    position,
                    duration,
                    paused,
                    track,
                }) => {
                    // Only for the log; track boundaries and recording do not evaluate this
                    // message.
                    let seconds = |value: Option<f64>| {
                        value
                            .filter(|value| value.is_finite() && *value >= 0.0)
                            .map_or_else(|| "–".to_owned(), |value| format!("{value:.3} s"))
                    };
                    let track = track.filter(tracks::Track::valid).map_or_else(
                        || "ohne Titel".to_owned(),
                        |track| format!("Titel „{}“", track.title),
                    );
                    app_log::debug(
                        app_log::Area::Webplayer,
                        format!(
                            "Medienereignis {}: Position {}, Dauer {}, {}, {track}",
                            event.name(),
                            seconds(position),
                            seconds(duration),
                            if paused { "pausiert" } else { "läuft" },
                        ),
                    );
                }
                Ok(tracks::Message::RecognitionReady) => {
                    app_log::debug(
                        app_log::Area::Recognition,
                        "Titelerkennung der Seite bereit",
                    );
                    self.slot.track_boundary = None;
                    self.slot.previous_track_boundary = None;
                    self.slot.media_progress = None;
                    self.slot.recognition_needs_sync = true;
                    self.slot.page_lock_sent = None;
                }
                Ok(tracks::Message::OpenAnalysis) => {
                    app_log::debug(
                        app_log::Area::Recognition,
                        "Seitenanalyse über den Webplayer angefordert",
                    );
                    self.start_analysis();
                }
                Ok(tracks::Message::AnalysisResult {
                    id,
                    tracks,
                    details,
                    playlist,
                    structure,
                }) => {
                    if let Some(structure) = structure {
                        let text: String = structure.to_string().chars().take(8000).collect();
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Seitenaufbau bei Seitenanalyse {id}: {text}"),
                        );
                    }
                    if self.selection_open
                        && self.analysis_started.is_some()
                        && self.analysis_id == id
                    {
                        let mut unique = Vec::new();
                        let mut ids = std::collections::HashSet::new();
                        for track in tracks {
                            if track.valid() && ids.insert(track.id.clone()) {
                                unique.push(track);
                            }
                        }
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Seitenanalyse {id}: {} Titel gefunden", unique.len()),
                        );
                        self.selection_details = details
                            .into_iter()
                            .filter_map(tracks::TrackDetails::checked)
                            .filter(|details| ids.contains(&details.id))
                            .map(|details| (details.id.clone(), details))
                            .collect();
                        self.selection_cover_images.clear();
                        self.selection_cover_bytes.clear();
                        self.selection_covers.clear();
                        self.selection = unique.into_iter().map(|track| (track, true)).collect();
                        self.selection_playlist = playlist;
                        self.analysis_started = None;
                    } else {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Veraltetes Ergebnis der Seitenanalyse {id} verworfen"),
                        );
                    }
                }
                Ok(tracks::Message::NowPlayingCover { title, bytes }) => {
                    match decode_cover(&bytes) {
                        Ok(_) => self.slot.playing_cover = Some((title, bytes)),
                        Err(error) => app_log::debug(
                            app_log::Area::Recognition,
                            format!("Coverbild aus den Medien-Metadaten verworfen: {error}"),
                        ),
                    }
                }
                Ok(tracks::Message::TrackCover { track, bytes }) => {
                    #[cfg(target_os = "windows")]
                    if self.tasks.iter().any(|task| task.id == track) {
                        match decode_cover(&bytes) {
                            Ok(_) => self.remember_cover(&track, &bytes, "Seite"),
                            Err(error) => app_log::debug(
                                app_log::Area::Tasks,
                                format!("Coverbild für Titel {track} verworfen: {error}"),
                            ),
                        }
                    }
                }
                Ok(tracks::Message::TrackDetails { details }) => {
                    #[cfg(target_os = "windows")]
                    self.take_page_details(details);
                    #[cfg(not(target_os = "windows"))]
                    let _ = details;
                }
                Ok(tracks::Message::Cover {
                    analysis,
                    track,
                    bytes,
                }) => {
                    let current = self.selection_open
                        && self.analysis_started.is_none()
                        && self.analysis_id == analysis
                        && self.selection.iter().any(|(known, _)| known.id == track);
                    if !current {
                        continue;
                    }
                    match decode_cover(&bytes) {
                        Ok(image) => {
                            self.selection_cover_bytes.insert(track.clone(), bytes);
                            self.selection_cover_images.push((track, image));
                        }
                        Err(error) => app_log::debug(
                            app_log::Area::Recognition,
                            format!("Coverbild für Titel {track} verworfen: {error}"),
                        ),
                    }
                }
                Err(error) => {
                    if self.selection_open && self.analysis_started.is_some() {
                        self.analysis_started = None;
                        self.analysis_error =
                            trf!("Seitenanalyse: {error}", "Page analysis: {error}");
                        app_log::info(app_log::Area::Recognition, &self.analysis_error);
                    } else {
                        self.track_status =
                            trf!("Titelerkennung: {error}", "Track recognition: {error}");
                        app_log::info(app_log::Area::Recognition, &self.track_status);
                    }
                }
            }
        }
        // Only after all messages: Track ID, Metadata and Trackstart arrive separately.
        #[cfg(target_os = "windows")]
        self.fill_tags_from_player();
    }

    #[cfg(target_os = "windows")]
    fn render_recording(&mut self, ui: &mut egui::Ui) {
        self.render_audio_output_warning(ui);
        settings_hint(
            ui,
            tr!("Aufgenommen wird der Browserprozess des Webplayers. Andere Medien im selben Profil können mit aufgenommen werden. Titelstart und -ende müssen manuell gesteuert werden.", "The web player's browser process is recorded. Other media in the same profile may be recorded too. Track start and end must be controlled manually."),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            self.render_webplayer_recording_button(ui);
            if self.slot.process_recording.is_none()
                && ui
                    .add_enabled(
                        self.webplayer_recording_can_start(),
                        egui::Button::new(tr!(
                            "Diagnoseaufnahme starten",
                            "Start diagnostic recording"
                        )),
                    )
                    .on_hover_text(tr!(
                        "WAV zur Diagnose behalten; keine FLAC und kein Verlauf.",
                        "Keep WAV for diagnosis; no FLAC and no history."
                    ))
                    .clicked()
            {
                self.start_process_recording(true);
            }
        });
        if !self.slot.recording_status.is_empty() {
            ui.label(&self.slot.recording_status);
        }
    }

    /// Gaps in the ongoing recording from the track position; their positions are only known
    /// exactly in the finished file.
    #[cfg(target_os = "windows")]
    fn running_gaps(&self, outcome: gap_log::Outcome) -> Option<gap_log::Report> {
        let take = &self.slot.take;
        let frames = |seconds: f64| {
            numeric::saturating_u64((seconds * f64::from(process_capture::SAMPLE_RATE)).round())
        };
        let places: Vec<_> = take
            .levels
            .gap_marks(take.base.as_ref()?)
            .into_iter()
            .map(|(from, to)| gap_log::Place {
                gap: process_capture::Gap {
                    start: frames(from),
                    frames: frames(to - from),
                },
                found_in_content: false,
            })
            .collect();
        (!places.is_empty()).then(|| gap_log::Report {
            track_id: take.track_id.clone(),
            title: take.title.clone(),
            repeat: take
                .track_id
                .as_ref()
                .is_some_and(|id| self.gap_retries.contains_key(id)),
            places,
            complete: true,
            trimmed: None,
            outcome,
        })
    }

    /// Holds the gaps of a failed or aborted recording.
    #[cfg(target_os = "windows")]
    fn log_lost_gaps(&mut self, reason: &str) {
        let outcome = gap_log::Outcome::Unrepaired(reason.to_owned());
        if let Some(report) = self.running_gaps(outcome) {
            self.gap_log.add(report);
        }
    }

    /// What the web player is reporting. Track IDs, frames and timestamps are only in the
    /// reference text.
    #[cfg(target_os = "windows")]
    fn render_player_diagnostics(&self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Webplayer").strong());
        let state = self.slot.playback_state.map_or(
            tr!("Noch keine Meldung", "No report yet"),
            tracks::PlaybackState::description,
        );
        ui.label(egui::RichText::new(trf!("Zustand: {state}", "State: {state}")).color(MUTED));
        let observed = self.slot.track_boundary.as_ref();
        if let Some(track) = &self.slot.current_track {
            // Otherwise, the line below already calls the same track.
            if observed.is_none_or(|observation| observation.track.id != track.id) {
                ui.label(
                    egui::RichText::new(trf!(
                        "Titel im Webplayer: „{}“ · Anfang noch nicht erkannt",
                        "Track in the web player: “{}” · start not recognised yet",
                        track.title
                    ))
                    .color(MUTED),
                )
                .on_hover_text(trf!("Titel-ID: {}", "Track ID: {}", track.id));
            }
        }
        for (label, open_end, observation) in [
            (
                tr!("Beobachteter Titel", "Observed track"),
                tr!("Ende noch nicht erreicht", "End not reached yet"),
                observed,
            ),
            (
                tr!("Vorheriger Titel", "Previous track"),
                tr!("Ende nicht erkannt", "End not recognised"),
                self.slot.previous_track_boundary.as_ref(),
            ),
        ] {
            if let Some(observation) = observation {
                ui.label(
                    egui::RichText::new(format!("{label}: {}", observation.summary(open_end)))
                        .color(MUTED),
                )
                .on_hover_text(observation.technical_details());
            }
        }
        ui.add_space(6.0);
    }

    /// Gaps of this session with location, length and result, the latest recording first.
    #[cfg(target_os = "windows")]
    fn render_gap_diagnostics(&self, ui: &mut egui::Ui) {
        let running = (self.slot.take_is_live() && self.slot.take.end == take::End::Recording)
            .then(|| self.running_gaps(gap_log::Outcome::Open))
            .flatten();
        ui.label(
            egui::RichText::new(tr!(
                "Lücken in den Aufnahmen dieser Sitzung",
                "Gaps in this session's recordings"
            ))
            .strong(),
        );
        let reports: Vec<_> = running.iter().chain(self.gap_log.newest_first()).collect();
        if reports.is_empty() {
            ui.label(
                egui::RichText::new(tr!(
                    "Keine Lücke in der Musik erkannt.",
                    "No gap in the music detected."
                ))
                .color(MUTED),
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("gap_diagnostics")
                .max_height(220.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    for report in reports {
                        ui.horizontal_wrapped(|ui| {
                            let kind = if report.repeat { " (Wiederholung)" } else { "" };
                            ui.label(
                                egui::RichText::new(format!("{}{kind}", report.title)).strong(),
                            );
                            let color = match &report.outcome {
                                outcome if outcome.fixed() => TASK_DONE,
                                gap_log::Outcome::Unrepaired(_) => level_view::FAULT,
                                _ => GAP_COLOR,
                            };
                            ui.label(egui::RichText::new(report.outcome.text()).color(color));
                        });
                        for line in report.lines() {
                            ui.label(egui::RichText::new(format!("    {line}")).color(MUTED));
                        }
                    }
                });
        }
        ui.add_space(6.0);
    }

    /// Applies track, location and position of the ongoing recording to the signal level
    /// display. In the automatic run, everything stops after the reported track end.
    #[cfg(target_os = "windows")]
    fn follow_take(&mut self) {
        if !self.slot.take_is_live() || self.slot.take.end != take::End::Recording {
            return;
        }
        if let Some(run) = &self.slot.automatic_recording {
            let track = run.track();
            self.slot.take.track_id = Some(track.id.clone());
            self.slot.take.title.clone_from(&track.title);
        }
        let ended = self
            .slot
            .take
            .base
            .is_some_and(|base| base.end_frame.is_some());
        let update = self
            .slot
            .observed_take()
            .filter(|_| !ended || self.slot.take.track_id.is_none())
            .map(|observation| {
                (
                    observation.track.clone(),
                    observation
                        .start_received_frame
                        .map(|start_frame| level_view::Timebase {
                            start_frame,
                            start_seconds: observation.start,
                            end_frame: observation.end_received_frame,
                        }),
                    track_progress(observation, self.slot.media_progress.as_ref()),
                )
            });
        let id = update
            .as_ref()
            .map(|(track, ..)| track.id.clone())
            .or_else(|| self.slot.take.track_id.clone());
        let about = id.and_then(|id| {
            track_about(self.task_tags.get(&id)).or_else(|| self.task_group(&id).map(str::to_owned))
        });
        let take = &mut self.slot.take;
        take.about = about;
        if let Some((track, base, progress)) = update {
            take.title = track.title;
            take.base = base;
            if let Some((position, duration)) = progress {
                take.position = position;
                take.duration = duration;
            }
        }
    }

    /// Read the last recorded audio in the background so that the signal level indicator
    /// shows something after the start.
    #[cfg(target_os = "windows")]
    fn load_last_take(&mut self, ctx: &egui::Context) {
        let finished = self.history.iter().map(|entry| take::Candidate {
            path: entry.path.clone(),
            track_id: entry.track_id.clone(),
            title: entry.title.clone(),
            about: about_text(
                entry.artist.as_deref(),
                entry.album.as_deref(),
                entry.year.as_deref(),
            ),
            completed: Some(entry.completed_unix_seconds),
        });
        // Recordings with gaps are not in the history, but as an output of their task.
        let unfinished = self.task_outputs.iter().map(|(id, path)| take::Candidate {
            path: path.clone(),
            track_id: Some(id.clone()),
            title: self
                .tasks
                .iter()
                .find(|track| track.id == *id)
                .map(|track| track.title.clone()),
            about: track_about(self.task_tags.get(id)),
            completed: None,
        });
        let candidates: Vec<_> = finished.chain(unfinished).collect();
        if candidates.is_empty() {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("last-take".into())
            .spawn(move || {
                if sender.send(take::load_newest(candidates)).is_ok() {
                    repaint.request_repaint();
                }
            });
        match spawned {
            Ok(_) => self.last_take = Some(receiver),
            Err(error) => app_log::info(
                app_log::Area::Recording,
                format!("Letzte Aufnahme für die Pegelanzeige nicht gelesen: {error}"),
            ),
        }
    }

    /// Shows the read last recording if no new one has begun in the meantime.
    #[cfg(target_os = "windows")]
    fn poll_last_take(&mut self) {
        use std::sync::mpsc::TryRecvError;

        let result = match self
            .last_take
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv)
        {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(result)) => result,
            Some(Err(TryRecvError::Disconnected)) => Err(tr!(
                "Lesethread unerwartet beendet",
                "Reading thread ended unexpectedly"
            )
            .into()),
        };
        self.last_take = None;
        match result {
            Ok(Some(take)) if self.slot.take.title.is_empty() && !self.slot.take_is_live() => {
                self.slot.take = take;
                let outcome = gap_log::Outcome::Unrepaired(
                    tr!(
                        "Die zuletzt gespeicherte Datei enthält die Stille",
                        "The last saved file contains the silence"
                    )
                    .into(),
                );
                if let Some(mut report) = self.running_gaps(outcome) {
                    report.trimmed = Some(0);
                    for place in &mut report.places {
                        place.found_in_content = true;
                    }
                    self.gap_log.add(report);
                }
            }
            Ok(_) => {}
            Err(error) => app_log::info(
                app_log::Area::Recording,
                format!("Letzte Aufnahme für die Pegelanzeige nicht gelesen: {error}"),
            ),
        }
    }

    /// Find the cover to the track of the signal level indicator. A found image remains,
    /// even if the task is removed after saving together with the image file.
    #[cfg(target_os = "windows")]
    fn update_take_cover(&mut self, ctx: &egui::Context) {
        const RETRY: std::time::Duration = std::time::Duration::from_secs(1);

        let take = &self.slot.take;
        let key = take.track_id.as_ref().unwrap_or(&take.title);
        if *key != self.take_cover.key {
            self.take_cover = TakeCover {
                key: key.clone(),
                ..TakeCover::default()
            };
        }
        let now = std::time::Instant::now();
        if key.is_empty()
            || self.take_cover.texture.is_some()
            || self.take_cover.next_check.is_some_and(|next| now < next)
        {
            return;
        }
        self.take_cover.next_check = Some(now + RETRY);
        let stored = || {
            let folder = self.task_covers_dir.as_deref()?;
            task_store::load_cover(folder, take.track_id.as_deref()?).ok()?
        };
        // An unreadable picture was already reported at reception.
        let image = take
            .cover
            .clone()
            .or_else(stored)
            .and_then(|bytes| decode_cover(&bytes).ok())
            .and_then(|image| history_covers::shrink(image, 256));
        if let Some(image) = image {
            self.take_cover.texture =
                Some(ctx.load_texture("take-cover", image, egui::TextureOptions::LINEAR));
        }
    }

    /// Data of the card with the signal level indicator: the ongoing recording, otherwise
    /// the last one ended.
    #[cfg(target_os = "windows")]
    fn recording_card(&self) -> RecordingCard<'_> {
        let take = &self.slot.take;
        let live = self.slot.take_is_live();
        let empty = !live && take.title.is_empty();
        let placed = take.base.is_some() && take.duration > 0.0;
        let gaps = take.gaps();
        let (status, status_color, hint) = match &take.end {
            _ if empty => (String::new(), MUTED, None),
            take::End::Cancelled => (tr!("abgebrochen", "cancelled").to_owned(), MUTED, None),
            take::End::Failed(reason) => (
                tr!("Fehler", "Error").to_owned(),
                level_view::FAULT,
                Some(reason.clone()),
            ),
            running_or_saved => {
                let status = match running_or_saved {
                    take::End::Recording if placed => {
                        format!("{:.0} %", take.position / take.duration * 100.0)
                    }
                    take::End::Recording => {
                        tr!("Warte auf den Titelstart", "Waiting for the track start").to_owned()
                    }
                    take::End::Saved => tr!("gespeichert", "saved").to_owned(),
                    _ => tr!("wird gespeichert", "saving").to_owned(),
                };
                let repeat = take
                    .track_id
                    .as_ref()
                    .is_some_and(|id| self.gap_retries.contains_key(id));
                let live_gaps = self
                    .slot
                    .live_gaps
                    .as_ref()
                    .map(|gaps| live_gap_text(gaps, repeat));
                if gaps > 0 || live_gaps.is_some() {
                    let hint = live_gaps.unwrap_or_else(|| {
                        trf!(
                            "{gaps} {} in der Musik, in der Anzeige rot markiert.",
                            "{gaps} {} in the music, marked red in the display.",
                            if gaps == 1 {
                                tr!("Lücke", "gap")
                            } else {
                                tr!("Lücken", "gaps")
                            }
                        )
                    });
                    (
                        trf!("{status} · Lücke", "{status} · gap"),
                        level_view::FAULT,
                        Some(hint),
                    )
                } else {
                    (status, TASK_DONE, None)
                }
            }
        };
        RecordingCard {
            cover: self.take_cover.texture.as_ref(),
            title: if take.title.is_empty() && live {
                tr!("Webplayer-Aufnahme", "Web player recording")
            } else {
                &take.title
            },
            about: take.about.as_deref(),
            time: placed.then(|| {
                if live {
                    format!("{} / {}", clock(take.position), clock(take.duration))
                } else {
                    clock(take.duration)
                }
            }),
            status,
            status_color,
            hint,
            levels: &take.levels,
            view: level_view::View {
                base: take.base,
                hint: if live {
                    tr!("Warte auf den Titelstart", "Waiting for the track start")
                } else if !empty {
                    tr!("Kein Titelstart erkannt", "No track start detected")
                } else if self.last_take.is_some() {
                    tr!("Letzte Aufnahme wird gelesen …", "Reading last recording …")
                } else {
                    tr!("Noch keine Aufnahme", "No recording yet")
                },
                position: take.position,
                duration: take.duration,
                broken_at: take.broken_at,
                live,
            },
        }
    }

    /// Map above the task table: track, time, status and the large signal level indicator.
    #[cfg(target_os = "windows")]
    fn render_recording_card(ui: &mut egui::Ui, card: &RecordingCard<'_>) {
        egui::Frame::default()
            .fill(SURFACE)
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(48, 57, 70)))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    if card.view.live {
                        // Red dot that pulsates slowly, like a recording lamp.
                        let (dot, _) =
                            ui.allocate_exact_size(egui::vec2(12.0, 20.0), egui::Sense::hover());
                        let pulse = numeric::f32_from_f64(
                            (ui.input(|input| input.time) * std::f64::consts::PI).sin(),
                        );
                        ui.painter().circle_filled(
                            dot.center(),
                            5.0,
                            RECORDING_DOT.gamma_multiply(0.7 + 0.3 * pulse),
                        );
                    }
                    let (label, color) = if card.view.live {
                        ("AUFNAHME", RECORDING_DOT)
                    } else {
                        ("ZULETZT AUFGENOMMEN", MUTED)
                    };
                    ui.label(egui::RichText::new(label).size(11.0).strong().color(color));
                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let status = ui.label(
                            egui::RichText::new(&card.status)
                                .strong()
                                .color(card.status_color),
                        );
                        if let Some(hint) = &card.hint {
                            status.on_hover_text(hint);
                        }
                        if let Some(time) = &card.time {
                            ui.label(egui::RichText::new(time).monospace().size(14.0));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let title = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(card.title).size(17.0).strong(),
                                )
                                .truncate(),
                            );
                            title.on_hover_text(card.title);
                            if let Some(about) = card.about {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(about).color(MUTED))
                                        .truncate(),
                                );
                            }
                        });
                    });
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let side = egui::vec2(level_view::HEIGHT, level_view::HEIGHT);
                    let (rect, _) = ui.allocate_exact_size(side, egui::Sense::hover());
                    paint_cover(ui, rect, card.cover);
                    level_view::show(ui, card.levels, &card.view, std::time::Instant::now());
                });
            });
        ui.add_space(6.0);
    }

    #[cfg(target_os = "windows")]
    fn webplayer_recording_can_start(&self) -> bool {
        !self.audio_output_blocks()
            && self.slot.recording_profile.is_some()
            && self.slot.webview.is_some()
            && self.slot.process_recording.is_none()
            && self.slot.conversion.is_none()
            && !self.convert_page.running()
            && matches!(
                self.output_format,
                Some(output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac)
            )
    }

    #[cfg(target_os = "windows")]
    fn pause_webplayer(&self) -> Result<(), String> {
        #[cfg(test)]
        PAUSE_REQUESTS.with(|count| count.set(count.get() + 1));
        self.slot
            .webview
            .as_ref()
            .ok_or_else(|| {
                tr!(
                    "Webplayer ist nicht verfügbar",
                    "Web player is not available"
                )
                .to_owned()
            })?
            .evaluate_script(
                "document.querySelectorAll('audio,video').forEach(element => element.pause());",
            )
            .map_err(|error| {
                trf!(
                    "Wiedergabe konnte nicht angehalten werden: {error}",
                    "Playback could not be paused: {error}"
                )
            })
    }

    #[cfg(target_os = "windows")]
    fn retry_unverified_tasks(&mut self) {
        let Some(path) = &self.task_outputs_path else {
            self.track_status = tr!(
                "Aufgabenausgaben sind nicht verfügbar.",
                "Task outputs are not available."
            )
            .into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        };
        let mut outputs = self.task_outputs.clone();
        outputs.retain(|id, _| !self.tasks.iter().any(|track| &track.id == id));
        match task_store::save_outputs(path, &outputs) {
            Ok(()) => {
                self.task_outputs = outputs;
                self.task_errors.clear();
                let before = self.task_aborts.len();
                self.task_aborts
                    .retain(|id, _| !self.tasks.iter().any(|track| &track.id == id));
                if self.task_aborts.len() != before {
                    self.save_task_aborts();
                }
                self.track_status = tr!(
                    "Aufgenommene Titel erneut vorgemerkt; Dateien bleiben erhalten.",
                    "Recorded tracks queued again; files are kept."
                )
                .into();
            }
            Err(error) => {
                self.track_status = trf!(
                    "Aufgabenstatus konnte nicht gespeichert werden: {error}",
                    "Task status could not be saved: {error}"
                );
            }
        }
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    /// Takes over the track text of the web player for a task whose list had shown a
    /// different text. Decisive is the ID; file name, tags and history follow the web
    /// player.
    #[cfg(target_os = "windows")]
    fn apply_player_title(&mut self, id: &str, old: &str, title: &str) {
        self.slot.retitled = true;
        let mut updated = self.tasks.clone();
        if let Some(task) = updated.iter_mut().find(|task| task.id == id) {
            title.clone_into(&mut task.title);
        }
        match task_store::save(&updated) {
            Ok(()) => self.tasks = updated,
            Err(error) => app_log::info(
                app_log::Area::Tasks,
                format!("Aufgabenliste mit dem neuen Titel nicht gespeichert: {error}"),
            ),
        }
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Titel laut Webplayer „{title}“ statt „{old}“ (ID {id}); Datei, Tags und Verlauf verwenden den Titel des Webplayers"
            ),
        );
    }

    /// Assigns a gap reported during the recording. In the music it lies when it begins
    /// between the received start and the received end of the running track; in front of it
    /// lies the lead, which is later cut off.
    #[cfg(target_os = "windows")]
    fn note_live_gap(
        live_gaps: &mut Option<LiveGaps>,
        run: Option<&automatic_recording::Run>,
        observation: Option<&TrackBoundaryObservation>,
        gap: process_capture::Gap,
    ) {
        let rate = process_capture::SAMPLE_RATE;
        let ms = gap.frames * 1000 / u64::from(rate);
        let running = run.map(|run| run.track().id.as_str());
        let place = observation
            .filter(|observation| running == Some(observation.track.id.as_str()))
            .and_then(|observation| {
                let start = observation.start_received_frame?;
                let in_music = gap.start >= start
                    && observation
                        .end_received_frame
                        .is_none_or(|end| gap.start < end);
                in_music.then(|| {
                    (
                        observation.track.title.clone(),
                        observation.start
                            + numeric::f64_from_u64(gap.start - start) / f64::from(rate),
                    )
                })
            });
        match place {
            Some((title, at)) => {
                let live = live_gaps.get_or_insert(LiveGaps {
                    count: 0,
                    frames: 0,
                    last_at: 0.0,
                });
                live.count += 1;
                live.frames += gap.frames;
                live.last_at = at;
                app_log::warn(
                    app_log::Area::Recording,
                    format!(
                        "Lücke in der laufenden Aufnahme von „{title}“: {ms} ms bei etwa {} im Titel",
                        clock(at)
                    ),
                );
            }
            None => app_log::debug(
                app_log::Area::Recording,
                format!(
                    "Lücke von {ms} ms bei WAV-Frame {} außerhalb des laufenden Titels",
                    gap.start
                ),
            ),
        }
    }

    /// Resets a task to “Remarked”: Output status, note and error display expire, existing
    /// files are retained. This is also possible during an automatic recording, but not for
    /// the track that is currently being recorded.
    #[cfg(target_os = "windows")]
    fn reset_task(&mut self, id: &str) {
        if self
            .slot
            .automatic_recording
            .as_ref()
            .is_some_and(|run| run.track().id == id)
        {
            self.track_status = tr!(
                "Der Titel wird gerade aufgenommen und kann nicht zurückgesetzt werden.",
                "The track is being recorded and cannot be reset."
            )
            .into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        let title = self
            .tasks
            .iter()
            .find(|track| track.id == id)
            .map_or_else(|| id.to_owned(), |track| track.title.clone());
        if self.task_outputs.contains_key(id) {
            let Some(path) = &self.task_outputs_path else {
                self.track_status = tr!(
                    "Aufgabenausgaben sind nicht verfügbar.",
                    "Task outputs are not available."
                )
                .into();
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            };
            let mut outputs = self.task_outputs.clone();
            outputs.remove(id);
            if let Err(error) = task_store::save_outputs(path, &outputs) {
                self.track_status = trf!(
                    "Aufgabenstatus konnte nicht gespeichert werden: {error}",
                    "Task status could not be saved: {error}"
                );
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
            self.task_outputs = outputs;
        }
        self.task_errors.remove(id);
        if self.task_aborts.remove(id).is_some() {
            self.save_task_aborts();
        }
        if self.task_output_notes.remove(id).is_some() {
            self.save_task_output_notes();
        }
        // A track cancelled in this session is open again afterwards.
        self.session_skipped.remove(id);
        self.track_status = trf!(
            "„{title}“ zurückgesetzt; vorhandene Dateien bleiben erhalten.",
            "“{title}” reset; existing files are kept."
        );
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    /// The automatic recording is running or waiting for the next track.
    #[cfg(target_os = "windows")]
    fn automatic_active(&self) -> bool {
        self.automatic_session || self.slot.automatic_recording.is_some()
    }

    /// Next open track, which is not running straight and has not been canceled in this
    /// session.
    #[cfg(target_os = "windows")]
    fn next_unclaimed_task(&self) -> Option<tracks::Track> {
        // The track was already running, so neither an existing output (repetition after a
        // gap) nor a pause count: “Record” also starts paused track.
        let restart = self
            .restart_next
            .as_ref()
            .and_then(|id| self.tasks.iter().find(|track| &track.id == id));
        if let Some(track) = restart {
            return Some(track.clone());
        }
        let running = self
            .slot
            .automatic_recording
            .as_ref()
            .map(|run| run.track().id.as_str());
        self.tasks
            .iter()
            .find(|track| {
                !self.task_outputs.contains_key(&track.id)
                    && !self.session_skipped.contains(&track.id)
                    && !self.task_paused.contains(&track.id)
                    && running != Some(track.id.as_str())
                    && self
                        .session_group
                        .as_ref()
                        .is_none_or(|group| self.task_group(&track.id) == group.as_deref())
            })
            .cloned()
    }

    /// Records the open track of a group one by one; `group` is the name of the album or
    /// playlist, `None` for track without a group.
    #[cfg(target_os = "windows")]
    fn start_group_recording(&mut self, group: Option<String>) {
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Gruppe aufnehmen: {}",
                group.as_deref().unwrap_or("Ohne Album oder Playlist")
            ),
        );
        self.session_group = Some(group);
        self.start_automatic_recording(None);
        if !self.automatic_active() && self.pending_start.is_none() {
            self.session_group = None;
        }
    }

    /// Starts a waiting start as soon as the web player is ready, or gives it up after
    /// `PAUSE_BEFORE_START` with a message.
    #[cfg(target_os = "windows")]
    fn drive_pending_start(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_start else {
            return;
        };
        if self.slot_not_ready().is_none() {
            let preferred = pending.preferred.clone();
            self.pending_start = None;
            self.start_automatic_recording(preferred.as_deref());
            if !self.automatic_active() {
                self.session_group = None;
            }
        } else if std::time::Instant::now() >= pending.until {
            self.pending_start = None;
            self.session_group = None;
            self.track_status = trf!(
                "Automatische Aufnahme nicht gestartet: Der Webplayer hat nicht innerhalb von {} s angehalten.", "Automatic recording not started: the web player did not pause within {} s.",
                PAUSE_BEFORE_START.as_secs()
            );
            app_log::info(app_log::Area::Tasks, &self.track_status);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Reason why no track can start right now.
    #[cfg(target_os = "windows")]
    #[must_use]
    fn slot_not_ready(&self) -> Option<&'static str> {
        if self.slot.automatic_recording.is_some() {
            Some(slot_busy())
        } else if self.audio_output_blocks() {
            Some(no_audio_output())
        } else if !self.webplayer_recording_can_start() || self.output_folder.is_none() {
            Some(tr!(
                "Webplayer, Ausgabeordner und WAV oder FLAC werden benötigt.",
                "Web player, output folder and WAV or FLAC are required."
            ))
        } else if !self.recognition_enabled {
            Some(tr!(
                "Die Titelerkennung muss eingeschaltet sein.",
                "Track recognition must be switched on."
            ))
        } else if self.slot.webview.is_none() {
            Some(tr!(
                "Der Webplayer ist noch nicht geladen.",
                "The web player is not loaded yet."
            ))
        } else if !matches!(
            self.slot.playback_state,
            Some(
                tracks::PlaybackState::Paused
                    | tracks::PlaybackState::Ended
                    | tracks::PlaybackState::NoMedia
            )
        ) {
            Some(playback_not_paused())
        } else {
            None
        }
    }

    /// Why the automatic recording cannot start now, or `None` if it can.
    #[cfg(target_os = "windows")]
    fn automatic_start_blocker(&self) -> Option<&'static str> {
        if self.audio_output_blocks() {
            Some(no_audio_output())
        } else if self.convert_page.running() {
            Some(tr!(
                "Eine Konvertierung läuft; bitte warten oder sie abbrechen.",
                "A conversion is running; please wait or cancel it."
            ))
        } else if self.tasks_load_error.is_some() {
            Some(tr!(
                "Die Aufgabenliste konnte nicht geladen werden.",
                "The task list could not be loaded."
            ))
        } else if self.task_outputs_error.is_some() || self.task_outputs_path.is_none() {
            Some(tr!(
                "Der Status der Aufgabenausgaben konnte nicht geladen werden.",
                "The status of the task outputs could not be loaded."
            ))
        } else if self.output_folder.is_none()
            || !matches!(
                self.output_format,
                Some(output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac)
            )
        {
            Some(tr!(
                "Ausgabeordner und WAV oder FLAC werden benötigt.",
                "Output folder and WAV or FLAC are required."
            ))
        } else if !self.recognition_enabled {
            Some(tr!(
                "Die Titelerkennung muss eingeschaltet sein.",
                "Track recognition must be switched on."
            ))
        } else if self.tasks.is_empty() {
            Some(tr!(
                "Es sind keine Titel vorgemerkt.",
                "No tracks are queued."
            ))
        } else if self
            .tasks
            .iter()
            .all(|track| self.task_outputs.contains_key(&track.id))
        {
            Some(tr!(
                "Keine offenen Aufgaben; aufgenommene Titel können erneut vorgemerkt werden.",
                "No open tasks; recorded tracks can be queued again."
            ))
        } else {
            None
        }
    }

    /// Starts the automatic recording of open tasks. With `preferred`, she starts with this
    /// track, then the remaining open tracks follow one after the other.
    #[cfg(target_os = "windows")]
    fn start_automatic_recording(&mut self, preferred: Option<&str>) {
        let error = self.automatic_start_blocker();
        if let Some(error) = error {
            self.track_status = trf!(
                "Automatische Aufnahme nicht gestartet: {error}",
                "Automatic recording not started: {error}"
            );
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        let preferred = match preferred {
            Some(id) => {
                let Some(track) = self
                    .tasks
                    .iter()
                    .find(|track| track.id == id && !self.task_outputs.contains_key(id))
                    .cloned()
                else {
                    self.track_status = tr!("Für diesen Titel liegt bereits eine Aufnahme vor; bitte zuerst erneut vormerken.", "This track has already been recorded; please queue it again first.").into();
                    app_log::info(app_log::Area::Tasks, &self.track_status);
                    return;
                };
                Some(track)
            }
            None => None,
        };
        if let Some(reason) = self.slot_not_ready() {
            // If the web player only runs, the app stops it itself and starts as soon as it
            // reports paused.
            if reason == playback_not_paused()
                && self.slot.playback_state == Some(tracks::PlaybackState::Playing)
            {
                match self.pause_webplayer() {
                    Ok(()) => {
                        self.pending_start = Some(PendingStart {
                            preferred: preferred.map(|track| track.id),
                            until: std::time::Instant::now() + PAUSE_BEFORE_START,
                        });
                        self.track_status = tr!(
                            "Webplayer wird angehalten; die automatische Aufnahme beginnt danach.",
                            "Pausing the web player; automatic recording starts afterwards."
                        )
                        .into();
                    }
                    Err(error) => {
                        self.track_status = trf!(
                            "Automatische Aufnahme nicht gestartet: {error}",
                            "Automatic recording not started: {error}"
                        );
                    }
                }
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
            self.track_status = trf!(
                "Automatische Aufnahme nicht gestartet: {reason}",
                "Automatic recording not started: {reason}"
            );
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        if !self.automatic_active() {
            self.session_skipped.clear();
            self.gap_retries.clear();
            self.clock_retries.clear();
            self.restart_next = None;
            let shown = self.slot.webview.as_ref().and_then(|view| view.url().ok());
            self.browse_address = browse_view::start_address(shown.as_deref());
            self.browse_error = None;
        }
        let Some(track) = preferred.or_else(|| self.next_unclaimed_task()) else {
            self.track_status = tr!(
                "Automatische Aufnahme nicht gestartet: Alle offenen Titel sind pausiert.",
                "Automatic recording not started: all open tracks are paused."
            )
            .into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        };
        if self.start_slot_run(track) {
            self.automatic_session = true;
        }
    }

    /// Starts the automatic run for `track` on `self.slot`. `false` if the recording could
    /// not begin.
    #[cfg(target_os = "windows")]
    fn start_slot_run(&mut self, track: tracks::Track) -> bool {
        let Some(run) = automatic_recording::Run::new(vec![track]) else {
            self.track_status = tr!(
                "Automatische Aufnahme: ungültige Aufgabenliste.",
                "Automatic recording: invalid task list."
            )
            .into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return false;
        };
        self.track_status = trf!(
            "Automatische Aufnahme startet: {}",
            "Automatic recording starting: {}",
            run.track().title
        );
        app_log::info(app_log::Area::Tasks, &self.track_status);
        let run_track_id = run.track().id.clone();
        self.restart_next = None;
        self.slot.automatic_recording = Some(run);
        self.slot.run_started_unix_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|elapsed| elapsed.as_secs());
        self.task_errors.remove(&run_track_id);
        self.start_process_recording(false);
        if self.slot.process_recording.is_none() {
            self.slot.automatic_recording = None;
            self.track_status = self.slot.recording_status.clone();
            self.task_errors
                .insert(run_track_id, self.slot.recording_status.clone());
            return false;
        }
        true
    }

    /// The web player is currently on the screen. The web view is its own window above the
    /// surface; as long as a dialog has to lie above it, it is parked.
    #[cfg(target_os = "windows")]
    fn slot_shown(&self) -> bool {
        self.music_shown() && self.browse.is_none()
    }

    /// The music side is open, and no dialogue has to be above it.
    #[cfg(target_os = "windows")]
    /// Moves the keyboard focus from the web views back to the main window.
    ///
    /// A parked web view keeps the Win32 keyboard focus, so key presses would still go to
    /// the web page. Clicking into the app does not take the focus back: winit handles
    /// `WM_LBUTTONDOWN` without `SetFocus` (winit 0.30.13,
    /// `platform_impl/windows/event_loop.rs`), and key messages go to the window with the
    /// focus (Win32 documentation, "About Keyboard Input"). `WebView::focus_parent` calls
    /// `SetFocus` on the parent window (wry 0.58.2, `webview2/mod.rs`).
    #[cfg(target_os = "windows")]
    fn return_keyboard_focus(&self) {
        for (name, view) in [
            ("Webplayer", self.slot.webview.as_ref()),
            ("Ansicht zum Stöbern", self.browse.as_ref()),
        ] {
            let Some(view) = view else {
                continue;
            };
            match view.focus_parent() {
                Ok(()) => app_log::debug(
                    app_log::Area::Webplayer,
                    format!("Tastaturfokus von {name} an das Hauptfenster zurückgegeben"),
                ),
                Err(error) => app_log::info(
                    app_log::Area::Webplayer,
                    format!("Tastaturfokus von {name} nicht zurückgegeben: {error}"),
                ),
            }
        }
    }

    fn music_shown(&self) -> bool {
        self.page == Page::Music && !self.selection_open && !self.close_prompt
    }

    /// The page that the user serves: the view to browse or the web player itself.
    #[cfg(target_os = "windows")]
    fn used_view(&self) -> Option<&wry::WebView> {
        self.browse.as_ref().or(self.slot.webview.as_ref())
    }

    /// Loudspeaker button for listening, also between the tracks and without running; then
    /// it applies from the next recording. Striked out, as long as silent recording is
    /// carried out, with sound waves while listening. The process recording taps the sound
    /// before the device is silenced (measurement in `output_mute.rs`); listening does not
    /// change the recording.
    #[cfg(target_os = "windows")]
    fn render_listen_button(&mut self, ui: &mut egui::Ui) {
        let title = self.slot.automatic_recording.as_ref().map_or_else(
            || "gilt ab der nächsten Aufnahme".to_owned(),
            |run| format!("laufender Titel „{}“", run.track().title),
        );
        let hint = if self.listening {
            tr!(
                "Mithören beenden: wieder stumm aufnehmen",
                "Stop listening: record muted again"
            )
        } else {
            tr!(
                "Mithören: Stummschaltung aufheben, bis du das Mithören wieder ausschaltest",
                "Listen: unmute until you switch listening off again"
            )
        };
        if !Self::speaker_button(ui, self.listening)
            .on_hover_text(hint)
            .clicked()
        {
            return;
        }
        self.listening = !self.listening;
        let message = if self.listening {
            format!("Mithören eingeschaltet ({title}); bleibt bis zum Ausschalten aktiv")
        } else {
            format!("Mithören ausgeschaltet ({title}); Aufnahmen laufen wieder stumm")
        };
        app_log::info(app_log::Area::Recording, message);
    }

    /// Enable monitoring only while the run starts or plays its own track. Stay muted
    /// between tracks and after the run. The player can start another track automatically
    /// (observed after 67 ms), and each run waits for silence before starting.
    #[cfg(target_os = "windows")]
    fn listening_now(&self) -> bool {
        self.listening
            && self.slot.automatic_recording.as_ref().is_some_and(|run| {
                matches!(
                    run.phase(),
                    automatic_recording::Phase::WaitingForPlayback(_)
                        | automatic_recording::Phase::Playing(_)
                )
            })
    }

    /// Button with drawn loudspeaker: with `sounding` green with sound waves, otherwise grey
    /// and crossed out.
    #[cfg(target_os = "windows")]
    fn speaker_button(ui: &mut egui::Ui, sounding: bool) -> egui::Response {
        let size = egui::vec2(32.0, ui.spacing().interact_size.y.max(22.0));
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let visuals = ui.style().interact(&response);
        let painter = ui.painter();
        let fill = if !sounding {
            visuals.weak_bg_fill
        } else if response.hovered() {
            egui::Color32::from_rgb(44, 140, 98)
        } else {
            RECOGNITION_ON
        };
        painter.rect(
            rect,
            visuals.corner_radius,
            fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let color = if sounding {
            egui::Color32::WHITE
        } else {
            MUTED
        };
        let c = rect.center() - egui::vec2(4.0, 0.0);
        // Housing and funnel.
        painter.add(egui::Shape::convex_polygon(
            vec![
                c + egui::vec2(-6.0, -3.0),
                c + egui::vec2(-2.0, -3.0),
                c + egui::vec2(3.0, -7.0),
                c + egui::vec2(3.0, 7.0),
                c + egui::vec2(-2.0, 3.0),
                c + egui::vec2(-6.0, 3.0),
            ],
            color,
            egui::Stroke::NONE,
        ));
        let stroke = egui::Stroke::new(1.5, color);
        if sounding {
            for radius in [5.0_f32, 9.0] {
                let points: Vec<egui::Pos2> = (0..=8)
                    .map(|step| {
                        let angle = -0.8 + 1.6 * numeric::f32_from_i32(step) / 8.0;
                        c + egui::vec2(4.0 + radius * angle.cos(), radius * angle.sin())
                    })
                    .collect();
                painter.add(egui::Shape::line(points, stroke));
            }
        } else {
            // An oblique stroke across the entire speaker.
            painter.line_segment(
                [c + egui::vec2(-8.0, 8.0), c + egui::vec2(10.0, -8.0)],
                egui::Stroke::new(2.0, color),
            );
        }
        response
    }

    /// Whether the output device should be muted right now: during a recording, unless
    /// listening is currently effective (`listening_now`).
    #[cfg(target_os = "windows")]
    fn mute_wanted(&self) -> bool {
        (self.slot.automatic_recording.is_some() || self.slot.process_recording.is_some())
            && !self.listening_now()
    }

    /// Mutes the output device as long as a recording or automatic recording is running, and
    /// then restores the previous state. If the mute does not succeed or changes the
    /// standard device, the automatic recording ends, so that nothing continues to run
    /// audibly.
    #[cfg(target_os = "windows")]
    fn update_output_mute(&mut self, ctx: &egui::Context) {
        let wanted = self.mute_wanted();
        if wanted {
            self.unmute_hold = None;
        }
        if wanted
            && self.output_mute.is_none()
            && self.record_without_output
            && self.audio_output_error.is_some()
        {
            self.watch_for_new_output_device();
            return;
        }
        if !wanted {
            self.output_mute_failed = false;
            // When listening immediately loud; otherwise only when the web player is
            // standing.
            if self.output_mute.is_some() && !self.listening_now() {
                let now = std::time::Instant::now();
                let was_holding = self.unmute_hold.is_some();
                if !may_unmute(self.slot.playback_state, &mut self.unmute_hold, now) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                if was_holding && self.slot.playback_state != Some(tracks::PlaybackState::Paused) {
                    app_log::info(
                        app_log::Area::Recording,
                        format!(
                            "Webplayer hat nach {} s nicht „pausiert“ gemeldet; Stummschaltung wird trotzdem aufgehoben",
                            UNMUTE_HOLD.as_secs()
                        ),
                    );
                }
            }
            if let Some(muted) = self.output_mute.take() {
                match muted.release() {
                    Ok(()) => app_log::info(
                        app_log::Area::Recording,
                        "Ausgabegerät nach der Aufnahme wieder auf den vorherigen Zustand gesetzt",
                    ),
                    Err(error) => {
                        self.track_status = trf!(
                            "Stummschaltung des Ausgabegeräts nicht aufgehoben: {error}. Die App versucht es beim nächsten Start erneut.", "Output device not unmuted: {error}. The app tries again at the next start."
                        );
                        app_log::info(app_log::Area::Recording, &self.track_status);
                    }
                }
            }
            return;
        }
        if let Some(muted) = &self.output_mute {
            let due = self
                .output_mute_checked
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2));
            if !due {
                return;
            }
            self.output_mute_checked = Some(std::time::Instant::now());
            let changed = match output_mute::current_device() {
                Ok(device) => device != muted.device(),
                Err(error) => {
                    app_log::debug(app_log::Area::Recording, error);
                    false
                }
            };
            if changed {
                self.abort_all_automatic(tr!(
                    "Das Standard-Ausgabegerät hat gewechselt; die Wiedergabe wäre hörbar",
                    "The default output device changed; playback would be audible"
                ));
            }
            return;
        }
        if self.output_mute_failed {
            return;
        }
        let result = output_mute::state_file()
            .map_err(|error| error.to_string())
            .and_then(|file| output_mute::engage(&file));
        match result {
            Ok(muted) => {
                app_log::info(
                    app_log::Area::Recording,
                    "Ausgabegerät für die Aufnahme stummgeschaltet",
                );
                self.output_mute = Some(muted);
                self.output_mute_checked = Some(std::time::Instant::now());
            }
            Err(error) => {
                self.output_mute_failed = true;
                let reason = trf!(
                    "Ausgabegerät nicht stummgeschaltet ({error})",
                    "Output device not muted ({error})"
                );
                self.abort_all_automatic(&reason);
                self.track_status = trf!(
                    "Automatische Aufnahme abgebrochen: {reason}. Eine von Hand gestartete Aufnahme ist hörbar.", "Automatic recording cancelled: {reason}. A recording started by hand is audible."
                );
                app_log::info(app_log::Area::Recording, &self.track_status);
            }
        }
    }

    /// During automatic recording, starts the next open track as soon as the web player is
    /// free, and ends the session when there is nothing more to do.
    #[cfg(target_os = "windows")]
    fn distribute_tasks(&mut self) {
        if !self.automatic_session {
            return;
        }
        let idle = self.slot.process_recording.is_none() && self.slot.conversion.is_none();
        if idle && self.slot_not_ready().is_none() {
            if let Some(track) = self.next_unclaimed_task() {
                if !self.start_slot_run(track) {
                    self.end_automatic_session("Aufnahme konnte nicht beginnen");
                    return;
                }
            }
        }
        if self.slot.automatic_recording.is_none() && self.next_unclaimed_task().is_none() {
            let finished = self.automatic_session;
            self.end_automatic_session("keine offenen Titel mehr");
            if finished {
                self.start_power_countdown();
            }
        }
    }

    /// Waiting before sleep or shutdown; this is how long the action can be canceled.
    #[cfg(target_os = "windows")]
    const POWER_DELAY: std::time::Duration = std::time::Duration::from_secs(60);

    /// After the completed list, starts the countdown of the selected action. The choice is
    /// valid once and is then back to “do nothing”.
    #[cfg(target_os = "windows")]
    fn start_power_countdown(&mut self) {
        let action = std::mem::take(&mut self.after_run);
        if action == power_action::AfterRun::Nothing {
            return;
        }
        self.power_countdown = Some((action, std::time::Instant::now() + Self::POWER_DELAY));
        app_log::info(
            app_log::Area::App,
            format!(
                "Liste abgearbeitet; {} in {} s, solange abbrechbar",
                action.label(),
                Self::POWER_DELAY.as_secs()
            ),
        );
    }

    #[cfg(target_os = "windows")]
    fn cancel_power_countdown(&mut self) {
        if let Some((action, _)) = self.power_countdown.take() {
            app_log::info(
                app_log::Area::App,
                format!("{} abgebrochen", action.label()),
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn run_power_action(&mut self) {
        let Some((action, _)) = self.power_countdown.take() else {
            return;
        };
        app_log::info(
            app_log::Area::App,
            format!("{} wird ausgeführt", action.label()),
        );
        if let Err(error) = power_action::perform(action) {
            app_log::info(app_log::Area::App, &error);
            self.show_notice(&error, NoticeKind::Failure);
        }
    }

    /// Countdown before sleep or shutdown with "Cancel" and "Now".
    #[cfg(target_os = "windows")]
    fn render_power_dialog(&mut self, ctx: &egui::Context) {
        let Some((action, due)) = self.power_countdown else {
            return;
        };
        let left = due.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            self.run_power_action();
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        let mut cancel = false;
        let mut now = false;
        egui::Modal::new(egui::Id::unique("power_dialog")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(tr!("Liste abgearbeitet", "List finished"));
            ui.label(match action {
                power_action::AfterRun::Hibernate => {
                    trf!(
                        "Der PC geht in {seconds} s in den Ruhezustand.",
                        "The PC hibernates in {seconds} s."
                    )
                }
                _ => trf!(
                    "Der PC wird in {seconds} s heruntergefahren.",
                    "The PC shuts down in {seconds} s."
                ),
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                cancel = ui.button(tr!("Abbrechen", "Cancel")).clicked();
                now = ui.button(tr!("Jetzt", "Now")).clicked();
            });
        });
        if cancel {
            self.cancel_power_countdown();
        } else if now {
            self.run_power_action();
        }
    }

    /// Check all `AUDIO_OUTPUT_CHECK` to see if Windows reports a default output device as
    /// long as nothing is recorded. During a recording, `update_output_mute` watches over
    /// the device.
    #[cfg(target_os = "windows")]
    fn update_audio_output(&mut self) {
        if self.slot.process_recording.is_some()
            || self.audio_output_checked.elapsed() < AUDIO_OUTPUT_CHECK
        {
            return;
        }
        self.audio_output_checked = std::time::Instant::now();
        let error = output_mute::output_device_present().err();
        if error == self.audio_output_error {
            return;
        }
        match &error {
            Some(reason) => app_log::info(
                app_log::Area::Recording,
                format!("{} ({reason})", no_audio_output()),
            ),
            None => app_log::info(
                app_log::Area::Recording,
                "Audio-Ausgabegerät vorhanden; Aufnahmen sind wieder möglich",
            ),
        }
        self.audio_output_error = error;
    }

    /// `true` if the missing output device prevents recording. Recording is nevertheless
    /// permitted with the diagnostic switch.
    #[cfg(target_os = "windows")]
    fn audio_output_blocks(&self) -> bool {
        self.audio_output_error.is_some() && !self.record_without_output
    }

    /// Diagnosis without an output device: There is nothing to mute. If a device appears
    /// during the recording, the playback would be audible; then the automatic recording
    /// ends as if it were a device change.
    #[cfg(target_os = "windows")]
    fn watch_for_new_output_device(&mut self) {
        let due = self
            .output_mute_checked
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2));
        if !due {
            return;
        }
        self.output_mute_checked = Some(std::time::Instant::now());
        if output_mute::output_device_present().is_ok() {
            self.audio_output_error = None;
            app_log::info(
                app_log::Area::Recording,
                "Während der Diagnoseaufnahme ist ein Ausgabegerät erschienen",
            );
            self.abort_all_automatic(tr!(
                "Ein Ausgabegerät ist erschienen; die Wiedergabe wäre hörbar",
                "An output device appeared; playback would be audible"
            ));
        }
    }

    /// Red note, as long as there is no output device, with the diagnostic switch for a
    /// recording without device.
    #[cfg(target_os = "windows")]
    fn render_audio_output_warning(&mut self, ui: &mut egui::Ui) {
        let Some(error) = &self.audio_output_error else {
            return;
        };
        let text = if self.record_without_output {
            tr!("Kein Audio-Ausgabegerät vorhanden – Diagnose: Aufnahme ohne Stummschaltung erlaubt.", "No audio output device – diagnosis: recording without muting allowed.")
        } else {
            no_audio_output()
        };
        ui.label(egui::RichText::new(text).color(egui::Color32::LIGHT_RED))
            .on_hover_text(error.as_str());
        let mut wanted = self.record_without_output;
        let idle = self.slot.process_recording.is_none() && !self.automatic_active();
        let changed = ui
            .add_enabled(
                idle,
                egui::Checkbox::new(
                    &mut wanted,
                    tr!(
                        "Diagnose: ohne Ausgabegerät aufnehmen",
                        "Diagnosis: record without output device"
                    ),
                ),
            )
            .on_hover_text(
                "Ungeprüft: Ob Windows ohne Ausgabegerät Ton aus dem Webplayer liefert, \
                 ist nicht gemessen. Die Aufnahme läuft ohne Stummschaltung; enthält sie \
                 nur Stille, steht das im Protokoll. Gilt nur bis zum Beenden der App.",
            )
            .changed();
        if changed {
            self.record_without_output = wanted;
            app_log::info(
                app_log::Area::Recording,
                format!(
                    "Diagnose „ohne Ausgabegerät aufnehmen“: {}",
                    if wanted { "an" } else { "aus" }
                ),
            );
        }
    }

    /// Keeps the PC and screen awake as long as the option is on and a recording or
    /// automatic recording is running. Runs in the thread of the interface to which Windows
    /// binds the request.
    #[cfg(target_os = "windows")]
    fn update_keep_awake(&mut self) {
        let wanted =
            self.keep_awake && (self.automatic_active() || self.slot.process_recording.is_some());
        if wanted == self.keep_awake_active {
            return;
        }
        match keep_awake::set(wanted) {
            Ok(()) => {
                self.keep_awake_active = wanted;
                app_log::info(
                    app_log::Area::App,
                    if wanted {
                        "PC und Bildschirm werden während der Aufnahme wach gehalten"
                    } else {
                        "PC und Bildschirm dürfen wieder nach den Energieeinstellungen abschalten"
                    },
                );
            }
            Err(error) => {
                // Do not try again with every picture: remember as done and show the error.
                self.keep_awake_active = wanted;
                let message = trf!(
                    "Wach halten nicht möglich: {error}",
                    "Keeping awake not possible: {error}"
                );
                app_log::info(app_log::Area::App, &message);
                self.show_notice(&message, NoticeKind::Failure);
            }
        }
    }

    /// Check boxes “Keep awake” in the bar of tasks.
    #[cfg(target_os = "windows")]
    fn render_keep_awake_choice(&mut self, ui: &mut egui::Ui) {
        let mut wanted = self.keep_awake;
        let changed = ui
            .checkbox(
                &mut wanted,
                tr!("PC und Bildschirm wach halten", "Keep PC and screen awake"),
            )
            .on_hover_text(tr!(
                "Während einer Aufnahme schalten sich PC und Bildschirm nicht ab. \
                     Der Bildschirm muss an bleiben, weil sonst ein Audioausgang am \
                     Monitor verschwinden kann und die Aufnahme abbricht.",
                "During a recording the PC and screen do not switch off. \
                     The screen must stay on, otherwise an audio output on the \
                     monitor can disappear and the recording stops."
            ))
            .changed();
        if !changed {
            return;
        }
        match keep_awake::save(wanted) {
            Ok(()) => {
                self.keep_awake = wanted;
                app_log::info(
                    app_log::Area::App,
                    format!("Wach halten: {}", if wanted { "an" } else { "aus" }),
                );
            }
            Err(error) => {
                let message = trf!(
                    "Einstellung „wach halten“ nicht gespeichert: {error}",
                    "Setting “keep awake” not saved: {error}"
                );
                app_log::info(app_log::Area::App, &message);
                self.show_notice(&message, NoticeKind::Failure);
            }
        }
    }

    /// Select what to do after the last track.
    #[cfg(target_os = "windows")]
    fn render_after_run_choice(&mut self, ui: &mut egui::Ui) {
        ui.label(tr!("Danach:", "Afterwards:"));
        egui::ComboBox::from_id_salt("after_run")
            .selected_text(self.after_run.label())
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.after_run,
                    power_action::AfterRun::Nothing,
                    power_action::AfterRun::Nothing.label(),
                );
                ui.add_enabled_ui(self.hibernate_available, |ui| {
                    ui.selectable_value(
                        &mut self.after_run,
                        power_action::AfterRun::Hibernate,
                        power_action::AfterRun::Hibernate.label(),
                    )
                    .on_disabled_hover_text(tr!("Windows erlaubt den Ruhezustand auf diesem PC nicht.", "Windows does not allow hibernation on this PC."));
                });
                ui.selectable_value(
                    &mut self.after_run,
                    power_action::AfterRun::Shutdown,
                    power_action::AfterRun::Shutdown.label(),
                );
            })
            .response
            .on_hover_text(tr!("Gilt einmal, nachdem die Liste abgearbeitet ist; vorher läuft ein Countdown von 60 s.", "Applies once after the list is finished; a 60 s countdown runs first."));
    }

    #[cfg(target_os = "windows")]
    fn end_automatic_session(&mut self, reason: &str) {
        if !self.automatic_session {
            return;
        }
        self.automatic_session = false;
        self.session_group = None;
        self.restart_next = None;
        app_log::info(
            app_log::Area::Tasks,
            format!("Automatische Aufnahme beendet: {reason}"),
        );
    }

    /// Break off the automatic recording and end the session.
    #[cfg(target_os = "windows")]
    fn abort_all_automatic(&mut self, reason: &str) {
        self.automatic_session = false;
        self.session_group = None;
        self.abort_automatic_recording(reason);
    }

    #[cfg(target_os = "windows")]
    fn abort_automatic_recording(&mut self, reason: &str) {
        self.abort_automatic_recording_with_media(reason, None);
    }

    #[cfg(target_os = "windows")]
    fn abort_automatic_recording_with_media(
        &mut self,
        reason: &str,
        media: Option<(
            Option<tracks::InterruptionReason>,
            Option<&tracks::InterruptionTrigger>,
        )>,
    ) {
        self.follow_take();
        let Some(run) = self.slot.automatic_recording.take() else {
            return;
        };
        if self.slot.take_is_live() {
            self.slot.take.break_off(reason);
        }
        let id = &run.track().id;
        if self.gap_retries.contains_key(id) {
            self.gap_log.settle_first(
                id,
                gap_log::Outcome::Unrepaired(trf!(
                    "Wiederholung abgebrochen: {reason}",
                    "Repeat cancelled: {reason}"
                )),
            );
        }
        // A broken track will not start again in this session; the session will continue
        // with the next open track. Only after `ClockMismatch`, it remains open once:
        // Measured, the playback stops briefly (07-12-2026 20:05:46 and 22:10:20, 08-12-2026
        // 18:46:17), the track itself is playable. If there is already an issue, it is
        // considered to have been received and would not come to it.
        let retry = self.automatic_session
            && media.is_some_and(|(media_reason, _)| {
                media_reason == Some(tracks::InterruptionReason::ClockMismatch)
            })
            && !self.task_outputs.contains_key(id)
            && self.clock_retries.insert(id.clone());
        if retry {
            self.restart_next = Some(id.clone());
        } else {
            self.session_skipped.insert(id.clone());
        }

        let diagnosis = if matches!(
            run.phase(),
            automatic_recording::Phase::StartingCapture
                | automatic_recording::Phase::Preroll(_)
                | automatic_recording::Phase::WaitingForPlayback(_)
                | automatic_recording::Phase::Playing(_)
        ) {
            let utc_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|duration| u64::try_from(duration.as_millis()).ok());
            let (media_reason, trigger) = media.unwrap_or_default();
            self.task_errors.remove(id);
            Some(task_store::Abort::new(
                utc_ms,
                media_reason,
                media.is_none().then_some(reason),
                trigger,
            ))
        } else {
            self.task_errors.insert(id.clone(), reason.to_owned());
            None
        };
        let pause_error = self.pause_webplayer().err();
        let again = if retry {
            tr!(
                "; der Titel wird einmal neu aufgenommen",
                "; the track is recorded once more"
            )
        } else {
            ""
        };
        self.track_status = trf!(
            "Automatische Aufnahme abgebrochen: {reason}{again}",
            "Automatic recording cancelled: {reason}{again}"
        );
        if let Some(error) = pause_error {
            self.track_status = format!("{}; {error}", self.track_status);
        }
        app_log::info(app_log::Area::Tasks, &self.track_status);
        self.warn_recording(&format!("Aufnahme abgebrochen: {reason}{again}"));
        if self.slot.process_recording.is_some() && !self.slot.recording_stopping {
            self.slot.process_aborted = true;
            self.stop_recording();
        }
        if let Some(diagnosis) = diagnosis {
            self.task_aborts.insert(id.clone(), diagnosis);
            self.save_task_aborts();
        }
    }

    /// Remembers durations of queued tracks and saves them if something has changed. Track
    /// outside the task list and invalid values are passed over. Length in seconds reported
    /// by the web player of `self.slot` for `id` at the last or penultimate track start.
    #[cfg(target_os = "windows")]
    fn played_duration(&self, id: &str) -> Option<f64> {
        [
            &self.slot.track_boundary,
            &self.slot.previous_track_boundary,
        ]
        .into_iter()
        .flatten()
        .find(|observation| observation.track.id == id)
        .map(|observation| observation.duration)
    }

    /// Reason for cancellation if the web player for `id` only reports the audio sample at
    /// start (`duration` in seconds). Measured: An unregistered web player reported `Dauer
    /// 30.000 s` and ended up there (user tests v0.1.85 and v0.1.90). Full track deviates
    /// from the length on the side: `300.327 s` at 5:00 (v0.1.90) and `518.322 s` at 8:42
    /// for B00F467MWO (v0.2.5, 07-12-2026). A shorter length alone is therefore not a
    /// cutout.
    #[cfg(target_os = "windows")]
    fn shortened_playback(&self, id: &str, duration: f64) -> Option<String> {
        const PREVIEW_SECONDS: f64 = 30.0;
        const TOLERANCE_SECONDS: f64 = 2.0;
        let known = *self.task_durations.get(id)?;
        let preview = (duration - PREVIEW_SECONDS).abs() < 0.5;
        (preview && duration + TOLERANCE_SECONDS < known).then(|| {
            trf!(
                "Der Webplayer liefert nur einen Ausschnitt ({} statt {}); ist der Webplayer angemeldet?", "The web player only delivers a preview ({} instead of {}); is the web player signed in?",
                clock_text(duration),
                clock_text(known)
            )
        })
    }

    #[cfg(target_os = "windows")]
    fn remember_durations(&mut self, durations: impl IntoIterator<Item = (String, f64)>) {
        let mut changed = false;
        for (id, seconds) in durations {
            let usable = seconds.is_finite() && seconds > 0.0 && seconds < 86_400.0;
            if !usable || !self.tasks.iter().any(|track| track.id == id) {
                continue;
            }
            let known = self
                .task_durations
                .get(&id)
                .is_some_and(|value| (value - seconds).abs() < 0.5);
            if !known {
                self.task_durations.insert(id, seconds);
                changed = true;
            }
        }
        self.save_task_durations(changed);
    }

    /// Remember `playlist` for the queued Track `ids`.
    #[cfg(target_os = "windows")]
    fn remember_playlist(
        &mut self,
        ids: impl IntoIterator<Item = String>,
        playlist: &tracks::Playlist,
    ) {
        let Some(name) = playlist.folder_name() else {
            app_log::info(
                app_log::Area::Tasks,
                "Playlist ohne brauchbaren Namen; die Titel bekommen keinen Playlist-Ordner",
            );
            return;
        };
        let mut changed = Vec::new();
        for id in ids {
            if !self.tasks.iter().any(|track| track.id == id) {
                continue;
            }
            if self.task_playlists.get(&id) != Some(&name) {
                self.task_playlists.insert(id.clone(), name.clone());
                changed.push(id);
            }
        }
        if changed.is_empty() {
            return;
        }
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Playlist „{name}“ (Name aus: {}) für {} Titel gemerkt",
                if playlist.name.is_some() {
                    playlist.source.as_deref().unwrap_or("Seite")
                } else {
                    "Playlist-ID, kein Name gefunden"
                },
                changed.len()
            ),
        );
        self.save_task_playlists(true);
    }

    /// Takes over artist, album and year for task `id`; true if something has changed. It is
    /// only saved by the caller.
    #[cfg(target_os = "windows")]
    fn store_tags(&mut self, id: &str, details: &tracks::TrackDetails) -> bool {
        // What this way does not call is preserved by an earlier one.
        let known = self.task_tags.get(id).cloned().unwrap_or_default();
        let tags = task_store::TrackTags {
            artist: details.artist.clone().or(known.artist),
            album: details.album.clone().or(known.album),
            year: details.year.clone().or(known.year),
        };
        if tags == task_store::TrackTags::default() || self.task_tags.get(id) == Some(&tags) {
            return false;
        }
        self.task_tags.insert(id.to_owned(), tags);
        true
    }

    /// Like [`Self::store_tags`] and stores the same.
    #[cfg(target_os = "windows")]
    fn remember_tags(&mut self, id: &str, details: &tracks::TrackDetails) {
        let changed = self.store_tags(id, details);
        self.save_task_tags(changed);
    }

    /// Saves a cover image for the `id` task if it does not yet have one or only a smaller
    /// one: The image from the track line is too coarse for the audio file. `source`
    /// indicates the origin in the log.
    #[cfg(target_os = "windows")]
    fn remember_cover(&mut self, id: &str, jpeg: &[u8], source: &str) {
        let Some(folder) = self.task_covers_dir.clone() else {
            return;
        };
        let width = |bytes: &[u8]| audio_tags::jpeg_size(bytes).map_or(0, |(width, _)| width);
        let new_width = width(jpeg);
        if let Ok(Some(stored)) = task_store::load_cover(&folder, id) {
            if width(&stored) >= new_width {
                return;
            }
        }
        match task_store::save_cover(&folder, id, jpeg) {
            Ok(()) => {
                if let Ok(file) = task_store::cover_file(&folder, id) {
                    self.history_covers.refresh(&file);
                }
                // The map may show the smaller picture.
                if self.take_cover.key == id {
                    self.take_cover = TakeCover::default();
                }
                app_log::info(
                    app_log::Area::Tasks,
                    format!(
                        "Coverbild für {id} gespeichert (Quelle: {source}, {new_width} Pixel breit)"
                    ),
                );
            }
            Err(error) => app_log::info(
                app_log::Area::Tasks,
                format!("Coverbild für {id} nicht gespeichert: {error}"),
            ),
        }
    }

    /// Adds missing information about the running track from the media metadata of the web
    /// player, no matter how the track came into the list. It is only taken over if web
    /// player bar (ID) and metadata (track text) show exactly the track of the run; existing
    /// information remains.
    #[cfg(target_os = "windows")]
    fn fill_tags_from_player(&mut self) {
        let Some(track) = self
            .slot
            .automatic_recording
            .as_ref()
            .map(|run| run.track().clone())
        else {
            return;
        };
        let same_id = self
            .slot
            .current_track
            .as_ref()
            .is_some_and(|current| current.id == track.id);
        if !same_id || self.slot.playing_title.as_deref() != Some(track.title.as_str()) {
            return;
        }
        // The image is checked and stored only once.
        if self
            .slot
            .playing_cover
            .as_ref()
            .is_some_and(|(title, _)| *title == track.title)
        {
            if let Some((_, bytes)) = self.slot.playing_cover.take() {
                self.remember_cover(&track.id, &bytes, "Webplayer");
            }
        }
        let known = self.task_tags.get(&track.id).cloned().unwrap_or_default();
        let tags = task_store::TrackTags {
            artist: known
                .artist
                .clone()
                .or_else(|| self.slot.playing_artist.clone()),
            album: known
                .album
                .clone()
                .or_else(|| self.slot.playing_album.clone()),
            year: known.year.clone(),
        };
        if tags == known {
            return;
        }
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Angaben zu „{}“ aus dem Webplayer ergänzt: {}",
                track.title,
                track_about(Some(&tags)).unwrap_or_default()
            ),
        );
        self.task_tags.insert(track.id, tags);
        self.save_task_tags(true);
    }

    /// Is `id` still missing artists, album, year or a cover large enough for the audio
    /// file?
    #[cfg(target_os = "windows")]
    fn details_missing(&self, id: &str) -> bool {
        const COVER_WIDTH: u32 = 500;
        let complete = self.task_tags.get(id).is_some_and(|tags| {
            tags.artist.is_some() && tags.album.is_some() && tags.year.is_some()
        });
        let cover_width = || {
            let stored = task_store::load_cover(self.task_covers_dir.as_deref()?, id).ok()??;
            audio_tags::jpeg_size(&stored).ok().map(|(width, _)| width)
        };
        !complete || cover_width().is_none_or(|width| width < COVER_WIDTH)
    }

    /// Take over what the track page calls and is missing so far. Already known information
    /// remains.
    #[cfg(target_os = "windows")]
    fn take_page_details(&mut self, details: tracks::TrackDetails) {
        let Some(details) = details.checked() else {
            return;
        };
        if !self.details_queue.answered(&details.id) {
            return;
        }
        let Some(title) = self
            .tasks
            .iter()
            .find(|track| track.id == details.id)
            .map(|track| track.title.clone())
        else {
            return;
        };
        let known = self.task_tags.get(&details.id).cloned().unwrap_or_default();
        let tags = task_store::TrackTags {
            artist: known.artist.clone().or(details.artist),
            album: known.album.clone().or(details.album),
            year: known.year.clone().or(details.year),
        };
        if tags != known {
            app_log::info(
                app_log::Area::Tasks,
                format!(
                    "Angaben zu „{title}“ von der Titelseite ergänzt: {}",
                    track_about(Some(&tags)).unwrap_or_default()
                ),
            );
            self.task_tags.insert(details.id.clone(), tags);
            self.save_task_tags(true);
        }
        if self.details_missing(&details.id) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Die Titelseite von „{title}“ nennt nicht alle Angaben."),
            );
        }
    }

    /// Loads the track pages of tasks for which information is missing one after the other
    /// and closes the view afterwards.
    #[cfg(target_os = "windows")]
    fn update_details_view(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.details_failed || self.slot.webview.is_none() {
            return;
        }
        let now = std::time::Instant::now();
        if let Some(id) = self.details_queue.expired(now) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Titelseite zu {id} hat nicht geantwortet"),
            );
        }
        // The running track first: Its file will be finished next.
        let running = self.running_task_id().map(str::to_owned);
        let mut queue = std::mem::take(&mut self.details_queue);
        let ids = running
            .iter()
            .map(String::as_str)
            .chain(self.tasks.iter().map(|track| track.id.as_str()));
        let next = queue.next(ids, |id| self.details_missing(id), now);
        self.details_queue = queue;
        let Some(id) = next else {
            if self.details_queue.waiting() {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            } else {
                self.details_view = None;
            }
            return;
        };
        let url = details_view::address(&id);
        let result = if let Some(view) = &self.details_view {
            view.load_url(&url).map_err(|error| error.to_string())
        } else {
            let (Some(context), Some(environment)) = (
                self.slot.webview_context.as_mut(),
                &self.slot.recording_environment,
            ) else {
                self.details_queue.forget(&[id]);
                return;
            };
            let size = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
            details_view::open(
                frame,
                context,
                environment,
                &url,
                webview_bounds(size, 1.0, true),
                self.slot.track_sender.clone(),
                ctx.clone(),
            )
            .map(|view| self.details_view = Some(view))
        };
        if let Err(error) = result {
            app_log::info(
                app_log::Area::Tasks,
                format!("Titelseiten lassen sich nicht lesen: {error}"),
            );
            self.details_failed = true;
            self.details_view = None;
        }
    }

    /// Remember the artist, album and cover of the selection for the queued track `ids`, as
    /// far as the page analysis has provided it.
    #[cfg(target_os = "windows")]
    fn remember_selection_tags(&mut self, ids: &[String]) {
        let mut changed = false;
        for id in ids {
            if !self.tasks.iter().any(|track| &track.id == id) {
                continue;
            }
            if let Some(details) = self.selection_details.get(id).cloned() {
                changed |= self.store_tags(id, &details);
            }
            // An existing image is never smaller than the one from the line.
            let cover = self.selection_cover_bytes.get(id).filter(|_| {
                self.task_covers_dir.as_deref().is_some_and(|folder| {
                    !matches!(task_store::load_cover(folder, id), Ok(Some(_)))
                })
            });
            if let (Some(folder), Some(cover)) = (&self.task_covers_dir, cover) {
                if let Ok(file) = task_store::cover_file(folder, id) {
                    self.history_covers.refresh(&file);
                }
                if let Err(error) = task_store::save_cover(folder, id, cover) {
                    app_log::info(
                        app_log::Area::Tasks,
                        format!("Coverbild für {id} nicht gespeichert: {error}"),
                    );
                }
            }
        }
        self.save_task_tags(changed);
    }

    #[cfg(target_os = "windows")]
    fn save_task_tags(&mut self, changed: bool) {
        let Some(path) = self.task_tags_path.as_deref().filter(|_| changed) else {
            return;
        };
        if let Err(error) = task_store::save_tags(path, &self.task_tags) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Titelangaben der Aufgaben konnten nicht gespeichert werden: {error}"),
            );
        }
    }

    /// Tags for the recording of `track`: track, plus artists, album and cover, as far as
    /// known.
    #[cfg(target_os = "windows")]
    fn tags_for(&self, track: &tracks::Track) -> audio_tags::Tags {
        let known = self.task_tags.get(&track.id).cloned().unwrap_or_default();
        let cover = self.task_covers_dir.as_deref().and_then(|folder| {
            task_store::load_cover(folder, &track.id).unwrap_or_else(|error| {
                app_log::info(
                    app_log::Area::Output,
                    format!("Coverbild für {} nicht gelesen: {error}", track.id),
                );
                None
            })
        });
        audio_tags::Tags {
            title: Some(track.title.clone()),
            artist: known.artist,
            album: known.album,
            year: known.year,
            cover,
            ..audio_tags::Tags::default()
        }
    }

    #[cfg(target_os = "windows")]
    fn save_task_playlists(&mut self, changed: bool) {
        let Some(path) = self.task_playlists_path.as_deref().filter(|_| changed) else {
            return;
        };
        if let Err(error) = task_store::save_playlists(path, &self.task_playlists) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Playlists der Aufgaben konnten nicht gespeichert werden: {error}"),
            );
        }
    }

    /// Pause an open track or continue it.
    #[cfg(target_os = "windows")]
    fn toggle_pause(&mut self, id: &str) {
        let pausing = !self.task_paused.contains(id);
        self.set_paused(&[id.to_owned()], pausing);
    }

    /// Track from `ids` in the order of the list, the state of which changes when paused or
    /// continued. The running track and already recorded tracks cannot be paused.
    #[cfg(target_os = "windows")]
    fn pause_changes(&self, ids: &std::collections::HashSet<String>, pausing: bool) -> Vec<String> {
        self.tasks
            .iter()
            .map(|track| &track.id)
            .filter(|id| ids.contains(*id))
            .filter(|id| self.running_task_id() != Some(id.as_str()))
            .filter(|id| self.task_paused.contains(*id) != pausing)
            .filter(|id| !pausing || !self.task_outputs.contains_key(*id))
            .cloned()
            .collect()
    }

    /// Pause the track or continue it. Saved once for everyone; if this fails, each track
    /// remains as it was.
    #[cfg(target_os = "windows")]
    fn set_paused(&mut self, ids: &[String], pausing: bool) {
        let ids = self.pause_changes(&ids.iter().cloned().collect(), pausing);
        let Some(first) = ids.first() else {
            return;
        };
        let mut paused = self.task_paused.clone();
        for id in &ids {
            if pausing {
                paused.insert(id.clone());
            } else {
                paused.remove(id);
            }
        }
        if let Some(path) = &self.task_paused_path {
            if let Err(error) = task_store::save_paused(path, &paused) {
                self.track_status = trf!(
                    "Pause konnte nicht gespeichert werden: {error}",
                    "Pause could not be saved: {error}"
                );
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
        }
        self.task_paused = paused;
        if pausing {
            if self
                .restart_next
                .as_ref()
                .is_some_and(|id| ids.contains(id))
            {
                self.restart_next = None;
            }
            if let Some(run) = &mut self.slot.automatic_recording {
                for id in &ids {
                    run.forget(id);
                }
            }
        }
        let what = if ids.len() == 1 {
            let title = self
                .tasks
                .iter()
                .find(|track| &track.id == first)
                .map_or("", |track| track.title.as_str());
            trf!("„{title}“", "“{title}”")
        } else {
            trf!("{} Titel", "{} tracks", ids.len())
        };
        // When pausing, the status names all paused tracks of the list, not only those of
        // this click, so that pausing one by one still shows how many are waiting.
        let paused_in_list = self
            .tasks
            .iter()
            .filter(|track| self.task_paused.contains(&track.id))
            .count();
        self.track_status = if pausing && paused_in_list > 1 {
            trf!(
                "{paused_in_list} Titel pausiert; die automatische Aufnahme überspringt sie.",
                "{paused_in_list} tracks paused; automatic recording skips them."
            )
        } else if pausing {
            trf!(
                "{what} pausiert; die automatische Aufnahme überspringt ihn.",
                "{what} paused; automatic recording skips it."
            )
        } else if self.automatic_active() {
            trf!("{what} wieder vorgemerkt.", "{what} queued again.")
        } else {
            trf!(
                "{what} wieder vorgemerkt. Es läuft keine Aufnahme; „Liste abarbeiten“ startet sie.", "{what} queued again. No recording is running; “Work through list” starts it."
            )
        };
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    /// Creates the history entry of a finished task and removes it from the task list. If
    /// the entry fails, the task remains in the list as “Recorded”.
    #[cfg(target_os = "windows")]
    fn archive_finished_task(&mut self, id: &str, entry: std::io::Result<history_store::Entry>) {
        let saved = entry.and_then(|entry| history_store::save(&entry).map(|()| entry));
        let entry = match saved {
            Ok(entry) => entry,
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!(
                        "Verlaufseintrag nicht angelegt, die Aufgabe bleibt in der Liste: {error}"
                    ),
                );
                return;
            }
        };
        self.refresh_history();
        let title = entry.title.unwrap_or_default();
        match self.drop_tasks(&[id.to_owned()]) {
            Ok(_) => app_log::info(
                app_log::Area::Tasks,
                format!("„{title}“ ist fertig und steht jetzt im Verlauf."),
            ),
            Err(error) => app_log::info(
                app_log::Area::Tasks,
                format!("„{title}“ steht im Verlauf, bleibt aber in der Aufgabenliste: {error}"),
            ),
        }
    }

    /// Note the track of a history entry again as a task, with artist and album, and take
    /// the entry from the history. The audio file is retained.
    #[cfg(target_os = "windows")]
    fn restore_from_history(&mut self, file: &std::path::Path) {
        let Some(entry) = self
            .history
            .iter()
            .find(|entry| entry.file == file)
            .cloned()
        else {
            return;
        };
        let (Some(id), Some(title)) = (entry.track_id.clone(), entry.title.clone()) else {
            self.history_status = tr!(
                "Dieser Eintrag hat keine Titel-ID und lässt sich nicht zurücksetzen.",
                "This entry has no track ID and cannot be reset."
            )
            .into();
            app_log::info(app_log::Area::History, &self.history_status);
            return;
        };
        if self.tasks.iter().any(|track| track.id == id) {
            self.history_status = trf!(
                "„{title}“ steht schon in der Aufgabenliste.",
                "“{title}” is already in the task list."
            );
            app_log::info(app_log::Area::History, &self.history_status);
            return;
        }
        let before = self.tasks.len();
        self.add_tracks([tracks::Track {
            id: id.clone(),
            title: title.clone(),
        }]);
        if self.tasks.len() == before {
            self.history_status = trf!(
                "„{title}“ konnte nicht wieder vorgemerkt werden; siehe Protokoll.",
                "“{title}” could not be queued again; see log."
            );
            app_log::info(app_log::Area::History, &self.history_status);
            return;
        }
        if entry.artist.is_some() || entry.album.is_some() || entry.year.is_some() {
            self.task_tags.insert(
                id.clone(),
                task_store::TrackTags {
                    artist: entry.artist.clone(),
                    album: entry.album.clone(),
                    year: entry.year.clone(),
                },
            );
            self.save_task_tags(true);
        }
        if let Err(error) = history_store::remove(&entry) {
            app_log::info(
                app_log::Area::History,
                format!("Verlaufseintrag für „{title}“ nicht entfernt: {error}"),
            );
        }
        self.refresh_history();
        self.history_status = trf!(
            "„{title}“ ist wieder vorgemerkt; die Audiodatei bleibt erhalten.",
            "“{title}” is queued again; the audio file is kept."
        );
        app_log::info(app_log::Area::History, &self.history_status);
    }

    /// Track ID of the ongoing automatic recording.
    #[cfg(target_os = "windows")]
    fn running_task_id(&self) -> Option<&str> {
        self.slot
            .automatic_recording
            .as_ref()
            .map(|run| run.track().id.as_str())
    }

    #[cfg(target_os = "windows")]
    fn save_task_durations(&mut self, changed: bool) {
        let Some(path) = self.task_durations_path.as_deref().filter(|_| changed) else {
            return;
        };
        if let Err(error) = task_store::save_durations(path, &self.task_durations) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Laufzeiten der Aufgaben konnten nicht gespeichert werden: {error}"),
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn save_task_aborts(&mut self) {
        let Some(path) = self.task_aborts_path.as_deref() else {
            return;
        };
        self.task_aborts_error =
            task_store::save_aborts(path, &self.task_aborts)
                .err()
                .map(|error| {
                    let message = trf!(
                        "Abbruchdiagnosen konnten nicht gespeichert werden: {error}",
                        "Abort diagnoses could not be saved: {error}"
                    );
                    app_log::info(app_log::Area::Tasks, &message);
                    message
                });
    }

    /// Saves the notes on outputs; notes on tracks without output are omitted.
    #[cfg(target_os = "windows")]
    fn save_task_output_notes(&mut self) {
        let outputs = &self.task_outputs;
        self.task_output_notes
            .retain(|id, _| outputs.contains_key(id));
        let result = task_store::notes_path()
            .and_then(|path| task_store::save_notes(&path, &self.task_output_notes));
        if let Err(error) = result {
            app_log::info(
                app_log::Area::Tasks,
                format!("Hinweise zu Aufgabenausgaben nicht gespeichert: {error}"),
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn drive_automatic_recording(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now();
        // Web views that are not shown are parked, not hidden (see `update_webview`); the
        // start only needs a generated Web view.
        let loaded = self.slot.webview.is_some();
        let paused = matches!(
            self.slot.playback_state,
            Some(
                tracks::PlaybackState::Paused
                    | tracks::PlaybackState::Ended
                    | tracks::PlaybackState::NoMedia
            )
        );
        let Some(run) = self.slot.automatic_recording.as_mut() else {
            return;
        };
        match run.ready_for_capture(now, paused) {
            Ok(true) => {
                self.track_status = trf!(
                    "Automatische Aufnahme startet: {}",
                    "Automatic recording starting: {}",
                    run.track().title
                );
                app_log::info(app_log::Area::Tasks, &self.track_status);
                self.start_process_recording(false);
                if self.slot.process_recording.is_none() {
                    self.abort_automatic_recording(tr!(
                        "Aufnahme konnte nicht gestartet werden",
                        "Recording could not be started"
                    ));
                }
                return;
            }
            Err(()) => {
                self.abort_automatic_recording(tr!(
                    "Wiedergabe wurde nicht angehalten",
                    "Playback was not paused"
                ));
                return;
            }
            Ok(false) => {}
        }
        if run.playback_timed_out(now) {
            self.abort_automatic_recording(tr!(
                "Wiedergabestart oder Titelende wurde nicht bestätigt",
                "Playback start or track end was not confirmed"
            ));
            return;
        }
        if !loaded && matches!(run.phase(), automatic_recording::Phase::Preroll(_)) {
            if !self.slot.waiting_for_view {
                self.slot.waiting_for_view = true;
                app_log::info(
                    app_log::Area::Tasks,
                    "Wiedergabestart wartet, bis der Webplayer geladen ist",
                );
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        self.slot.waiting_for_view = false;
        if run.start_playback(now) {
            let track = run.track().clone();
            let script = format!(
                "(() => {{ const a = document.createElement('a'); a.href = '/tracks/{}?do=play'; document.body.appendChild(a); a.click(); a.remove(); }})();",
                track.id
            );
            let result = self
                .slot
                .webview
                .as_ref()
                .ok_or_else(|| {
                    tr!(
                        "Webplayer ist nicht verfügbar",
                        "Web player is not available"
                    )
                    .to_owned()
                })
                .and_then(|view| {
                    view.evaluate_script(&script)
                        .map_err(|error| error.to_string())
                });
            if let Err(error) = result {
                self.abort_automatic_recording(&trf!(
                    "Wiedergabestart fehlgeschlagen: {error}",
                    "Playback start failed: {error}"
                ));
                return;
            }
            self.track_status = trf!(
                "Wiedergabestart angefordert: {}",
                "Playback start requested: {}",
                track.title
            );
            app_log::info(app_log::Area::Tasks, &self.track_status);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// `true` as long as a recording is running.
    #[cfg(target_os = "windows")]
    #[must_use]
    fn any_slot_recording(&self) -> bool {
        self.slot.process_recording.is_some()
    }

    /// Red luminaire with “REC” as an indication of an ongoing recording. It blinks quietly
    /// in two-second time; in the dark half it remains faintly visible so that the header
    /// does not jump.
    #[cfg(target_os = "windows")]
    fn render_rec_led(ui: &mut egui::Ui) -> egui::Response {
        let time = ui.input(|input| input.time);
        let color = if rec_led_lit(time) {
            ALERT_RED
        } else {
            ALERT_RED.gamma_multiply(0.25)
        };
        // Redraw as soon as the half changes.
        let to_next_half = REC_BLINK_HALF - time.rem_euclid(REC_BLINK_HALF);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(to_next_half));
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 6.0, color);
            ui.label(egui::RichText::new("REC").strong().color(color));
        })
        .response
        .on_hover_text(tr!("Aufnahme läuft", "Recording"))
    }

    #[cfg(target_os = "windows")]
    fn render_webplayer_recording_button(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let recording = self.slot.process_recording.is_some();
        let response = ui
            .add_enabled(
                if recording {
                    !self.slot.recording_stopping
                } else {
                    self.webplayer_recording_can_start()
                },
                egui::Button::new(if recording {
                    tr!("Webplayer-Aufnahme stoppen", "Stop web player recording")
                } else {
                    tr!("Webplayer-Aufnahme starten", "Start web player recording")
                }),
            )
            .on_hover_text(
                tr!("Aufnahme starten, Titel abspielen und selbst stoppen. Benötigt den Webplayer und einen Ausgabeordner; alle Medien dieses Profils werden mitgeschnitten.", "Start recording, play a track and stop yourself. Needs the web player and an output folder; all media of this profile are captured."),
            );
        if response.clicked() {
            if recording {
                self.stop_recording();
            } else {
                self.start_process_recording(false);
            }
        }
        response
    }

    /// Where a web player recording in `format` is written: the task's folder and name
    /// during the automatic recording, otherwise a unique name in `folder`.
    #[cfg(target_os = "windows")]
    fn recording_target(
        &self,
        folder: &std::path::Path,
        format: output_folder::OutputFormat,
    ) -> Result<PathBuf, String> {
        let path = if let Some(run) = &self.slot.automatic_recording {
            let day = output_folder::local_day().map_err(|error| error.to_string())?;
            let playlist = self.task_playlists.get(&run.track().id).map(String::as_str);
            let target =
                output_folder::recording_folder(folder, self.output_subfolders, &day, playlist)
                    .map_err(|error| {
                        trf!(
                            "Unterordner nicht angelegt: {error}",
                            "Subfolder not created: {error}"
                        )
                    })?;
            output_folder::recording_path(&target, &run.track().title, format)
                .map_err(|error| error.to_string())?
        } else {
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| error.to_string())?;
            folder.join(trf!(
                "Webplayer-Aufnahme-{}-{}.wav",
                "Web-player-recording-{}-{}.wav",
                time.as_nanos(),
                std::process::id()
            ))
        };
        Ok(path)
    }

    #[cfg(target_os = "windows")]
    fn start_process_recording(&mut self, diagnostic: bool) {
        let result = (|| {
            if let Some(error) = &self.audio_output_error {
                if !self.record_without_output {
                    return Err(format!("{} ({error})", no_audio_output()));
                }
                app_log::info(
                    app_log::Area::Recording,
                    format!("Diagnose: Aufnahme ohne Ausgabegerät, keine Stummschaltung ({error})"),
                );
            }
            if self.convert_page.running() {
                return Err(tr!(
                    "Eine Konvertierung läuft; bitte warten oder sie abbrechen",
                    "A conversion is running; please wait or cancel it"
                )
                .to_owned());
            }
            let webview = self.slot.webview.as_ref().ok_or(tr!(
                "Webplayer ist nicht verfügbar",
                "Web player is not available"
            ))?;
            if self.slot.recording_profile.is_none() {
                return Err(tr!(
                    "Webplayer-Profil ist nicht geöffnet",
                    "Web player profile is not open"
                )
                .to_owned());
            }
            let folder = self.output_folder.as_ref().ok_or(tr!(
                "Bitte zuerst einen Ausgabeordner auswählen",
                "Please choose an output folder first"
            ))?;
            let format = self.output_format.ok_or(tr!(
                "Ausgabeformat ist nicht verfügbar",
                "Output format is not available"
            ))?;
            if !matches!(
                format,
                output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac
            ) {
                return Err(tr!(
                    "Für Webplayer-Aufnahmen WAV oder FLAC wählen",
                    "Choose WAV or FLAC for web player recordings"
                )
                .to_owned());
            }
            let path = self.recording_target(folder, format)?;
            let pid = process_loopback::browser_process_id(webview)?;
            app_log::debug(
                app_log::Area::Recording,
                format!("Browserprozess des Webplayers: PID {pid}"),
            );
            let recording = process_loopback::ProcessRecording::start(pid, path.clone())
                .map_err(|error| error.to_string())?;
            Ok((recording, path, format))
        })();
        let kind = if diagnostic {
            "Diagnoseaufnahme"
        } else {
            "Webplayer-Aufnahme"
        };
        app_log::info(
            app_log::Area::Recording,
            format!(
                "{kind} angefordert; Titel: {}",
                self.slot
                    .playing_title
                    .as_deref()
                    .unwrap_or("nicht erkannt")
            ),
        );
        match result {
            Ok((recording, path, format)) => {
                app_log::info(
                    app_log::Area::Recording,
                    format!("{kind}: Ziel {}; Format {}", path.display(), format.label()),
                );
                self.slot.process_recording = Some(recording);
                self.slot.output_target = Some(path);
                self.slot.retitled = false;
                self.slot.process_diagnostic = diagnostic;
                self.slot.recording_format = Some(format);
                self.slot.recording_status = tr!(
                    "Webplayer-Aufnahme wird gestartet …",
                    "Starting web player recording …"
                )
                .into();
            }
            Err(error) => {
                self.slot.recording_status = trf!(
                    "Webplayer-Aufnahme konnte nicht gestartet werden: {error}",
                    "Web player recording could not be started: {error}"
                );
                app_log::info(app_log::Area::Recording, &self.slot.recording_status);
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn render_output_format(&mut self, ui: &mut egui::Ui) {
        settings_row(ui, "Format", |ui| {
            if let Some(format) = self.output_format {
                let mut selected = format;
                ui.add_enabled_ui(
                    self.slot.process_recording.is_none() && self.slot.conversion.is_none(),
                    |ui| {
                        egui::ComboBox::from_id_salt("output_format")
                            .width(160.0)
                            .selected_text(format.label())
                            .show_ui(ui, |ui| {
                                for candidate in [
                                    output_folder::OutputFormat::Wav,
                                    output_folder::OutputFormat::Flac,
                                    output_folder::OutputFormat::Mp3,
                                ] {
                                    ui.selectable_value(
                                        &mut selected,
                                        candidate,
                                        candidate.label(),
                                    );
                                }
                            });
                    },
                );
                if selected != format {
                    match output_folder::save_format(selected) {
                        Ok(()) => {
                            self.output_format = Some(selected);
                            self.output_format_status.clear();
                            app_log::info(
                                app_log::Area::Output,
                                format!("Ausgabeformat: {}", selected.label()),
                            );
                        }
                        Err(error) => {
                            self.output_format_status = trf!(
                                "Ausgabeformat konnte nicht gespeichert werden: {error}",
                                "Output format could not be saved: {error}"
                            );
                            app_log::info(app_log::Area::Output, &self.output_format_status);
                        }
                    }
                }
                if self.output_format == Some(output_folder::OutputFormat::Mp3) {
                    settings_hint(
                        ui,
                        tr!("MP3 ist noch nicht integriert; für eine Aufnahme WAV oder FLAC wählen.", "MP3 is not integrated yet; choose WAV or FLAC for a recording."),
                    );
                } else if self.output_format == Some(output_folder::OutputFormat::Flac) {
                    settings_hint(
                        ui,
                        tr!(
                            "Die WAV-Aufnahme bleibt nach der FLAC-Konvertierung erhalten.",
                            "The WAV recording is kept after the FLAC conversion."
                        ),
                    );
                }
            }
            settings_error(ui, &self.output_format_status);
        });
    }

    /// Switch for subfolders per day and per playlist.
    #[cfg(target_os = "windows")]
    fn render_output_subfolders(&mut self, ui: &mut egui::Ui) {
        let mut wanted = self.output_subfolders;
        settings_row(ui, tr!("Unterordner", "Subfolders"), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut wanted.by_day, tr!("pro Tag", "per day"))
                    .on_hover_text(tr!("Ein Ordner je Aufnahmetag, z. B. 06-12-2026", "One folder per recording day, e.g. 06-12-2026"));
                ui.add_space(12.0);
                ui.checkbox(&mut wanted.by_playlist, tr!("pro Playlist/Album", "per playlist/album")).on_hover_text(
                    tr!("Ein Ordner je Playlist oder Album, aus dem der Titel vorgemerkt wurde; andere Titel ohne Unterordner", "One folder per playlist or album the track was queued from; other tracks without subfolder"),
                );
            });
        });
        if wanted != self.output_subfolders {
            match output_folder::save_subfolders(wanted) {
                Ok(()) => {
                    self.output_subfolders = wanted;
                    self.output_subfolders_status.clear();
                    app_log::info(
                        app_log::Area::Output,
                        format!(
                            "Unterordner: pro Tag {}, pro Playlist/Album {}",
                            if wanted.by_day { "an" } else { "aus" },
                            if wanted.by_playlist { "an" } else { "aus" }
                        ),
                    );
                }
                Err(error) => {
                    self.output_subfolders_status = trf!(
                        "Unterordner-Einstellung konnte nicht gespeichert werden: {error}",
                        "Subfolder setting could not be saved: {error}"
                    );
                    app_log::info(app_log::Area::Output, &self.output_subfolders_status);
                }
            }
        }
        settings_error(ui, &self.output_subfolders_status);
    }

    /// Log folder selection. The default is `<output folder>\log`.
    #[cfg(target_os = "windows")]
    fn render_log_folder(&mut self, ui: &mut egui::Ui) {
        settings_row(ui, tr!("Log-Ordner", "Log folder"), |ui| {
            match (
                &self.log_folder,
                output_folder::log_dir(None, self.output_folder.as_deref()),
            ) {
                (Some(folder), _) => path_field(ui, &folder.display().to_string(), None),
                (None, Some(default)) => {
                    path_field(
                        ui,
                        &default.display().to_string(),
                        Some(tr!("Vorgabe", "Default")),
                    );
                }
                (None, None) => path_field(
                    ui,
                    tr!(
                        "Unterordner „log“ im Ausgabeordner (noch nicht festgelegt)",
                        "Subfolder “log” in the output folder (not set yet)"
                    ),
                    Some(tr!("Vorgabe", "Default")),
                ),
            }
            ui.horizontal(|ui| {
                if ui
                    .button(tr!("Ordner auswählen …", "Choose folder …"))
                    .clicked()
                {
                    match output_folder::choose() {
                        Ok(Some(folder)) => match output_folder::save_log_folder(&folder) {
                            Ok(()) => {
                                app_log::info(
                                    app_log::Area::App,
                                    format!("Log-Ordner: {}", folder.display()),
                                );
                                self.log_folder = Some(folder);
                                self.log_folder_status.clear();
                                self.apply_log_dir();
                            }
                            Err(error) => {
                                self.log_folder_status = trf!(
                                    "Log-Ordner konnte nicht gespeichert werden: {error}",
                                    "Log folder could not be saved: {error}"
                                );
                                app_log::info(app_log::Area::App, &self.log_folder_status);
                            }
                        },
                        Ok(None) => {
                            app_log::debug(
                                app_log::Area::App,
                                "Auswahl des Log-Ordners abgebrochen",
                            );
                        }
                        Err(error) => {
                            self.log_folder_status = trf!(
                                "Ordnerdialog konnte nicht geöffnet werden: {error}",
                                "Folder dialog could not be opened: {error}"
                            );
                            app_log::info(app_log::Area::App, &self.log_folder_status);
                        }
                    }
                }
                if ui
                    .add_enabled(
                        self.log_folder.is_some(),
                        egui::Button::new(tr!("Zurücksetzen", "Reset")),
                    )
                    .on_hover_text(tr!(
                        "Wieder den Unterordner „log“ im Ausgabeordner verwenden",
                        "Use the subfolder “log” in the output folder again"
                    ))
                    .clicked()
                {
                    match output_folder::reset_log_folder() {
                        Ok(()) => {
                            app_log::info(app_log::Area::App, "Log-Ordner: Vorgabe");
                            self.log_folder = None;
                            self.log_folder_status.clear();
                            self.apply_log_dir();
                        }
                        Err(error) => {
                            self.log_folder_status = trf!(
                                "Log-Ordner konnte nicht zurückgesetzt werden: {error}",
                                "Log folder could not be reset: {error}"
                            );
                            app_log::info(app_log::Area::App, &self.log_folder_status);
                        }
                    }
                }
            });
            settings_hint(
                ui,
                tr!("Je App-Start eine Datei; es bleiben die fünf neuesten. Ein Wechsel beginnt sofort eine neue Datei im gewählten Ordner.", "One file per app start; the five newest are kept. A change starts a new file in the chosen folder at once."),
            );
            settings_error(ui, &self.log_folder_status);
        });
    }

    /// Starts the log file in the set folder if it does not run there yet. Without an output
    /// folder and without its own log folder, there is no file; the messages then wait in
    /// memory.
    #[cfg(target_os = "windows")]
    fn apply_log_dir(&mut self) {
        let Some(dir) =
            output_folder::log_dir(self.log_folder.as_deref(), self.output_folder.as_deref())
        else {
            return;
        };
        if self.active_log_dir.as_ref() == Some(&dir) {
            return;
        }
        match app_log::open_file(&dir) {
            Ok(_) => self.active_log_dir = Some(dir),
            Err(error) => {
                self.log_folder_status = trf!(
                    "Protokolldatei in {} konnte nicht angelegt werden: {error}",
                    "Log file in {} could not be created: {error}",
                    dir.display()
                );
                app_log::info(app_log::Area::App, &self.log_folder_status);
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn render_output_folder(&mut self, ui: &mut egui::Ui) {
        settings_row(ui, tr!("Ordner", "Folder"), |ui| {
            match &self.output_folder {
                Some(folder) => path_field(ui, &folder.display().to_string(), None),
                None => path_field(ui, tr!("Nicht festgelegt", "Not set"), None),
            }
            if ui
                .add_enabled(
                    self.slot.process_recording.is_none() && self.slot.conversion.is_none(),
                    egui::Button::new(tr!("Ordner auswählen …", "Choose folder …")),
                )
                .clicked()
            {
                match output_folder::choose() {
                    Ok(Some(folder)) => match output_folder::save(&folder) {
                        Ok(()) => {
                            app_log::info(
                                app_log::Area::Output,
                                format!("Ausgabeordner: {}", folder.display()),
                            );
                            self.output_folder = Some(folder);
                            self.output_folder_status.clear();
                            self.apply_log_dir();
                        }
                        Err(error) => {
                            self.output_folder_status = trf!(
                                "Ausgabeordner konnte nicht gespeichert werden: {error}",
                                "Output folder could not be saved: {error}"
                            );
                            app_log::info(app_log::Area::Output, &self.output_folder_status);
                        }
                    },
                    Ok(None) => {
                        app_log::debug(app_log::Area::Output, "Ordnerauswahl abgebrochen");
                    }
                    Err(error) => {
                        self.output_folder_status = trf!(
                            "Ordnerdialog konnte nicht geöffnet werden: {error}",
                            "Folder dialog could not be opened: {error}"
                        );
                        app_log::info(app_log::Area::Output, &self.output_folder_status);
                    }
                }
            }
            settings_error(ui, &self.output_folder_status);
        });
    }

    #[cfg(target_os = "windows")]
    fn stop_recording(&mut self) {
        let result = self
            .slot
            .process_recording
            .as_ref()
            .map(process_loopback::ProcessRecording::request_stop);
        if let Some(result) = result {
            match result {
                Ok(()) => {
                    self.slot.recording_stopping = true;
                    self.slot.recording_status =
                        tr!("Aufnahme wird abgeschlossen …", "Finishing recording …").into();
                    app_log::info(app_log::Area::Recording, "Stopp der Aufnahme angefordert");
                }
                Err(error) => {
                    self.slot.recording_status =
                        trf!("Stop fehlgeschlagen: {error}", "Stop failed: {error}");
                    app_log::info(app_log::Area::Recording, &self.slot.recording_status);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    /// Outputs a tested recording. `trim`: Frames to be removed before the first signal. The
    /// file is under its temporary name until publication; if the output fails, it is
    /// removed.
    fn finish_capture(
        &mut self,
        ctx: &egui::Context,
        result: Result<
            (
                process_loopback::RecordingSummary,
                process_capture::SealedWav,
            ),
            String,
        >,
        trim: Option<u64>,
        repair: Option<gap_repair::Plan>,
    ) {
        let format = self.slot.recording_format.take();
        self.slot.recording_stopping = false;
        let tags = self.recording_tags();
        // If the web player has reported another track text, the file gets the name;
        // existing files remain unaffected.
        let result = result.map(|(summary, mut wav)| {
            if std::mem::take(&mut self.slot.retitled) {
                self.retarget_output(&mut wav, format);
                self.slot.output_target = Some(wav.destination().to_path_buf());
            }
            (summary, wav)
        });
        match result {
            Ok((summary, wav)) if format == Some(output_folder::OutputFormat::Flac) => {
                let range = trim.and_then(|skip| {
                    Some(u32::try_from(skip).ok()?..u32::try_from(summary.frames).ok()?)
                });
                if trim.is_some() && range.is_none() {
                    self.add_conversion_warning(
                        tr!("Stille am Anfang nicht entfernt: Die Aufnahme ist für den Framebereich zu lang.", "Silence at the start not removed: the recording is too long for the frame range."),
                    );
                }
                if let Err(error) = self.start_flac_conversion(ctx, summary, wav, range, repair) {
                    self.finish_recording(Err(error));
                }
            }
            Ok((summary, wav)) if format == Some(output_folder::OutputFormat::Wav) => {
                if trim.is_some() || repair.is_some() {
                    if let Err(error) = self.start_wav_output(ctx, summary, wav, trim, repair) {
                        self.finish_recording(Err(error));
                    }
                } else {
                    let result = finish_wav(wav, summary, None, &tags).map(|done| done.summary);
                    self.finish_recording(result);
                }
            }
            Ok((_, wav)) => {
                let message = process_loopback::rejected(
                    tr!("Unbekanntes Aufnahmeformat", "Unknown recording format"),
                    wav,
                );
                self.finish_recording(Err(message));
            }
            Err(error) => self.finish_recording(Err(error)),
        }
    }

    /// Re-forms the target name from the current track of the run, in the same folder. If
    /// this fails, the previous name remains.
    #[cfg(target_os = "windows")]
    fn retarget_output(
        &self,
        wav: &mut process_capture::SealedWav,
        format: Option<output_folder::OutputFormat>,
    ) {
        let (Some(run), Some(folder)) = (
            self.slot.automatic_recording.as_ref(),
            wav.destination().parent(),
        ) else {
            return;
        };
        let format = format.unwrap_or(output_folder::OutputFormat::Wav);
        match output_folder::recording_path(folder, &run.track().title, format) {
            Ok(path) => {
                app_log::info(
                    app_log::Area::Output,
                    format!("Zielname nach dem Titel des Webplayers: {}", path.display()),
                );
                wav.retarget(path);
            }
            Err(error) => app_log::info(
                app_log::Area::Output,
                format!("Zielname nicht angepasst, bisheriger Name bleibt: {error}"),
            ),
        }
    }

    /// Tags of the track that is currently being recorded automatically; otherwise empty.
    #[cfg(target_os = "windows")]
    fn recording_tags(&self) -> audio_tags::Tags {
        self.slot
            .automatic_recording
            .as_ref()
            .map(|run| self.tags_for(run.track()))
            .unwrap_or_default()
    }

    #[cfg(target_os = "windows")]
    #[expect(
        clippy::too_many_lines,
        reason = "Ein Ablauf in fester Reihenfolge; eine Aufteilung nur nach Zeilenzahl trennt zusammengehörende Zustandswechsel"
    )]
    fn finish_process_capture(
        &mut self,
        ctx: &egui::Context,
        result: Result<process_loopback::CaptureResult, String>,
        started: Option<u64>,
    ) {
        if std::mem::take(&mut self.slot.process_aborted) {
            self.slot.process_diagnostic = false;
            self.slot.recording_format = None;
            self.slot.recording_stopping = false;
            self.leave_for_settings_after_failure();
            self.slot.recording_status = match result {
                Ok(capture) => process_loopback::rejected(
                    tr!("Aufnahme abgebrochen", "Recording cancelled"),
                    capture.wav,
                ),
                Err(error) => trf!(
                    "Aufnahme abgebrochen: {error}",
                    "Recording cancelled: {error}"
                ),
            };
            app_log::info(app_log::Area::Recording, &self.slot.recording_status);
            if started.is_some() {
                if self.slot.take.end == take::End::Recording {
                    self.slot.take.end = take::End::Cancelled;
                }
                self.log_lost_gaps(if self.restart_next.is_some() {
                    tr!(
                        "Die Aufnahme wurde verworfen, der Titel von vorne begonnen",
                        "The recording was discarded, the track started over"
                    )
                } else {
                    tr!(
                        "Die Aufnahme wurde abgebrochen und verworfen",
                        "The recording was cancelled and discarded"
                    )
                });
            }
            return;
        }
        // Without a reported start, the signal level indicator still shows the previous
        // recording; its result remains unchanged.
        if started.is_some() {
            match &result {
                Ok(_) if self.slot.take.end == take::End::Recording => {
                    self.slot.take.end = take::End::Saving;
                }
                Ok(_) => {}
                Err(error) => {
                    self.slot.take.break_off(error);
                    self.log_lost_gaps(tr!(
                        "Die Aufnahme ist gescheitert, es gibt keine Datei",
                        "The recording failed, there is no file"
                    ));
                }
            }
        }
        if !std::mem::take(&mut self.slot.process_diagnostic) {
            let mut report = self.capture_report(started);
            match result {
                Ok(result) => {
                    report.frames = Some(result.summary.frames);
                    // Only a fully recorded track is cut; aborted runs are already finished
                    // here.
                    let trim = if self.slot.automatic_recording.is_some() {
                        Self::leading_silence(&result.summary.info.path, &mut report)
                    } else {
                        None
                    };
                    // If all the gaps are in the silence that is cut off before the track,
                    // the output does not contain any of them. The diagnosis is then only in
                    // the recording log and as a DEBUG message, not in the surface or in the
                    // history.
                    let only_cut_off = result
                        .gaps_end
                        .is_some_and(|end| trim.is_some_and(|skip| end <= skip));
                    let mut warning = result.warning;
                    if only_cut_off {
                        if let Some(problem) = warning.take() {
                            let problem = format!("Nur im abgeschnittenen Vorlauf: {problem}");
                            app_log::debug(app_log::Area::Recording, &problem);
                            report.warning = Some(problem);
                        }
                    }
                    let (mut gaps, mut gap_frames, mut gaps_end) =
                        (result.gaps, result.gap_frames, result.gaps_end);
                    let (silences, belongs) = if self.slot.automatic_recording.is_some() {
                        self.unexpected_silences(result.silences, trim, &report)
                    } else {
                        (Vec::new(), false)
                    };
                    self.slot.silence_belongs = belongs;
                    if let Some(last) = silences.last() {
                        let problem = silence_warning(&silences, trim);
                        let end = last.start + last.frames;
                        if let Some(reported) = &mut warning {
                            reported.push(' ');
                            reported.push_str(&problem);
                            // After a discontinuity, the situation remains unknown.
                            gaps_end = gaps_end.map(|known| known.max(end));
                        } else {
                            // Reported gaps were only in advance.
                            (gaps, gap_frames, gaps_end) = (0, 0, Some(end));
                            warning = Some(problem);
                        }
                        gaps += u32::try_from(silences.len()).unwrap_or(u32::MAX);
                        gap_frames += silences.iter().map(|gap| gap.frames).sum::<u64>();
                        for silence in &silences {
                            self.slot.take.levels.add_gap(*silence);
                        }
                    }
                    let gap_list = result.gap_list.map(|mut list| {
                        list.extend(&silences);
                        list.sort_unstable_by_key(|gap| gap.start);
                        list
                    });
                    self.slot.output_note = warning.as_ref().map(|_| {
                        gap_note(
                            gaps,
                            gap_frames,
                            gaps_end,
                            trim,
                            result.summary.info.sample_rate,
                        )
                    });
                    self.slot.pending_report = Some(report);
                    self.slot.capture_problem = warning.is_some();
                    // If the repetition also has a gap, the filling from the first recording
                    // decides whether a warning remains.
                    let repair = warning
                        .as_ref()
                        .and(self.slot.automatic_recording.as_ref())
                        .and_then(|run| self.gap_retries.get(&run.track().id))
                        .map(|first| gap_repair::Plan {
                            donor: first.path.clone(),
                            donor_gaps: first.gaps.clone(),
                            gaps: gap_list.as_deref().map(|gaps| in_music(gaps, trim)),
                        });
                    if let (Some(problem), None) = (&warning, &repair) {
                        self.warn_recording(problem);
                    }
                    if warning.is_some() {
                        self.open_gap_report(gap_list.as_deref(), &silences, trim);
                    }
                    self.slot.capture_gaps = gap_list;
                    self.slot.capture_silences = silences;
                    self.slot.conversion_warning = warning;
                    self.finish_capture(ctx, Ok((result.summary, result.wav)), trim, repair);
                }
                Err(error) => {
                    self.slot.pending_report = Some(report);
                    self.warn_recording(&error);
                    self.finish_capture(ctx, Err(error), None, None);
                }
            }
            return;
        }
        self.slot.recording_format = None;
        self.slot.recording_stopping = false;
        self.leave_for_settings_after_failure();
        // The user himself has started and finished a diagnosis recording; it is output as
        // WAV, even with interruption.
        self.slot.recording_status = match result {
            Ok(result) => {
                let frames = result.summary.frames;
                if result.warning.is_some() {
                    self.open_gap_report(result.gap_list.as_deref(), &[], None);
                    self.gap_log.settle(gap_log::Outcome::Unrepaired(
                        tr!(
                            "Eine Diagnoseaufnahme wird nicht wiederholt",
                            "A diagnostic recording is not repeated"
                        )
                        .into(),
                    ));
                    self.gap_log.close(0);
                }
                let published = result.wav.publish();
                self.slot.take.end = match &published {
                    Ok(_) => take::End::Saved,
                    Err(error) => take::End::Failed(error.to_string()),
                };
                match published {
                    Ok(path) => match result.warning {
                        Some(warning) => trf!(
                            "Diagnose fehlgeschlagen: {warning}; WAV zur Prüfung: {}", "Diagnosis failed: {warning}; WAV for checking: {}",
                            path.display()
                        ),
                        None => trf!(
                            "Diagnose beendet; WAV zur Prüfung: {} ({frames} Frames). Keine FLAC, kein Verlauf, kein Aufgabenabschluss.", "Diagnosis finished; WAV for checking: {} ({frames} frames). No FLAC, no history, no task completion.",
                            path.display()
                        ),
                    },
                    Err(error) => {
                        trf!("Diagnose-WAV konnte nicht gespeichert werden: {error}", "Diagnostic WAV could not be saved: {error}")
                    }
                }
            }
            Err(error) => trf!(
                "Diagnose fehlgeschlagen: {error}",
                "Diagnosis failed: {error}"
            ),
        };
        app_log::info(app_log::Area::Recording, &self.slot.recording_status);
    }

    #[cfg(target_os = "windows")]
    /// Includes a published edition or error. The tags already have the output at this time.
    #[expect(
        clippy::too_many_lines,
        reason = "Ein Ablauf in fester Reihenfolge; eine Aufteilung nur nach Zeilenzahl trennt zusammengehörende Zustandswechsel"
    )]
    fn finish_recording(&mut self, result: Result<process_loopback::RecordingSummary, String>) {
        self.slot.output_target = None;
        let output_path = result
            .as_ref()
            .ok()
            .map(|summary| summary.info.path.clone());
        if self.slot.take.end == take::End::Saving {
            self.slot.take.end = match &result {
                Ok(_) => take::End::Saved,
                Err(error) => take::End::Failed(error.clone()),
            };
        }
        let warning = self.slot.conversion_warning.take();
        let report_warning = warning.clone();
        let failed = result.as_ref().err().cloned();
        // A finished task wanders with track and hint into the history once its output is
        // noted (see below).
        let clean = !std::mem::take(&mut self.slot.capture_problem);
        let mut task_entry = match (&result, &self.slot.automatic_recording) {
            (Ok(summary), Some(run)) if clean => Some(
                history_store::Entry::from_summary(summary).map(|mut entry| {
                    let known = self.task_tags.get(&run.track().id);
                    entry.title = Some(run.track().title.clone());
                    entry.track_id = Some(run.track().id.clone());
                    entry.started_unix_seconds = self.slot.run_started_unix_seconds;
                    entry.artist = known.and_then(|tags| tags.artist.clone());
                    entry.album = known.and_then(|tags| tags.album.clone());
                    entry.year = known.and_then(|tags| tags.year.clone());
                    entry.note.clone_from(&warning);
                    entry
                }),
            ),
            _ => None,
        };
        let archived = task_entry.is_some();
        let (success, status) = match (result, warning) {
            (Ok(summary), Some(warning)) => (
                false,
                trf!(
                    "Ausgabe: {} ({} Frames). {warning}{}",
                    "Output: {} ({} frames). {warning}{}",
                    summary.info.path.display(),
                    summary.frames,
                    if archived {
                        ""
                    } else {
                        tr!(" Kein Verlaufseintrag.", " No history entry.")
                    }
                ),
            ),
            (Err(error), Some(warning)) => (false, format!("{error}. {warning}")),
            (Ok(summary), None) => {
                let saved = trf!(
                    "Gespeichert: {} ({} Frames)",
                    "Saved: {} ({} frames)",
                    summary.info.path.display(),
                    summary.frames
                );
                if archived {
                    (true, saved)
                } else {
                    match history_store::Entry::from_summary(&summary)
                        .and_then(|entry| history_store::save(&entry))
                    {
                        Ok(()) => {
                            self.refresh_history();
                            if let Some(error) = &self.history_error {
                                (false, format!("{saved}; {error}"))
                            } else {
                                (true, saved)
                            }
                        }
                        Err(error) => (
                            false,
                            trf!(
                                "{saved}; Verlauf konnte nicht gespeichert werden: {error}",
                                "{saved}; history could not be saved: {error}"
                            ),
                        ),
                    }
                }
            }
            (Err(error), None) => (false, error),
        };
        app_log::info(
            app_log::Area::Output,
            if success {
                format!("Ausgabe abgeschlossen. {status}")
            } else {
                format!("Ausgabe nicht abgeschlossen: {status}")
            },
        );
        let capture_gaps = self.slot.capture_gaps.take();
        let capture_silences = std::mem::take(&mut self.slot.capture_silences);
        let trimmed = self
            .slot
            .pending_report
            .as_ref()
            .and_then(|report| report.trimmed_frames)
            .unwrap_or(0);
        let silence_belongs = std::mem::take(&mut self.slot.silence_belongs);
        if let Some(mut report) = self.slot.pending_report.take() {
            report.outcome.clone_from(&status);
            report.output.clone_from(&output_path);
            // An already entered preliminary diagnosis remains.
            if report_warning.is_some() {
                report.warning = report_warning;
            }
            Self::save_report(report);
        }
        if let Some(error) = failed.as_deref() {
            let outcome = gap_log::Outcome::Unrepaired(trf!(
                "Datei nicht gespeichert: {error}",
                "File not saved: {error}"
            ));
            self.gap_log.settle(outcome.clone());
            if let Some(run) = &self.slot.automatic_recording {
                if self.gap_retries.contains_key(&run.track().id) {
                    self.gap_log.settle_first(&run.track().id, outcome);
                }
            }
        }
        self.slot.recording_status = status;
        if self.slot.automatic_recording.is_some() {
            if let Some(output) = output_path {
                let saved = self
                    .slot
                    .automatic_recording
                    .as_ref()
                    .zip(self.task_outputs_path.as_ref())
                    .ok_or_else(|| {
                        tr!(
                            "Aufgabenstatus ist nicht verfügbar",
                            "Task status is not available"
                        )
                        .to_owned()
                    })
                    .and_then(|(run, path)| {
                        let mut outputs = self.task_outputs.clone();
                        outputs.insert(run.track().id.clone(), output);
                        task_store::save_outputs(path, &outputs)
                            .map_err(|error| error.to_string())?;
                        Ok(outputs)
                    });
                match saved {
                    Ok(outputs) => {
                        self.task_outputs = outputs;
                        let mut note = self.slot.output_note.take();
                        let mut repeat = false;
                        if let Some(run) = &self.slot.automatic_recording {
                            let id = run.track().id.clone();
                            // A gap in the music gets a second attempt. The file of the
                            // first one remains; the new one gets its own name.
                            let first = self.gap_retries.remove(&id);
                            if first.is_some() {
                                self.gap_log.settle_first(
                                    &id,
                                    match &note {
                                        Some(_) => gap_log::Outcome::Unrepaired(
                                            tr!(
                                                "Auch die Wiederholung hat eine Lücke",
                                                "The repeat has a gap too"
                                            )
                                            .into(),
                                        ),
                                        None if silence_belongs => gap_log::Outcome::PartOfTitle,
                                        None => gap_log::Outcome::Repeated,
                                    },
                                );
                            }
                            match first {
                                Some(first) => match &mut note {
                                    Some(text) => {
                                        *text = trf!(
                                            "{text} Auch die automatische Wiederholung hatte eine Lücke; die erste Aufnahme liegt unter {}.", "{text} The automatic repeat had a gap too; the first recording is at {}.",
                                            first.path.display()
                                        );
                                    }
                                    None => app_log::info(
                                        app_log::Area::Tasks,
                                        format!(
                                            "Ausgabe der Wiederholung ohne Lücke; die erste Aufnahme mit Lücke bleibt unter {} erhalten.",
                                            first.path.display()
                                        ),
                                    ),
                                },
                                None if note.is_some() => {
                                    if let Some(first) = self.task_outputs.get(&id) {
                                        self.gap_retries.insert(
                                            id.clone(),
                                            FirstTake {
                                                path: first.clone(),
                                                gaps: gaps_in_output(
                                                    capture_gaps.as_deref(),
                                                    trimmed,
                                                ),
                                                silences: gaps_in_output(
                                                    Some(&capture_silences),
                                                    trimmed,
                                                )
                                                .unwrap_or_default(),
                                            },
                                        );
                                        repeat = true;
                                        self.gap_log.settle(gap_log::Outcome::Repeating);
                                    }
                                }
                                None => {}
                            }
                            match note {
                                Some(note) => self.task_output_notes.insert(id, note),
                                None => self.task_output_notes.remove(&id),
                            };
                            self.save_task_output_notes();
                        }
                        if let Some(run) = &self.slot.automatic_recording {
                            let id = run.track().id.clone();
                            self.task_errors.remove(&id);
                            if let Some(entry) = task_entry.take() {
                                self.archive_finished_task(&id, entry);
                            }
                        }
                        if repeat {
                            if let Some(run) = self.slot.automatic_recording.as_mut() {
                                run.repeat_current();
                            }
                        }
                        // The next track will only be determined now, so that tracks that
                        // were recorded during the run can also be added.
                        let next = if self.automatic_session {
                            self.next_unclaimed_task()
                        } else {
                            None
                        };
                        if let (Some(run), Some(track)) =
                            (self.slot.automatic_recording.as_mut(), next)
                        {
                            run.add(track);
                        }
                        let advanced = self
                            .slot
                            .automatic_recording
                            .as_mut()
                            .is_some_and(|run| run.advance(std::time::Instant::now()));
                        if advanced {
                            self.track_status = if repeat {
                                tr!("Lücke in der Aufnahme; der Titel wird einmal neu aufgenommen, die erste Datei bleibt erhalten.", "Gap in the recording; the track is recorded once more, the first file is kept.").into()
                            } else {
                                tr!(
                                    "Ausgabe gespeichert; nächster Titel wird vorbereitet.",
                                    "Output saved; preparing next track."
                                )
                                .into()
                            };
                            if self.slot.playback_state == Some(tracks::PlaybackState::Playing) {
                                if let Err(error) = self.pause_webplayer() {
                                    self.abort_automatic_recording(&error);
                                }
                            }
                        } else {
                            self.slot.automatic_recording = None;
                            self.track_status = tr!("Aufgaben bearbeitet.", "Tasks done.").into();
                            // After the last track, the web player plays on his own from the
                            // next of his list (measured on 07-12-2026: “Insomnia (Radio
                            // Edit)” started 67 ms after the end and ran audibly after the
                            // silence switch). Therefore, it is always stopped here; a
                            // paused element remains unchanged.
                            if let Err(error) = self.pause_webplayer() {
                                self.track_status = format!("{} {error}", self.track_status);
                            }
                        }
                        app_log::info(app_log::Area::Tasks, &self.track_status);
                    }
                    Err(error) => {
                        self.slot.recording_status = trf!(
                            "{} Aufgabenstatus konnte nicht gespeichert werden: {error}",
                            "{} Task status could not be saved: {error}",
                            self.slot.recording_status
                        );
                        self.abort_automatic_recording(tr!(
                            "Aufgabenstatus konnte nicht gespeichert werden",
                            "Task status could not be saved"
                        ));
                    }
                }
            } else {
                self.abort_automatic_recording(tr!(
                    "Ausgabe konnte nicht erstellt werden",
                    "Output could not be created"
                ));
            }
        }
        if let Some(error) = failed {
            self.warn_recording(&error);
        }
        // If the automatic recording continues, the page remains standing.
        if !success && !self.automatic_active() {
            self.leave_for_settings_after_failure();
        }
        self.gap_log.close(trimmed);
    }

    /// Encode the verified recording as FLAC on a worker thread. Discard the WAV if
    /// verification succeeds, otherwise save it. `frames` limits FLAC output to a half-open
    /// frame range.
    #[cfg(target_os = "windows")]
    fn start_flac_conversion(
        &mut self,
        ctx: &egui::Context,
        summary: process_loopback::RecordingSummary,
        wav: process_capture::SealedWav,
        frames: Option<std::ops::Range<u32>>,
        repair: Option<gap_repair::Plan>,
    ) -> Result<(), String> {
        app_log::info(
            app_log::Area::Output,
            format!(
                "FLAC-Konvertierung: {} → {}",
                wav.temp_path().display(),
                wav.destination().with_extension("flac").display()
            ),
        );
        if let Some(range) = &frames {
            app_log::debug(
                app_log::Area::Output,
                format!(
                    "FLAC-Framebereich: {} bis {} (Ende exklusiv)",
                    range.start, range.end
                ),
            );
        }
        let tags = self.recording_tags();
        self.spawn_output(ctx, "flac-conversion", wav, move |wav| {
            repair_and_output(wav, repair.as_ref(), |wav| {
                finish_flac(wav, summary, frames, &tags)
            })
        })?;
        self.slot.recording_status =
            tr!("FLAC-Konvertierung läuft …", "FLAC conversion running …").into();
        Ok(())
    }

    /// On a worker thread, fill gaps according to `repair`, trim the first `skip` frames of
    /// the verified recording and publish it. If trimming fails, publish the original
    /// recording.
    #[cfg(target_os = "windows")]
    fn start_wav_output(
        &mut self,
        ctx: &egui::Context,
        summary: process_loopback::RecordingSummary,
        wav: process_capture::SealedWav,
        skip: Option<u64>,
        repair: Option<gap_repair::Plan>,
    ) -> Result<(), String> {
        if let Some(skip) = skip {
            app_log::info(
                app_log::Area::Output,
                format!(
                    "Stille am Anfang wird entfernt: {skip} Frames aus {}",
                    wav.temp_path().display()
                ),
            );
        }
        let tags = self.recording_tags();
        self.spawn_output(ctx, "wav-trim", wav, move |wav| {
            repair_and_output(wav, repair.as_ref(), |wav| {
                finish_wav(wav, summary, skip, &tags)
            })
        })?;
        self.slot.recording_status =
            tr!("Aufnahme wird gespeichert …", "Saving recording …").into();
        Ok(())
    }

    /// Start `job` on a worker thread and return the result through `slot.conversion`.
    /// Transfer the recording only after the thread starts so a failed start can still
    /// publish the untrimmed WAV.
    #[cfg(target_os = "windows")]
    fn spawn_output(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        wav: process_capture::SealedWav,
        job: impl FnOnce(process_capture::SealedWav) -> Result<OutputDone, String> + Send + 'static,
    ) -> Result<(), String> {
        let (wav_sender, wav_receiver) = std::sync::mpsc::channel();
        let (sender, receiver) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let result = match wav_receiver.recv() {
                    Ok(wav) => job(wav),
                    Err(_) => Err(tr!(
                        "Ausgabe-Arbeiter hat keine Aufnahme erhalten",
                        "Output worker received no recording"
                    )
                    .to_owned()),
                };
                if sender.send(result).is_ok() {
                    repaint.request_repaint();
                }
            });
        let failure = match spawned {
            Ok(_) => match wav_sender.send(wav) {
                Ok(()) => {
                    self.slot.conversion = Some(receiver);
                    return Ok(());
                }
                Err(std::sync::mpsc::SendError(wav)) => (
                    tr!("Ausgabe-Arbeiter ist beendet", "Output worker has ended").to_owned(),
                    wav,
                ),
            },
            Err(error) => (
                trf!(
                    "Ausgabe-Arbeiter konnte nicht gestartet werden: {error}",
                    "Output worker could not be started: {error}"
                ),
                wav,
            ),
        };
        let (error, wav) = failure;
        app_log::info(app_log::Area::Output, &error);
        match wav.publish() {
            Ok(path) => Err(trf!(
                "{error}. WAV-Aufnahme gespeichert: {}",
                "{error}. WAV recording saved: {}",
                path.display()
            )),
            Err(publish) => Err(trf!(
                "{error}. WAV-Aufnahme nicht gespeichert: {publish}",
                "{error}. WAV recording not saved: {publish}"
            )),
        }
    }

    /// Takes over the result of the filling: Filled gaps are no longer a disturbance and are
    /// only in the recording log, otherwise the reason for the note comes in the task row.
    #[cfg(target_os = "windows")]
    fn note_repair(&mut self, outcome: gap_repair::Outcome) {
        match outcome {
            gap_repair::Outcome::Filled { places, frames } => {
                let text = format!(
                    "Lücken der Wiederholung aus der ersten Aufnahme gefüllt: {places} {}, {frames} Frames ({} ms)",
                    if places == 1 { "Stelle" } else { "Stellen" },
                    frames * 1000 / u64::from(process_capture::SAMPLE_RATE)
                );
                app_log::info(app_log::Area::Output, &text);
                let diagnosis = self.slot.conversion_warning.take().unwrap_or_default();
                if let Some(report) = &mut self.slot.pending_report {
                    report.warning = Some(format!("{text}; vor dem Füllen: {diagnosis}"));
                }
                self.slot.output_note = None;
                self.slot.capture_problem = false;
                self.slot.take.levels.clear_gaps();
                self.gap_log.settle(gap_log::Outcome::Filled);
            }
            gap_repair::Outcome::Refused(reason) | gap_repair::Outcome::Damaged(reason) => {
                let text = trf!(
                    "Lücken nicht aus der ersten Aufnahme gefüllt: {reason}.",
                    "Gaps not filled from the first recording: {reason}."
                );
                app_log::info(app_log::Area::Output, &text);
                self.gap_log.settle(gap_log::Outcome::Unrepaired(reason));
                if let Some(note) = &mut self.slot.output_note {
                    note.push(' ');
                    note.push_str(&text);
                }
                if let Some(problem) = self.slot.conversion_warning.clone() {
                    self.warn_recording(&problem);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn add_conversion_warning(&mut self, text: &str) {
        app_log::info(app_log::Area::Output, text);
        match &mut self.slot.conversion_warning {
            Some(warning) => {
                warning.push(' ');
                warning.push_str(text);
            }
            None => self.slot.conversion_warning = Some(text.to_owned()),
        }
    }

    /// Abrupt silence, which is considered a mistake. Excluded are places behind the
    /// reported track end and those that already had the first recording in the same place:
    /// They belong to the track.
    #[cfg(target_os = "windows")]
    fn unexpected_silences(
        &self,
        mut silences: Vec<process_capture::Gap>,
        trim: Option<u64>,
        report: &recording_report::Report,
    ) -> (Vec<process_capture::Gap>, bool) {
        let end = report.end.and_then(|mark| mark.received_frame);
        silences.retain(|gap| end.is_none_or(|end| gap.start + gap.frames < end));
        let first = self
            .slot
            .automatic_recording
            .as_ref()
            .and_then(|run| self.gap_retries.get(&run.track().id));
        let found = silences.len();
        silences.retain(|gap| {
            let in_output = process_capture::Gap {
                start: gap.start.saturating_sub(trim.unwrap_or(0)),
                frames: gap.frames,
            };
            !first.is_some_and(|first| {
                first
                    .silences
                    .iter()
                    .any(|known| dropouts::same_place(known, &in_output))
            })
        });
        let belongs = silences.len() < found;
        if belongs {
            app_log::info(
                app_log::Area::Recording,
                format!(
                    "Abrupte Stille, die in beiden Aufnahmen an derselben Stelle liegt und damit zum Titel gehört: {}",
                    found - silences.len()
                ),
            );
        }
        (silences, belongs)
    }

    /// Begins the diagnostic report of a recording with gaps in the music. Without a
    /// complete list `gaps`, the digits reported during the recording count.
    #[cfg(target_os = "windows")]
    fn open_gap_report(
        &mut self,
        gaps: Option<&[process_capture::Gap]>,
        silences: &[process_capture::Gap],
        trim: Option<u64>,
    ) {
        let take = &self.slot.take;
        let track = self
            .slot
            .automatic_recording
            .as_ref()
            .map(automatic_recording::Run::track);
        let track_id = track.map(|track| track.id.clone());
        self.gap_log.open(gap_log::Report {
            title: track.map_or_else(|| take.title.clone(), |track| track.title.clone()),
            repeat: track_id
                .as_ref()
                .is_some_and(|id| self.gap_retries.contains_key(id)),
            track_id,
            places: in_music(gaps.unwrap_or_else(|| take.levels.gaps()), trim)
                .into_iter()
                .map(|gap| gap_log::Place {
                    gap,
                    found_in_content: silences.contains(&gap),
                })
                .collect(),
            complete: gaps.is_some(),
            trimmed: Some(trim.unwrap_or(0)),
            outcome: gap_log::Outcome::Open,
        });
    }

    /// First frame with signal in the recording; enters it in the log and provides the
    /// number of frames in front of it, if there are any.
    #[cfg(target_os = "windows")]
    fn leading_silence(
        path: &std::path::Path,
        report: &mut recording_report::Report,
    ) -> Option<u64> {
        match wav_trim::first_signal_frame(path) {
            Ok(Some(frame)) => {
                report.first_signal_frame = Some(frame);
                app_log::debug(
                    app_log::Area::Output,
                    format!("Erstes Signal der Aufnahme bei Frame {frame}"),
                );
                (frame > 0).then_some(frame)
            }
            Ok(None) => {
                app_log::info(
                    app_log::Area::Output,
                    "Die Aufnahme enthält kein Signal; es wird nichts entfernt",
                );
                None
            }
            Err(error) => {
                app_log::info(
                    app_log::Area::Output,
                    format!("Erstes Signal nicht ermittelt, es wird nichts entfernt: {error}"),
                );
                None
            }
        }
    }

    /// log basis from the track observation, which belongs to the recording with the
    /// beginning `started` (QPC, 100 ns).
    #[cfg(target_os = "windows")]
    fn capture_report(&self, started: Option<u64>) -> recording_report::Report {
        let mut report = recording_report::Report::default();
        if let Some(run) = &self.slot.automatic_recording {
            report.track_id = Some(run.track().id.clone());
            report.title = Some(run.track().title.clone());
        }
        // The web player often starts the next track before the result of the recording is
        // there (measured on 11-12-2026: 82 ms before). In automatic running, therefore,
        // only the observation of the recorded track counts.
        let observation = [
            &self.slot.track_boundary,
            &self.slot.previous_track_boundary,
        ]
        .into_iter()
        .flatten()
        .find(|observation| {
            started.is_some()
                && observation.capture_started == started
                && report
                    .track_id
                    .as_ref()
                    .is_none_or(|id| *id == observation.track.id)
        });
        let Some(observation) = observation else {
            return report;
        };
        if report.track_id.is_none() {
            report.track_id = Some(observation.track.id.clone());
            report.title = Some(observation.track.title.clone());
        }
        report.duration = Some(observation.duration);
        report.start = Some(recording_report::Mark {
            position: observation.start,
            received_frame: observation.start_received_frame,
        });
        report.end = observation.end.map(|position| recording_report::Mark {
            position,
            received_frame: observation.end_received_frame,
        });
        report.media_origin = observation.media_origin.and_then(|origin| {
            Some(recording_report::MediaOriginFrames {
                earliest: received_frame(started, Some(origin.earliest))?,
                latest: received_frame(started, Some(origin.latest))?,
                samples: origin.samples,
            })
        });
        if observation.interrupted {
            report.interruption = Some(format!(
                "{}{}",
                observation
                    .interruption_reason
                    .map_or_else(|| "ohne Grund".to_owned(), |reason| format!("{reason:?}")),
                observation
                    .interruption_trigger
                    .as_ref()
                    .map(|trigger| format!(", Ereignis {}", trigger.event))
                    .unwrap_or_default()
            ));
        }
        report
    }

    /// Saves a recording log in the app’s data folder.
    #[cfg(target_os = "windows")]
    fn save_report(mut report: recording_report::Report) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
        report.written_utc = now.map_or_else(
            || "unbekannt".to_owned(),
            |ms| {
                let (year, month, day, hour, minute, second, _) = app_log::utc_parts(ms);
                format!("{day:02}-{month:02}-{year:04} {hour:02}:{minute:02}:{second:02} UTC")
            },
        );
        let name = report
            .output
            .as_deref()
            .and_then(std::path::Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
            .or_else(|| report.title.clone())
            .unwrap_or_else(|| "Aufnahme".to_owned());
        let saved = output_folder::app_data_dir().and_then(|folder| {
            recording_report::save(&folder.join("Aufnahmeprotokolle"), &name, &report)
        });
        match saved {
            Ok(path) => app_log::info(
                app_log::Area::Output,
                format!("Aufnahmeprotokoll gespeichert: {}", path.display()),
            ),
            Err(error) => app_log::info(
                app_log::Area::Output,
                format!("Aufnahmeprotokoll nicht gespeichert: {error}"),
            ),
        }
    }

    #[cfg(target_os = "windows")]
    #[expect(
        clippy::too_many_lines,
        reason = "Ein Ablauf in fester Reihenfolge; eine Aufteilung nur nach Zeilenzahl trennt zusammengehörende Zustandswechsel"
    )]
    fn poll_recording(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;

        self.poll_last_take();
        self.follow_take();
        if let Some(recording) = &self.slot.process_recording {
            loop {
                match recording.try_event() {
                    Ok(process_loopback::Event::Started(started)) => {
                        app_log::info(app_log::Area::Recording, "Webplayer-Aufnahme läuft");
                        self.recording_warning = None;
                        app_log::debug(
                            app_log::Area::Recording,
                            format!("Aufnahmebeginn QPC {started} (100 ns)"),
                        );
                        self.slot.process_recording_started = Some(started);
                        self.slot.live_gaps = None;
                        self.slot.take = take::Take::default();
                        if let Some(run) = &mut self.slot.automatic_recording {
                            run.capture_started(std::time::Instant::now());
                        }
                        if !self.slot.recording_stopping {
                            self.slot.recording_status =
                                tr!("Webplayer-Aufnahme läuft.", "Web player recording running.")
                                    .into();
                        }
                    }
                    Ok(process_loopback::Event::Gap(gap)) => {
                        self.slot.take.levels.add_gap(gap);
                        Self::note_live_gap(
                            &mut self.slot.live_gaps,
                            self.slot.automatic_recording.as_ref(),
                            self.slot.track_boundary.as_ref(),
                            gap,
                        );
                    }
                    Ok(process_loopback::Event::Levels(levels)) => {
                        self.slot.take.levels.add(levels, std::time::Instant::now());
                    }
                    Ok(process_loopback::Event::Finished(result)) => {
                        let result = *result;
                        self.slot.live_gaps = None;
                        match &result {
                            Ok(result) => {
                                app_log::info(
                                    app_log::Area::Recording,
                                    format!(
                                        "Webplayer-Aufnahme beendet und geprüft: {} Frames, noch unter {}",
                                        result.summary.frames,
                                        result.summary.info.path.display()
                                    ),
                                );
                                if let Some(warning) = &result.warning {
                                    app_log::info(app_log::Area::Recording, warning);
                                }
                            }
                            Err(error) => app_log::info(
                                app_log::Area::Recording,
                                trf!(
                                    "Webplayer-Aufnahme fehlgeschlagen: {error}",
                                    "Web player recording failed: {error}"
                                ),
                            ),
                        }
                        let interrupted_automatic =
                            self.slot.automatic_recording.as_ref().is_some_and(|run| {
                                run.phase() != automatic_recording::Phase::Stopping
                                    || result.is_err()
                            });
                        self.slot.process_recording = None;
                        // A track whose end is not confirmed is incomplete and will not be
                        // spent.
                        let result = match result {
                            Ok(capture) if interrupted_automatic => {
                                let message = process_loopback::rejected(
                                    tr!("Automatische Aufnahme vor dem bestätigten Titelende beendet", "Automatic recording ended before the confirmed end of the track"),
                                    capture.wav,
                                );
                                app_log::info(app_log::Area::Recording, &message);
                                Err(message)
                            }
                            other => other,
                        };
                        if interrupted_automatic {
                            self.abort_automatic_recording(tr!(
                                "Aufnahme wurde vorzeitig beendet",
                                "Recording ended early"
                            ));
                        }
                        let started = self.slot.process_recording_started.take();
                        let result = result.map_err(|error| {
                            trf!(
                                "Webplayer-Aufnahme fehlgeschlagen: {error}",
                                "Web player recording failed: {error}"
                            )
                        });
                        self.finish_process_capture(ctx, result, started);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.abort_automatic_recording(tr!(
                            "Aufnahmearbeiter unerwartet beendet",
                            "Recording worker ended unexpectedly"
                        ));
                        self.slot.take.break_off(tr!(
                            "Aufnahmearbeiter unerwartet beendet",
                            "Recording worker ended unexpectedly"
                        ));
                        self.slot.process_recording = None;
                        self.slot.process_recording_started = None;
                        self.slot.process_diagnostic = false;
                        self.slot.process_aborted = false;
                        let path = self.slot.output_target.take();
                        self.slot.recording_format = None;
                        self.slot.recording_stopping = false;
                        self.slot.recording_status = trf!(
                            "Webplayer-Aufnahmearbeiter unerwartet beendet; eine Teildatei (.part) kann verbleiben{}.", "Web player recording worker ended unexpectedly; a partial file (.part) may remain{}.",
                            path.map(|path| trf!(" neben {}", " next to {}", path.display())).unwrap_or_default()
                        );
                        app_log::info(app_log::Area::Recording, &self.slot.recording_status);
                        let status = self.slot.recording_status.clone();
                        self.show_recording_failure(&status);
                        break;
                    }
                }
            }
        }
        if let Some(conversion) = &self.slot.conversion {
            match conversion.try_recv() {
                Ok(result) => {
                    self.slot.conversion = None;
                    let result = result.map(|done| {
                        if let Some(report) = &mut self.slot.pending_report {
                            report.trimmed_frames = done.trimmed;
                        }
                        if let Some(note) = &done.note {
                            self.add_conversion_warning(note);
                        }
                        if let Some(outcome) = done.repair {
                            self.note_repair(outcome);
                        }
                        done.summary
                    });
                    self.finish_recording(result);
                }
                Err(TryRecvError::Disconnected) => {
                    self.slot.conversion = None;
                    self.finish_recording(Err(tr!(
                        "Ausgabe-Arbeiter unerwartet beendet; die Aufnahme wurde verworfen.",
                        "Output worker ended unexpectedly; the recording was discarded."
                    )
                    .into()));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.slot.process_recording.is_some() || self.slot.conversion.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    #[cfg(target_os = "windows")]
    fn prepare_recording_environment(&mut self, ctx: &egui::Context) -> bool {
        if self.slot.recording_profile.is_none() {
            match output_folder::app_data_dir()
                .and_then(|base| recording_profile::RecordingProfile::acquire(&base))
            {
                Ok(profile) => {
                    self.slot.recording_profile = Some(profile);
                    app_log::debug(app_log::Area::Webplayer, "Webplayer-Profil gesperrt");
                }
                Err(error) => {
                    let message = trf!(
                        "Webplayer-Profil konnte nicht geöffnet werden: {error}",
                        "Web player profile could not be opened: {error}"
                    );
                    app_log::info(app_log::Area::Webplayer, &message);
                    self.slot.webview_error = Some(message);
                    return false;
                }
            }
        }
        if self.slot.recording_environment.is_some() {
            return true;
        }
        if self.slot.pending_recording_environment.is_none() {
            let started = std::time::Instant::now();
            let Some(profile) = &self.slot.recording_profile else {
                let message = tr!(
                    "Webplayer-Profil ist nicht verfügbar.",
                    "Web player profile is not available."
                )
                .to_owned();
                app_log::info(app_log::Area::Webplayer, &message);
                self.slot.webview_error = Some(message);
                return false;
            };
            match exclusive_webview::PendingEnvironment::start(profile.path(), ctx.clone(), started)
            {
                Ok(pending) => {
                    self.slot.pending_recording_environment = Some((pending, started));
                    app_log::debug(
                        app_log::Area::Webplayer,
                        "Exklusive WebView2-Umgebung angefordert",
                    );
                }
                Err(error) => {
                    let message = trf!(
                        "Webplayer-Profil konnte nicht geöffnet werden: {error}",
                        "Web player profile could not be opened: {error}"
                    );
                    app_log::info(app_log::Area::Webplayer, &message);
                    self.slot.webview_error = Some(message);
                    ctx.request_repaint();
                    return false;
                }
            }
        }
        let Some((pending, started)) = &self.slot.pending_recording_environment else {
            return false;
        };
        match pending.poll(started.elapsed()) {
            Ok(Some(environment)) => {
                self.slot.pending_recording_environment = None;
                self.slot.recording_environment = Some(environment);
                app_log::debug(
                    app_log::Area::Webplayer,
                    "Exklusive WebView2-Umgebung bereit; Controller wird erstellt",
                );
                true
            }
            Ok(None) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                false
            }
            Err(error) => {
                self.slot.pending_recording_environment = None;
                let message = trf!(
                    "Webplayer-Profil konnte nicht geöffnet werden: {error}",
                    "Web player profile could not be opened: {error}"
                );
                app_log::info(app_log::Area::Webplayer, &message);
                self.slot.webview_error = Some(message);
                ctx.request_repaint();
                false
            }
        }
    }

    /// True, if the view is missing and needed for browsing.
    #[cfg(target_os = "windows")]
    fn browse_wanted(&self) -> bool {
        self.browse.is_none()
            && self.browse_error.is_none()
            && self.automatic_active()
            && self.music_shown()
    }

    /// Opens, shows and closes the view to browse. If it fails, the blocked web player
    /// remains to be seen.
    #[cfg(target_os = "windows")]
    fn update_browse_view(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !self.automatic_active() && self.page != Page::Music {
            self.close_browse_view();
        }
        let Some(rect) = self.slot.webview_rect.filter(egui::Rect::is_positive) else {
            return;
        };
        let bounds = webview_bounds(rect, ctx.pixels_per_point(), false);
        if self.browse_wanted() && self.slot.webview.is_some() {
            let (Some(context), Some(environment)) = (
                self.slot.webview_context.as_mut(),
                &self.slot.recording_environment,
            ) else {
                return;
            };
            match browse_view::open(
                frame,
                context,
                environment,
                &self.browse_address,
                bounds,
                self.slot.track_sender.clone(),
                ctx.clone(),
            ) {
                Ok(view) => self.browse = Some(view),
                Err(error) => {
                    app_log::info(
                        app_log::Area::Webplayer,
                        format!("Ansicht zum Stöbern nicht geöffnet: {error}"),
                    );
                    self.browse_error = Some(error);
                }
            }
        }
        // Unlike the web player, this view plays nothing and may be hidden.
        let shown = self.music_shown();
        if let Some(view) = &self.browse {
            if let Err(error) = view
                .set_bounds(bounds)
                .and_then(|()| view.set_visible(shown))
            {
                let error = error.to_string();
                app_log::info(
                    app_log::Area::Webplayer,
                    format!("Ansicht zum Stöbern nicht nutzbar: {error}"),
                );
                self.browse_error = Some(error);
                self.close_browse_view();
            }
        }
    }

    #[cfg(target_os = "windows")]
    #[expect(
        clippy::too_many_lines,
        reason = "Ein Ablauf in fester Reihenfolge; eine Aufteilung nur nach Zeilenzahl trennt zusammengehörende Zustandswechsel"
    )]
    fn update_webview(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use wry::WebViewBuilderExtWindows;

        // Web views not shown are parked instead of hidden: same size, outside the client
        // area, `IsVisible` remains on. Measured: A media element in a hidden WebView2
        // (`IsVisible = false`) does not start after a navigation on a new document; parked
        // it starts, even in the minimized window.
        let parked = !self.slot_shown();
        if self.screenshot_path.is_some() || self.slot.webview_error.is_some() {
            return;
        }

        let result = {
            if let Some(rect) = self.slot.webview_rect.filter(egui::Rect::is_positive) {
                let bounds = webview_bounds(rect, ctx.pixels_per_point(), parked);
                if self.slot.parked != Some(parked) {
                    self.slot.parked = Some(parked);
                    app_log::debug(
                        app_log::Area::Webplayer,
                        format!(
                            "Webansicht {}",
                            if parked { "geparkt" } else { "angezeigt" }
                        ),
                    );
                    if parked {
                        self.return_keyboard_focus();
                    }
                }
                if let Some(webview) = &self.slot.webview {
                    webview
                        .set_bounds(bounds)
                        .and_then(|()| webview.set_visible(true))
                } else {
                    if !self.prepare_recording_environment(ctx) {
                        return;
                    }
                    if self.slot.webview_context.is_none() {
                        let Some(profile) = &self.slot.recording_profile else {
                            let message = tr!(
                                "Webplayer-Profil ist nicht verfügbar.",
                                "Web player profile is not available."
                            )
                            .to_owned();
                            app_log::info(app_log::Area::Webplayer, &message);
                            self.slot.webview_error = Some(message);
                            return;
                        };
                        self.slot.webview_context =
                            Some(wry::WebContext::new(Some(profile.path().to_path_buf())));
                    }

                    let Some(context) = self.slot.webview_context.as_mut() else {
                        self.slot.webview_error = Some(
                            tr!(
                                "Webplayer-Profil ist nicht verfügbar.",
                                "Web player profile is not available."
                            )
                            .into(),
                        );
                        ctx.request_repaint();
                        return;
                    };
                    let sender = self.slot.track_sender.clone();
                    let navigation_sender = self.slot.track_sender.clone();
                    let repaint = ctx.clone();
                    let navigation_repaint = ctx.clone();
                    app_log::info(app_log::Area::Webplayer, "Webansicht wird erzeugt");
                    let Some(environment) = &self.slot.recording_environment else {
                        let message = tr!(
                            "Exklusive Webplayer-Umgebung ist nicht verfügbar.",
                            "Exclusive web player environment is not available."
                        )
                        .to_owned();
                        app_log::info(app_log::Area::Webplayer, &message);
                        self.slot.webview_error = Some(message);
                        return;
                    };
                    wry::WebViewBuilder::new_with_web_context(context)
                        .with_environment(environment.clone())
                        .with_url(browse_view::HOME)
                        .with_bounds(bounds)
                        .with_navigation_handler(move |_| {
                            // The address remains outside, it can contain parameters.
                            app_log::debug(app_log::Area::Webplayer, "Seitennavigation");
                            let title_reset =
                                navigation_sender.send(Ok(tracks::Message::NowPlaying {
                                    title: None,
                                    artist: None,
                                    album: None,
                                    artwork: None,
                                }));
                            let playback_reset = navigation_sender
                                .send(Ok(tracks::Message::Playback { state: None }));
                            let track_reset = navigation_sender
                                .send(Ok(tracks::Message::CurrentTrack { track: None }));
                            if title_reset.is_ok() || playback_reset.is_ok() || track_reset.is_ok()
                            {
                                navigation_repaint.request_repaint();
                            }
                            true
                        })
                        .with_initialization_script(i18n::webplayer_script())
                        .with_initialization_script(include_str!("webplayer_tracks.js"))
                        .with_ipc_handler(move |request| {
                            if !tracks::from_webplayer(
                                request.uri().scheme_str(),
                                request.uri().host(),
                            ) {
                                app_log::debug(
                                    app_log::Area::Webplayer,
                                    "Nachricht von fremder Herkunft verworfen",
                                );
                                return;
                            }
                            let mut message = tracks::parse(request.body());
                            if let Ok(
                                tracks::Message::TrackBoundary { received_at, .. }
                                | tracks::Message::MediaPosition { received_at, .. },
                            ) = &mut message
                            {
                                *received_at = Some(process_capture::clock_now());
                            }
                            if sender.send(message).is_ok() {
                                repaint.request_repaint();
                            }
                        })
                        .build_as_child(frame)
                        .map(|webview| self.slot.webview = Some(webview))
                }
            } else {
                Ok(())
            }
        };

        if let Err(error) = result {
            self.slot.webview = None;
            let message = trf!(
                "Webplayer konnte nicht gestartet werden: {error}. WebView2 Runtime prüfen.",
                "Web player could not be started: {error}. Check the WebView2 Runtime."
            );
            app_log::info(app_log::Area::Webplayer, &message);
            self.slot.webview_error = Some(message);
            ctx.request_repaint();
        }
        if self.slot.recognition_needs_sync {
            if let Some(webview) = &self.slot.webview {
                // The language goes along so that a reloaded page uses the current one.
                let script = format!(
                    "{} if (window.__audioLibrarySetRecognition) window.__audioLibrarySetRecognition({});",
                    i18n::webplayer_script(),
                    self.recognition_enabled
                );
                match webview.evaluate_script(&script) {
                    Ok(()) => {
                        self.slot.recognition_needs_sync = false;
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!(
                                "Erkennung an die Seite übergeben: {}",
                                if self.recognition_enabled {
                                    "an"
                                } else {
                                    "aus"
                                }
                            ),
                        );
                    }
                    Err(error) => {
                        self.slot.recognition_needs_sync = false;
                        self.track_status = trf!(
                            "Erkennung konnte nicht umgeschaltet werden: {error}",
                            "Recognition could not be switched: {error}"
                        );
                        app_log::info(app_log::Area::Recognition, &self.track_status);
                    }
                }
            }
        }
        if let Some((locked, script)) = self.page_lock_change() {
            if let Some(webview) = &self.slot.webview {
                // Treat the state as sent even on failure to avoid retrying every frame.
                self.slot.page_lock_sent = Some(locked);
                match webview.evaluate_script(&script) {
                    Ok(()) => app_log::debug(
                        app_log::Area::Webplayer,
                        if locked {
                            "Bedienung des Webplayers für die Aufnahme gesperrt"
                        } else {
                            "Bedienung des Webplayers wieder frei"
                        },
                    ),
                    Err(error) => app_log::info(
                        app_log::Area::Webplayer,
                        format!("Sperre des Webplayers nicht umgeschaltet: {error}"),
                    ),
                }
            }
        }
    }

    /// Lock the page during automatic recording. Return the new state and script if the page
    /// needs an update.
    #[cfg(target_os = "windows")]
    fn page_lock_change(&self) -> Option<(bool, String)> {
        let locked = self.slot.automatic_recording.is_some();
        (self.slot.page_lock_sent != Some(locked)).then(|| {
            (
                locked,
                format!(
                    "if (window.__audioLibrarySetLocked) window.__audioLibrarySetLocked({locked});"
                ),
            )
        })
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

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(SETTINGS_WIDTH);
                settings_card(
                    ui,
                    tr!("Sprache", "Language"),
                    tr!(
                        "Sprache der Oberfläche und der Namen neuer Dateien.",
                        "Language of the interface and of the names of new files."
                    ),
                    |ui| self.render_language(ui),
                );
                #[cfg(target_os = "windows")]
                {
                    settings_card(
                        ui,
                        tr!("Ausgabe", "Output"),
                        tr!(
                            "Format und Ablage der Aufnahmen.",
                            "Format and location of recordings."
                        ),
                        |ui| {
                            self.render_output_format(ui);
                            self.render_output_folder(ui);
                            self.render_output_subfolders(ui);
                        },
                    );
                    settings_card(
                        ui,
                        tr!("Protokoll", "Log"),
                        tr!(
                            "Protokolldateien für die Fehlersuche.",
                            "Log files for troubleshooting."
                        ),
                        |ui| self.render_log_folder(ui),
                    );
                    settings_card(
                        ui,
                        tr!("Manuelle Aufnahme", "Manual recording"),
                        tr!(
                            "Aufnahme ohne Aufgabenliste; Start und Ende von Hand.",
                            "Recording without task list; start and end by hand."
                        ),
                        |ui| self.render_recording(ui),
                    );
                }
                #[cfg(not(target_os = "windows"))]
                ui.label(tr!(
                    "Die Auswahl des Ausgabeordners ist nur unter Windows verfügbar.",
                    "Choosing the output folder is only available on Windows."
                ));
            });
    }

    /// Choice of the interface language; takes effect with the next frame and is saved.
    fn render_language(&mut self, ui: &mut egui::Ui) {
        settings_row(ui, tr!("Sprache", "Language"), |ui| {
            let current = i18n::current();
            let mut selected = current;
            egui::ComboBox::from_id_salt("language")
                .width(160.0)
                .selected_text(current.native_name())
                .show_ui(ui, |ui| {
                    for language in i18n::Language::ALL {
                        ui.selectable_value(&mut selected, language, language.native_name());
                    }
                });
            if selected != current {
                // Relabels the controls the web player script shows.
                #[cfg(target_os = "windows")]
                {
                    self.slot.recognition_needs_sync = true;
                }
                self.language_error = i18n::set(selected).err().map(|error| {
                    let message = trf!(
                        "Sprache gilt nur bis zum Beenden; Einstellung nicht gespeichert: {error}",
                        "Language applies until the app is closed; setting not saved: {error}"
                    );
                    app_log::info(app_log::Area::App, &message);
                    message
                });
            }
            if let Some(error) = &self.language_error {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
        });
    }

    /// Own operating system window so that the log remains visible next to the embedded web
    /// view; an egui window would lie behind it.
    fn render_log_window(&mut self, ctx: &egui::Context) {
        let book = &mut self.logbook;
        let level = |pinned| {
            if pinned {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }
        };
        let close = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("protokoll"),
            egui::ViewportBuilder::default()
                .with_title(tr!("Protokoll", "Log"))
                .with_inner_size([980.0, 560.0])
                .with_min_inner_size([320.0, 180.0])
                .with_decorations(false)
                .with_window_level(level(book.pinned)),
            |ui, class| {
                if class != egui::ViewportClass::EmbeddedWindow {
                    Self::render_log_title_bar(ui, &mut book.pinned, level);
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::default()
                            .fill(BACKGROUND)
                            .inner_margin(egui::Margin::same(12)),
                    )
                    .show(ui, |ui| Self::render_log(ui, book));
                if class != egui::ViewportClass::EmbeddedWindow
                    && ui.input(|input| input.viewport().maximized != Some(true))
                {
                    Self::render_log_resize_border(ui);
                }
                ui.ctx().input(|input| input.viewport().close_requested())
            },
        );
        if close {
            self.logbook.open = false;
            app_log::debug(app_log::Area::App, "Protokollfenster geschlossen");
        }
    }

    fn render_log_resize_border(ui: &egui::Ui) {
        use egui::viewport::ResizeDirection::{
            East, North, NorthEast, NorthWest, South, SouthEast, SouthWest, West,
        };
        use egui::CursorIcon::{ResizeHorizontal, ResizeNeSw, ResizeNwSe, ResizeVertical};

        let rect = ui.ctx().viewport_rect();
        let border = 6.0;
        let [left, right, top, bottom] = [rect.left(), rect.right(), rect.top(), rect.bottom()];
        let (inner_left, inner_right) = (left + border, right - border);
        let (inner_top, inner_bottom) = (top + border, bottom - border);
        let regions = [
            ([left, top], [inner_left, inner_top], NorthWest, ResizeNwSe),
            (
                [inner_left, top],
                [inner_right, inner_top],
                North,
                ResizeVertical,
            ),
            (
                [inner_right, top],
                [right, inner_top],
                NorthEast,
                ResizeNeSw,
            ),
            (
                [left, inner_top],
                [inner_left, inner_bottom],
                West,
                ResizeHorizontal,
            ),
            (
                [inner_right, inner_top],
                [right, inner_bottom],
                East,
                ResizeHorizontal,
            ),
            (
                [left, inner_bottom],
                [inner_left, bottom],
                SouthWest,
                ResizeNeSw,
            ),
            (
                [inner_left, inner_bottom],
                [inner_right, bottom],
                South,
                ResizeVertical,
            ),
            (
                [inner_right, inner_bottom],
                [right, bottom],
                SouthEast,
                ResizeNwSe,
            ),
        ];
        for (index, (min, max, direction, cursor)) in regions.into_iter().enumerate() {
            let edge = ui.interact(
                egui::Rect::from_min_max(min.into(), max.into()),
                ui.scope_id().with(("log_resize", index)),
                egui::Sense::drag(),
            );
            if edge
                .on_hover_cursor(cursor)
                .drag_started_by(egui::PointerButton::Primary)
            {
                // egui-winit passes on BeginResize to Window::drag_resize_window.
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
                app_log::debug(
                    app_log::Area::App,
                    "Protokollfenster: Größenänderung gestartet",
                );
            }
        }
    }

    fn render_log_title_bar(
        ui: &mut egui::Ui,
        pinned: &mut bool,
        level: impl Fn(bool) -> egui::WindowLevel,
    ) {
        egui::Panel::top("log_title_bar")
            .exact_size(32.0)
            .frame(egui::Frame::default().fill(SIDEBAR))
            .show(ui, |ui| {
                let maximized = ui.input(|input| input.viewport().maximized.unwrap_or(false));
                let ctx = ui.ctx().clone();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let send = |command| ctx.send_viewport_cmd(command);
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // Glyphs: Microsoft Learn, Segoe Fluent Icons, Chrome section.
                    if Self::log_caption_button(
                        ui,
                        "\u{e8bb}",
                        "×",
                        tr!("Schließen", "Close"),
                        None,
                        true,
                    )
                    .clicked()
                    {
                        send(egui::ViewportCommand::Close);
                    }
                    let (symbol, fallback, hint) = if maximized {
                        ("\u{e923}", "❐", tr!("Wiederherstellen", "Restore"))
                    } else {
                        ("\u{e922}", "□", tr!("Maximieren", "Maximise"))
                    };
                    if Self::log_caption_button(ui, symbol, fallback, hint, None, false).clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    }
                    if Self::log_caption_button(
                        ui,
                        "\u{e921}",
                        "−",
                        tr!("Minimieren", "Minimise"),
                        None,
                        false,
                    )
                    .clicked()
                    {
                        send(egui::ViewportCommand::Minimized(true));
                    }
                    let hint = if *pinned {
                        tr!("Anheften lösen", "Unpin")
                    } else {
                        tr!("Immer im Vordergrund", "Always on top")
                    };
                    let symbol = if *pinned { "\u{e77a}" } else { "\u{e718}" };
                    if Self::log_caption_button(ui, symbol, "•", hint, Some(*pinned), false)
                        .clicked()
                    {
                        *pinned = !*pinned;
                        send(egui::ViewportCommand::WindowLevel(level(*pinned)));
                    }
                    let title =
                        ui.allocate_response(ui.available_size(), egui::Sense::click_and_drag());
                    ui.painter().text(
                        title.rect.left_center() + egui::vec2(12.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        tr!("Protokoll", "Log"),
                        egui::TextStyle::Body.resolve(ui.style()),
                        ui.visuals().text_color(),
                    );
                    if title.double_clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    } else if title.drag_started_by(egui::PointerButton::Primary) {
                        send(egui::ViewportCommand::StartDrag);
                    }
                });
            });
    }

    fn log_caption_button(
        ui: &mut egui::Ui,
        symbol: &str,
        fallback: &str,
        label: &str,
        selected: Option<bool>,
        close: bool,
    ) -> egui::Response {
        let response = ui.allocate_response(egui::vec2(46.0, 32.0), egui::Sense::click());
        response.widget_info(|| match selected {
            Some(value) => egui::WidgetInfo::selected(egui::Role::CheckBox, true, value, label),
            None => egui::WidgetInfo::labeled(egui::Role::Button, true, label),
        });
        if response.hovered() || response.has_focus() {
            let fill = if close {
                egui::Color32::from_rgb(196, 43, 28)
            } else {
                SURFACE
            };
            ui.painter().rect_filled(response.rect, 0, fill);
        }
        let system_icons = ui.data(|data| data.get_temp::<bool>(egui::Id::unique(CAPTION_ICONS)));
        let (text, font) = if system_icons == Some(true) {
            (
                symbol,
                egui::FontId::new(10.0, egui::FontFamily::Name(CAPTION_ICONS.into())),
            )
        } else {
            (fallback, egui::FontId::proportional(14.0))
        };
        let color = if selected == Some(true) {
            ACCENT
        } else {
            ui.visuals().text_color()
        };
        ui.painter().text(
            response.rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            font,
            color,
        );
        response.on_hover_text(label)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Baut eine zusammenhängende egui-Ansicht von oben nach unten; Teilfunktionen müssten nur Zustand durchreichen"
    )]
    fn render_log(ui: &mut egui::Ui, book: &mut app_log::Logbook) {
        // Read before the ScrollArea: it consumes the mouse wheel movement.
        let (now, operated) = ui.input(|input| {
            (
                input.time,
                input.pointer.any_down() || input.smooth_scroll_delta() != egui::Vec2::ZERO,
            )
        });
        if let Some(paused_at) = book.follow_paused_at {
            let paused_at = if operated { now } else { paused_at };
            let idle = now - paused_at;
            if idle >= LOG_FOLLOW_RESUME_SECS {
                book.follow = true;
                book.follow_paused_at = None;
                app_log::debug(
                    app_log::Area::App,
                    "Protokoll: Mitlaufen nach 10 s ohne Bedienung wieder eingeschaltet",
                );
            } else {
                book.follow_paused_at = Some(paused_at);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        LOG_FOLLOW_RESUME_SECS - idle,
                    ));
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut book.show_info, "INFO");
            ui.checkbox(&mut book.show_debug, "DEBUG");
            ui.add_space(8.0);
            egui::ComboBox::from_id_salt("log_area")
                .selected_text(
                    book.area
                        .map_or(tr!("Alle Bereiche", "All areas"), app_log::Area::label),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut book.area, None, tr!("Alle Bereiche", "All areas"));
                    for area in app_log::Area::ALL {
                        ui.selectable_value(&mut book.area, Some(area), area.label());
                    }
                });
            ui.add_space(8.0);
            if ui
                .checkbox(&mut book.follow, tr!("Mitlaufen", "Follow"))
                .changed()
            {
                // Hand switched: no return after the waiting period has expired.
                book.follow_paused_at = None;
            }
            if ui
                .button(tr!("Kopieren", "Copy"))
                .on_hover_text(tr!(
                    "Kopiert die angezeigten Meldungen in die Zwischenablage.",
                    "Copies the shown messages to the clipboard."
                ))
                .clicked()
            {
                ui.ctx().copy_text(book.visible_text(app_log::local_clock));
            }
            if ui.button("Leeren").clicked() {
                book.clear();
            }
            ui.label(
                egui::RichText::new(format!(
                    "{} von {} Meldungen",
                    book.visible().count(),
                    book.len()
                ))
                .color(MUTED),
            );
        });
        ui.separator();
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let mut layout = egui::text::LayoutJob::default();
        for entry in book.visible() {
            let color = log_color(entry.level);
            if !layout.text.is_empty() {
                layout.append("\n", 0.0, egui::TextFormat::simple(font.clone(), color));
            }
            layout.append(
                &app_log::line(entry, app_log::local_clock),
                0.0,
                egui::TextFormat::simple(font.clone(), color),
            );
        }
        // Long messages change at the window width; therefore, it is only scrolled
        // vertically.
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        // The latest message is at the top; running keeps the view there.
        if book.follow {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let scrolled = scroll.show(ui, |ui| {
            let id = ui.make_persistent_id("log_text");
            let layout_id = id.with("layout");
            let selection = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .filter(|range| !range.is_empty());
            let selecting = selection.is_some();
            // New messages are listed above. As long as text is marked, the selection must
            // point to the same text version.
            let layout = if selecting {
                ui.data_mut(|data| {
                    data.get_temp::<std::sync::Arc<egui::text::LayoutJob>>(layout_id)
                })
            } else {
                None
            }
            .unwrap_or_else(|| std::sync::Arc::new(layout));
            ui.data_mut(|data| data.insert_temp(layout_id, layout.clone()));
            let text = layout.text.as_str();
            let mut read_only = text;
            let mut layouter = |ui: &egui::Ui, _: &dyn egui::TextBuffer, wrap_width: f32| {
                let mut job = (*layout).clone();
                job.wrap.max_width = wrap_width;
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            let mut output = egui::TextEdit::multiline(&mut read_only)
                .id(id)
                .font(egui::TextStyle::Monospace)
                .frame(egui::Frame::NONE)
                .desired_rows(1)
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter)
                .show(ui);
            // egui 0.38 sets the selection to the pointer position
            // (`TextCursorState::pointer_interaction` checks `any_pressed`) at the press of
            // the mouse, i.e. also when pressing the right button. However, the right click
            // counts only when letting go, so the selection is restored here.
            let secondary_press =
                ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary));
            if let Some(range) = selection.filter(|_| secondary_press && output.response.hovered())
            {
                output.state.cursor.set_char_range(Some(range));
                output.state.clone().store(ui.ctx(), output.response.id);
                ui.ctx().request_repaint();
            }
            if let Some(range) = output
                .cursor_range
                .filter(|range| output.response.secondary_clicked() && !range.is_empty())
            {
                let copied = range.slice_str(text);
                ui.ctx().copy_text(copied.to_owned());
                app_log::info(
                    app_log::Area::App,
                    format!(
                        "Protokoll: Markierung per Rechtsklick kopiert ({} Zeichen).",
                        copied.chars().count()
                    ),
                );
                output.state.cursor.set_char_range(None);
                output.state.store(ui.ctx(), output.response.id);
                ui.ctx().request_repaint();
            }
        });
        // The fixed position is valid only at the beginning of the picture; the mouse wheel
        // and rolling beams move it only at the end of the ScrollArea (egui 0.38,
        // `Prepared::end`). Without switching off, the view in the next image jumps back to
        // the beginning.
        if book.follow && scrolled.state.clamped_offset().y > 0.5 {
            book.follow = false;
            book.follow_paused_at = Some(now);
            app_log::debug(
                app_log::Area::App,
                "Protokoll: Mitlaufen beim Blättern ausgeschaltet",
            );
        }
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
        .ok_or_else(|| "Screenshot-Dimensionen sind ungültig".to_owned())?;
        buffer.save(path).map_err(|error| error.to_string())
    }
}

impl eframe::App for AudioLibraryApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        #[cfg(target_os = "windows")]
        {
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
        #[cfg(target_os = "windows")]
        self.render_delete_dialog(ctx);
        #[cfg(target_os = "windows")]
        self.render_cancel_dialog(ctx);
        #[cfg(target_os = "windows")]
        self.render_close_dialog(ctx);
        #[cfg(target_os = "windows")]
        self.render_power_dialog(ctx);
        #[cfg(target_os = "windows")]
        self.update_browse_view(ctx, frame);
        self.update_webview(ctx, frame);
        #[cfg(target_os = "windows")]
        self.update_details_view(ctx, frame);

        // Every new message requests a redrawing via `app_log::connect`, even if it comes
        // from a different thread.
        self.logbook.pull();
        if self.logbook.open {
            self.render_log_window(ctx);
        }

        // The picture also shows the last stored recording.
        #[cfg(target_os = "windows")]
        let ready = self.last_take.is_none();
        #[cfg(not(target_os = "windows"))]
        let ready = true;
        if self.screenshot_path.is_some() && ready && !self.screenshot_requested {
            self.screenshot_requested = true;
            if let Some(path) = self.screenshot_path.clone() {
                let callback_ctx = ctx.clone();
                ctx.request_screenshot(move |image| {
                    if let Err(error) = Self::save_screenshot(&path, &image) {
                        // The window closes immediately afterwards, the log in the memory is
                        // lost. If you call `--screenshot`, you can redirect the error
                        // output.
                        eprintln!("Screenshot konnte nicht gespeichert werden: {error}");
                    }
                    callback_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }
    }
}

/// Lock against a second instance. `None`, if one is already running; `Err` with reason, if
/// the lock could not be set up – then the app starts anyway.
#[cfg(target_os = "windows")]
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
    #[cfg(target_os = "windows")]
    let Some(instance) = claim_single_instance() else {
        single_instance::show_already_running();
        return Ok(());
    };
    #[cfg(target_os = "windows")]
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
                format!("openAudioLibrary v{} gestartet", app_version()),
            );
            let mut app = AudioLibraryApp::new(screenshot_path);
            if screenshot_settings {
                app.page = Page::Settings;
            }
            app.logbook.attach(log);
            #[cfg(target_os = "windows")]
            {
                app.apply_log_dir();
                app.load_last_take(&creation_context.egui_ctx);
                match &instance_note {
                    Ok(()) => app_log::debug(app_log::Area::App, "Einzelinstanz gesperrt"),
                    Err(reason) => app_log::info(
                        app_log::Area::App,
                        format!("Ohne Sperre gegen eine zweite Instanz gestartet: {reason}"),
                    ),
                }
                app.title_bar_error = set_window_title_bar(creation_context).err();
                if let Some(error) = &app.title_bar_error {
                    app_log::info(app_log::Area::App, format!("Titelleiste: {error}"));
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
#[cfg(target_os = "windows")]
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
#[cfg(target_os = "windows")]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Testsignale und Messwerte mit im Test festgelegten Wertebereichen; Hilfsfunktionen stehen bei ihrer Verwendung"
)]
mod ui_tests {
    use super::*;

    // Without renderers, the texture changes of a test image are never adopted; egui
    // requires that they be explicitly discarded.
    fn discard_output(mut output: egui::FullOutput) {
        output.textures_delta.clear();
    }

    #[test]
    fn track_progress_follows_only_the_observed_track() {
        let mut observation = TrackBoundaryObservation {
            track: tracks::Track {
                id: "A1".into(),
                title: "Titel".into(),
            },
            start: 0.02,
            end: None,
            duration: 200.0,
            interrupted: false,
            interruption_reason: None,
            interruption_trigger: None,
            capture_started: None,
            start_received_frame: None,
            end_received_frame: None,
            media_origin: None,
        };
        assert_eq!(track_progress(&observation, None), Some((0.02, 200.0)));
        let latest = ("A1".to_owned(), 50.0);
        assert_eq!(
            track_progress(&observation, Some(&latest)),
            Some((50.0, 200.0))
        );
        let other = ("B2".to_owned(), 150.0);
        assert_eq!(
            track_progress(&observation, Some(&other)),
            Some((0.02, 200.0))
        );
        let beyond = ("A1".to_owned(), 250.0);
        assert_eq!(
            track_progress(&observation, Some(&beyond)),
            Some((200.0, 200.0))
        );
        observation.end = Some(199.9);
        assert_eq!(
            track_progress(&observation, Some(&latest)),
            Some((199.9, 200.0))
        );
        observation.duration = f64::NAN;
        assert_eq!(track_progress(&observation, Some(&latest)), None);
        assert_eq!(clock(59.9), "0:59");
        assert_eq!(clock(259.0), "4:19");
        assert_eq!(clock(3_725.0), "1:02:05");
    }

    fn track(id: &str) -> tracks::Track {
        tracks::Track {
            id: id.into(),
            title: format!("Titel {id}"),
        }
    }

    /// App whose task status is in `dir`.
    fn test_app(dir: &std::path::Path) -> AudioLibraryApp {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.task_outputs.clear();
        app.task_outputs_path = Some(dir.join("task-outputs.json"));
        app.task_aborts.clear();
        app.task_aborts_path = Some(dir.join("task-aborts.json"));
        app
    }

    /// Run that just got the end of the track for `track`.
    fn finished_run(track: &tracks::Track) -> automatic_recording::Run {
        let mut run = automatic_recording::Run::new(vec![track.clone()]).unwrap();
        let now = std::time::Instant::now();
        run.capture_started(now);
        assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
        assert!(run.playback_started(track, now, 10.0));
        assert!(run.playback_ended(track));
        run
    }

    /// An image with lock check and query; `close` reports a click on the close cross.
    /// Deliver the window commands and the texts.
    fn close_frame(
        app: &mut AudioLibraryApp,
        ctx: &egui::Context,
        close: bool,
        events: Vec<egui::Event>,
    ) -> (Vec<egui::ViewportCommand>, Vec<String>) {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        if close {
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events
                .push(egui::ViewportEvent::Close);
        }
        let output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            app.guard_close(&ctx);
            app.render_close_dialog(&ctx);
        });
        let texts = shown_texts(&output);
        let commands = output
            .viewport_output
            .values()
            .flat_map(|viewport| viewport.commands.clone())
            .collect();
        discard_output(output);
        (commands, texts)
    }

    fn closes(commands: &[egui::ViewportCommand]) -> bool {
        commands.contains(&egui::ViewportCommand::Close)
    }

    fn cancels_close(commands: &[egui::ViewportCommand]) -> bool {
        commands.contains(&egui::ViewportCommand::CancelClose)
    }

    /// Keeps a FLAC worker open as long as the transmitter is alive.
    fn busy_conversion(
        app: &mut AudioLibraryApp,
    ) -> std::sync::mpsc::Sender<Result<OutputDone, String>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        app.slot.conversion = Some(receiver);
        sender
    }

    #[test]
    fn close_question_parks_the_webplayer() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.page = Page::Music;
        assert!(app.slot_shown());
        let _sender = busy_conversion(&mut app);
        let ctx = egui::Context::default();
        close_frame(&mut app, &ctx, true, Vec::new());
        assert!(app.close_prompt);
        // The web view lies as a separate window above the surface and would conceal the
        // query.
        assert!(!app.slot_shown());
        app.apply_close_choice(&ctx, CloseChoice::KeepRunning);
        assert!(app.slot_shown());
    }

    #[test]
    fn browse_view_is_wanted_only_on_the_music_page_of_a_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.page = Page::Music;
        assert!(!app.browse_wanted());
        app.automatic_session = true;
        assert!(app.browse_wanted());
        // Under dialogue and on other sides, no view emerges.
        app.selection_open = true;
        assert!(!app.browse_wanted());
        app.selection_open = false;
        app.page = Page::Tasks;
        assert!(!app.browse_wanted());
        // After an error, it remains in this run with the blocked web player.
        app.page = Page::Music;
        app.browse_error = Some("Testfehler".into());
        assert!(!app.browse_wanted());
        assert!(app.slot_shown());
    }

    #[test]
    fn closing_while_idle_is_not_held_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
        assert!(!cancels_close(&commands));
        assert!(!app.close_prompt);
    }

    #[test]
    fn closing_while_converting_asks_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let _sender = busy_conversion(&mut app);
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
        assert!(cancels_close(&commands));
        assert!(!closes(&commands));
        assert!(app.close_prompt);
        let (_, texts) = close_frame(&mut app, &ctx, false, Vec::new());
        for text in [
            "Konvertierung läuft",
            "Weiterlaufen lassen",
            "Beenden, sobald fertig",
            "Sofort beenden",
        ] {
            assert!(texts.iter().any(|shown| shown == text), "{text}: {texts:?}");
        }
    }

    #[test]
    fn keep_running_closes_the_question_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let _sender = busy_conversion(&mut app);
        let ctx = egui::Context::default();
        close_frame(&mut app, &ctx, true, Vec::new());
        app.apply_close_choice(&ctx, CloseChoice::KeepRunning);
        let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
        assert!(!app.close_prompt && !app.close_after_recording && !app.close_now);
        assert!(!closes(&commands));
        assert!(app.slot.conversion.is_some());
    }

    #[test]
    fn finish_first_closes_once_the_conversion_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let sender = busy_conversion(&mut app);
        let ctx = egui::Context::default();
        close_frame(&mut app, &ctx, true, Vec::new());
        app.apply_close_choice(&ctx, CloseChoice::AfterFinish);
        let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
        assert!(!closes(&commands));
        assert!(app.close_after_recording);
        // Another click on the cross shows the query again.
        let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
        assert!(cancels_close(&commands) && app.close_prompt);
        app.close_prompt = false;
        drop(sender);
        app.slot.conversion = None;
        let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
        assert!(closes(&commands));
        let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
        assert!(!cancels_close(&commands));
    }

    #[test]
    fn finish_first_ends_runs_that_do_not_record_yet() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        let ctx = egui::Context::default();
        let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
        assert!(cancels_close(&commands));
        app.apply_close_choice(&ctx, CloseChoice::AfterFinish);
        assert!(!app.automatic_session);
        assert!(app.slot.automatic_recording.is_none());
        let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
        assert!(closes(&commands));
    }

    #[test]
    fn close_now_is_not_held_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let _sender = busy_conversion(&mut app);
        let ctx = egui::Context::default();
        close_frame(&mut app, &ctx, true, Vec::new());
        app.apply_close_choice(&ctx, CloseChoice::Now);
        assert!(app.close_now && !app.close_prompt);
        let (commands, _) = close_frame(&mut app, &ctx, true, Vec::new());
        assert!(!cancels_close(&commands));
    }

    #[test]
    fn question_closes_the_app_when_work_ended_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let sender = busy_conversion(&mut app);
        let ctx = egui::Context::default();
        close_frame(&mut app, &ctx, true, Vec::new());
        drop(sender);
        app.slot.conversion = None;
        let (commands, _) = close_frame(&mut app, &ctx, false, Vec::new());
        assert!(closes(&commands));
        assert!(!app.close_prompt);
    }

    #[test]
    fn next_task_skips_recorded_running_and_aborted_titles() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
        app.task_outputs
            .insert("A".into(), dir.path().join("A.wav"));
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
        app.session_skipped.insert("C".into());
        assert_eq!(
            app.next_unclaimed_task().map(|track| track.id),
            Some("D".into())
        );
        app.session_skipped.insert("D".into());
        assert!(app.next_unclaimed_task().is_none());
    }

    #[test]
    fn group_recording_takes_only_open_titles_of_that_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
        app.task_playlists.clear();
        for id in ["A", "B"] {
            app.task_playlists.insert(id.into(), "Album X".into());
        }
        app.task_playlists.insert("D".into(), "Album Y".into());
        app.task_outputs
            .insert("A".into(), dir.path().join("A.flac"));
        let next = |app: &AudioLibraryApp| app.next_unclaimed_task().map(|track| track.id);
        app.session_group = Some(Some("Album X".into()));
        assert_eq!(next(&app), Some("B".into()));
        app.session_group = Some(Some("Album Y".into()));
        assert_eq!(next(&app), Some("D".into()));
        app.session_group = Some(None);
        assert_eq!(next(&app), Some("C".into()));
        app.task_paused.insert("C".into());
        assert_eq!(next(&app), None);
        app.session_group = None;
        assert_eq!(next(&app), Some("B".into()));
        // If the group cannot start, the whole list applies again.
        app.start_group_recording(Some("Album X".into()));
        assert!(!app.automatic_active());
        assert_eq!(app.session_group, None);
    }

    #[test]
    fn finished_list_counts_down_before_the_power_action() {
        power_action::PERFORMED.with(|performed| performed.borrow_mut().clear());
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks.clear();
        // Without an election, nothing happens according to the list.
        app.automatic_session = true;
        app.distribute_tasks();
        assert!(app.power_countdown.is_none());
        // The countdown begins with election; the election is valid only once.
        app.after_run = power_action::AfterRun::Shutdown;
        app.automatic_session = true;
        app.distribute_tasks();
        let (action, due) = app.power_countdown.unwrap();
        assert_eq!(action, power_action::AfterRun::Shutdown);
        assert!(due > std::time::Instant::now() + std::time::Duration::from_secs(50));
        assert_eq!(app.after_run, power_action::AfterRun::Nothing);
        // Aborting does not do anything.
        app.cancel_power_countdown();
        app.run_power_action();
        assert!(power_action::PERFORMED.with(|performed| performed.borrow().is_empty()));
        // Expired: The action is executed.
        app.power_countdown = Some((power_action::AfterRun::Hibernate, std::time::Instant::now()));
        app.render_power_dialog(&egui::Context::default());
        assert!(app.power_countdown.is_none());
        assert_eq!(
            power_action::PERFORMED.with(|performed| performed.borrow().clone()),
            [power_action::AfterRun::Hibernate]
        );
        // Even with a broken track, the list is processed afterwards; the countdown begins.
        app.after_run = power_action::AfterRun::Shutdown;
        app.tasks = vec![track("A")];
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.abort_automatic_recording("Testabbruch");
        app.distribute_tasks();
        assert!(!app.automatic_active());
        assert!(app
            .power_countdown
            .is_some_and(|(action, _)| action == power_action::AfterRun::Shutdown));
        // Anyone who finishes the entire recording does not get a countdown.
        app.power_countdown = None;
        app.after_run = power_action::AfterRun::Shutdown;
        app.automatic_session = true;
        app.session_skipped.clear();
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.abort_all_automatic("Testabbruch");
        app.distribute_tasks();
        assert!(app.power_countdown.is_none());
    }

    #[test]
    fn without_audio_output_no_recording_starts_and_a_new_device_frees_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        output_mute::MISSING_DEVICE
            .with(|missing| *missing.borrow_mut() = Some("Kein Standard-Ausgabegerät".into()));
        app.audio_output_checked = std::time::Instant::now()
            .checked_sub(AUDIO_OUTPUT_CHECK)
            .unwrap();
        app.update_audio_output();
        assert!(app.audio_output_error.is_some());
        assert!(!app.webplayer_recording_can_start());
        assert_eq!(app.slot_not_ready(), Some(no_audio_output()));
        // Process list: not started, with reason.
        app.start_automatic_recording(None);
        assert!(!app.automatic_active());
        assert!(app.track_status.contains(no_audio_output()));
        // Manual recording: locked, no recording.
        app.start_process_recording(false);
        assert!(app.slot.process_recording.is_none());
        assert!(app.slot.recording_status.contains(no_audio_output()));
        // The task page shows the hint.
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        assert!(texts.iter().any(|text| text == no_audio_output()));
        // A device is added: free again after the next test.
        output_mute::MISSING_DEVICE.with(|missing| *missing.borrow_mut() = None);
        app.update_audio_output();
        assert!(
            app.audio_output_error.is_some(),
            "erst nach dem Prüfabstand"
        );
        app.audio_output_checked = std::time::Instant::now()
            .checked_sub(AUDIO_OUTPUT_CHECK)
            .unwrap();
        app.update_audio_output();
        assert!(app.audio_output_error.is_none());
        assert_ne!(app.slot_not_ready(), Some(no_audio_output()));
    }

    #[test]
    fn diagnosis_without_audio_output_records_unmuted_and_stops_when_a_device_appears() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        output_mute::MISSING_DEVICE
            .with(|missing| *missing.borrow_mut() = Some("Kein Standard-Ausgabegerät".into()));
        app.audio_output_checked = std::time::Instant::now()
            .checked_sub(AUDIO_OUTPUT_CHECK)
            .unwrap();
        app.update_audio_output();
        assert!(app.audio_output_blocks());
        // With the diagnostic switch, the missing device no longer locks.
        app.record_without_output = true;
        assert!(!app.audio_output_blocks());
        assert_ne!(app.slot_not_ready(), Some(no_audio_output()));
        // During the run, nothing is muted and nothing is aborted.
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.update_output_mute(&egui::Context::default());
        assert!(app.output_mute.is_none());
        assert!(!app.output_mute_failed);
        assert!(app.automatic_active());
        // If a device appears, the run ends because the playback would be audible.
        output_mute::MISSING_DEVICE.with(|missing| *missing.borrow_mut() = None);
        app.output_mute_checked = Some(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(2))
                .unwrap(),
        );
        app.update_output_mute(&egui::Context::default());
        assert!(app.audio_output_error.is_none());
        assert!(!app.automatic_active());
    }

    #[test]
    fn keep_awake_holds_only_while_recording_and_only_when_chosen() {
        keep_awake::REQUESTED.with(|requested| requested.borrow_mut().clear());
        let requested = || keep_awake::REQUESTED.with(|requested| requested.borrow().clone());
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.keep_awake = false;
        // Option from: Windows is not requested even during recording.
        app.automatic_session = true;
        app.update_keep_awake();
        assert_eq!(requested(), Vec::<bool>::new());
        // Option to: Request once, not again for every image.
        app.keep_awake = true;
        app.update_keep_awake();
        app.update_keep_awake();
        assert_eq!(requested(), [true]);
        // End of session releases Windows again.
        app.automatic_session = false;
        app.update_keep_awake();
        assert_eq!(requested(), [true, false]);
        // Without recording, it remains free even if the option is on.
        app.update_keep_awake();
        assert_eq!(requested(), [true, false]);
        // Turning off the option while recording audio immediately releases.
        app.automatic_session = true;
        app.update_keep_awake();
        app.keep_awake = false;
        app.update_keep_awake();
        assert_eq!(requested(), [true, false, true, false]);
    }

    #[test]
    fn abort_skips_the_title_and_the_session_goes_on_with_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B"].map(track).to_vec();
        app.automatic_session = true;
        app.page = Page::Tasks;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.abort_automatic_recording("Testabbruch");
        assert!(app.slot.automatic_recording.is_none());
        assert!(app.session_skipped.contains("A"));
        assert!(app.automatic_active());
        assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
        assert!(app.page == Page::Tasks);
        assert_eq!(
            app.recording_warning.as_deref(),
            Some("Aufnahme abgebrochen: Testabbruch")
        );
        assert!(
            app.track_status
                .starts_with("Automatische Aufnahme abgebrochen: Testabbruch"),
            "{}",
            app.track_status
        );
        // Without ready web player B waits; the session remains.
        app.distribute_tasks();
        assert!(app.slot.automatic_recording.is_none());
        assert!(app.automatic_active());
        // If all the other tracks are also canceled, it ends.
        app.session_skipped.insert("B".into());
        app.distribute_tasks();
        assert!(!app.automatic_active());
    }

    #[test]
    fn running_title_can_be_cancelled_and_removed_and_the_session_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B"].map(track).to_vec();
        app.automatic_session = true;
        app.page = Page::Tasks;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        // A track other than the current one is not canceled.
        app.cancel_running_task("B");
        assert_eq!(app.running_task_id(), Some("A"));
        assert_eq!(app.tasks.len(), 2);
        app.cancel_running_task("A");
        assert!(app.slot.automatic_recording.is_none());
        assert_eq!(
            app.tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["B"]
        );
        assert!(app.automatic_active());
        assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
        assert!(
            app.track_status.contains("abgebrochen und entfernt"),
            "{}",
            app.track_status
        );
        // No mistake: The user himself has canceled.
        assert!(app.recording_warning.is_none());
        assert!(app.task_aborts.is_empty());
        assert!(app.page == Page::Tasks);
        // A request for a track that is no longer running expires.
        app.cancel_request = Some("A".into());
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_cancel_dialog(ui.ctx());
        });
        discard_output(output);
        assert!(app.cancel_request.is_none());
    }

    #[test]
    fn running_title_can_be_restarted_and_comes_before_all_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B", "C"].map(track).to_vec();
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
        // A track other than the current one does not change anything.
        app.restart_running_task("A");
        assert_eq!(app.running_task_id(), Some("B"));
        assert!(app.restart_next.is_none());

        app.restart_running_task("B");
        assert!(app.slot.automatic_recording.is_none());
        assert_eq!(app.tasks.len(), 3);
        assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
        assert!(app.track_status.contains("von vorne"));
        assert!(app.recording_warning.is_none());
        assert!(app.task_aborts.is_empty());
        // As long as the web player is not ready, the session remains open.
        app.distribute_tasks();
        assert!(app.automatic_active());
        assert_eq!(app.restart_next.as_deref(), Some("B"));
        // If the user pauses the track in the meantime, it continues normally.
        app.set_paused(&["B".into()], true);
        assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("A".into()));
        app.task_paused.clear();

        // “Recording” also starts a paused track; it also starts over, even if nothing else
        // is open.
        app.task_paused = ["A", "B", "C"].map(String::from).into();
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
        app.restart_running_task("B");
        app.distribute_tasks();
        assert!(app.automatic_active());
        assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
        app.task_paused.clear();
        app.end_automatic_session("Test");
        assert!(app.restart_next.is_none());
        // Without a session, the track does not start again; it continues.
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
        app.restart_running_task("B");
        assert_eq!(app.running_task_id(), Some("B"));
    }

    #[test]
    fn restart_during_a_gap_repeat_keeps_the_first_file_and_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let first = dir.path().join("erste Aufnahme.wav");
        std::fs::write(&first, b"erster Versuch").unwrap();
        app.tasks = vec![track("A")];
        app.automatic_session = true;
        app.task_outputs.insert("A".into(), first.clone());
        app.gap_retries.insert(
            "A".into(),
            FirstTake {
                path: first.clone(),
                gaps: None,
                silences: Vec::new(),
            },
        );
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.restart_running_task("A");
        // The existing output does not end the session.
        app.distribute_tasks();
        assert!(app.automatic_active());
        assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("A".into()));
        assert!(app.gap_retries.contains_key("A"));
        assert_eq!(std::fs::read(&first).unwrap(), b"erster Versuch");
    }

    #[test]
    fn aborted_capture_on_the_task_page_keeps_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Titel.wav");
        capture_wav(&path, 1, 2);
        let mut app = test_app(dir.path());
        app.page = Page::Tasks;
        app.slot.process_aborted = true;
        app.slot.recording_stopping = true;
        app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
        assert!(app.page == Page::Tasks);
        assert!(!path.exists());
        app.page = Page::History;
        app.show_recording_failure("Fehler");
        assert!(app.page == Page::Settings);
    }

    #[test]
    fn history_days_have_german_headings_and_today_is_named() {
        let day = |year, month, day, weekday| output_folder::LocalTime {
            year,
            month,
            day,
            weekday,
            hour: 23,
            minute: 16,
            second: 43,
        };
        let saturday = day(2026, 12, 6, 6);
        let friday = day(2026, 12, 5, 5);
        assert_eq!(
            history_day_heading(Some(friday), Some(saturday)),
            "Freitag, 05-12-2026"
        );
        assert_eq!(
            history_day_heading(Some(saturday), Some(saturday)),
            "Heute, 06-12-2026"
        );
        assert_eq!(
            history_day_heading(Some(day(2026, 3, 1, 0)), None),
            "Sonntag, 01-03-2026"
        );
        assert_eq!(history_day_heading(None, None), "Datum unbekannt");
        // The local time of now matches the date of the subfolders.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let local = output_folder::local_time(now).unwrap();
        assert_eq!(
            format!("{:02}-{:02}-{:04}", local.day, local.month, local.year),
            output_folder::local_day().unwrap()
        );
    }

    #[test]
    fn renamed_file_keeps_its_history_entry_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let audio = dir.path().join("Vogue.flac");
        std::fs::write(&audio, b"x").unwrap();
        let other = dir.path().join("Andere.flac");
        std::fs::write(&other, b"y").unwrap();
        let entry = |path: &std::path::Path| history_store::Entry {
            path: path.to_path_buf(),
            completed_unix_seconds: 1_796_000_000,
            frames: 48_000,
            sample_rate: 48_000,
            channels: 2,
            title: Some("Vogue".into()),
            started_unix_seconds: None,
            track_id: None,
            artist: None,
            album: None,
            year: None,
            note: None,
            file: PathBuf::new(),
        };
        // Stored in other case, as an older entry could have it.
        let stored = dir.path().join("VOGUE.flac");
        history_store::save(&entry(&stored)).unwrap();
        history_store::save(&entry(&other)).unwrap();
        app.refresh_history();

        let renamed = dir.path().join("Vogue - Madonna.flac");
        std::fs::rename(&audio, &renamed).unwrap();
        let mut fields = tag_editor::fields::Fields::default();
        fields.set(tag_editor::fields::Field::Title, Some("Vogue".into()));
        fields.set(tag_editor::fields::Field::Artist, Some("Madonna".into()));
        app.apply_tag_edit(&tag_editor::page::SavedFile {
            path: renamed.clone(),
            fields,
            previous: Some(audio.clone()),
        });

        app.refresh_history();
        let mut paths: Vec<PathBuf> = app.history.iter().map(|entry| entry.path.clone()).collect();
        paths.sort();
        assert_eq!(paths, [other, renamed.clone()]);
        let moved = app
            .history
            .iter()
            .find(|entry| entry.path == renamed)
            .unwrap();
        assert_eq!(moved.artist.as_deref(), Some("Madonna"));
    }

    #[test]
    fn history_entry_can_be_put_back_into_the_task_list() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks.clear();
        let audio = dir.path().join("Titel A.flac");
        std::fs::write(&audio, b"x").unwrap();
        let entry = history_store::Entry {
            path: audio.clone(),
            completed_unix_seconds: 1_796_000_000,
            frames: 48_000,
            sample_rate: 48_000,
            channels: 2,
            title: Some("Titel A".into()),
            started_unix_seconds: Some(1_795_999_700),
            track_id: Some("A".into()),
            artist: Some("Band".into()),
            album: Some("Album".into()),
            year: None,
            note: None,
            file: PathBuf::new(),
        };
        history_store::save(&entry).unwrap();
        app.refresh_history();
        let file = app.history[0].file.clone();
        app.restore_from_history(&file);
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.tasks[0].id, "A");
        assert_eq!(app.tasks[0].title, "Titel A");
        assert_eq!(
            app.task_tags
                .get("A")
                .and_then(|tags| tags.artist.as_deref()),
            Some("Band")
        );
        assert!(app.history.is_empty());
        assert!(audio.exists(), "die Audiodatei bleibt");
        // An entry without track ID remains in history.
        let mut manual = entry.clone();
        manual.track_id = None;
        history_store::save(&manual).unwrap();
        app.refresh_history();
        let file = app.history[0].file.clone();
        app.restore_from_history(&file);
        assert_eq!(app.history.len(), 1);
        assert_eq!(app.tasks.len(), 1);
        // The recording log of the same file returns the missing ID.
        app.tasks.clear();
        let reports = output_folder::app_data_dir()
            .unwrap()
            .join("Aufnahmeprotokolle");
        let report = recording_report::Report {
            track_id: Some("A".into()),
            title: Some("Titel A".into()),
            output: Some(audio.clone()),
            ..recording_report::Report::default()
        };
        let report_file = recording_report::save(&reports, "Titel A", &report).unwrap();
        app.refresh_history();
        assert_eq!(app.history[0].track_id.as_deref(), Some("A"));
        let file = app.history[0].file.clone();
        app.restore_from_history(&file);
        std::fs::remove_file(report_file).unwrap();
        assert!(app.history.is_empty());
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.tasks[0].id, "A");
    }

    #[test]
    fn history_offers_play_only_for_files_on_disk_and_shows_artist_album_year() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let entry = |title: &str, artist: Option<&str>| history_store::Entry {
            path: dir.path().join(format!("{title}.flac")),
            completed_unix_seconds: 1_796_000_000,
            frames: 48_000,
            sample_rate: 48_000,
            channels: 2,
            title: Some(title.into()),
            started_unix_seconds: Some(1_796_000_000),
            track_id: Some(title.into()),
            artist: artist.map(str::to_owned),
            album: artist.map(|_| "Forever Faithless".to_owned()),
            year: artist.map(|_| "2005".to_owned()),
            note: None,
            file: PathBuf::new(),
        };
        std::fs::write(dir.path().join("Da.flac"), b"x").unwrap();
        app.history = vec![entry("Da", Some("Faithless")), entry("Weg", None)];
        app.page = Page::History;
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let input = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(input(Vec::new()), |ui| app.render_history(ui));
        let texts = shown_texts(&output);
        // Only the existing file gets the button.
        let play = TaskAction::Play.symbol();
        let symbols: Vec<egui::Pos2> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == play => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .collect();
        discard_output(output);
        assert_eq!(symbols.len(), 1, "{texts:?}");
        assert!(texts
            .iter()
            .any(|text| text == "Faithless · Forever Faithless (2005)"));
        assert!(!texts.iter().any(|text| text.starts_with("Künstler:")));
        // Click opens the file in the standard player.
        play_file::OPENED.with(|opened| opened.borrow_mut().clear());
        for pressed in [true, false] {
            let pos = symbols[0];
            discard_output(ctx.run_ui(
                input(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]),
                |ui| app.render_history(ui),
            ));
        }
        assert_eq!(
            play_file::OPENED.with(|opened| opened.borrow().clone()),
            [dir.path().join("Da.flac")]
        );
        // The search also finds artists and album.
        app.search = "faithless".into();
        let output = ctx.run_ui(input(Vec::new()), |ui| app.render_history(ui));
        let texts = shown_texts(&output);
        discard_output(output);
        assert!(texts.iter().any(|text| text == "Da"));
        assert!(!texts.iter().any(|text| text == "Weg"));
    }

    #[test]
    fn history_page_groups_entries_by_day_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let entry = |seconds: u64, title: &str| history_store::Entry {
            path: dir.path().join(format!("{title}.flac")),
            completed_unix_seconds: seconds,
            frames: 48_000,
            sample_rate: 48_000,
            channels: 2,
            title: Some(title.into()),
            started_unix_seconds: Some(seconds - 300),
            track_id: Some(format!("ID{seconds}")),
            artist: None,
            album: None,
            year: None,
            note: None,
            file: PathBuf::new(),
        };
        // Two entries 1 minute apart, one two days earlier.
        let base = 1_796_000_000;
        app.history = vec![
            entry(base + 60, "Neu"),
            entry(base, "Gleicher Tag"),
            entry(base - 2 * 86_400, "Älter"),
        ];
        app.page = Page::History;
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| app.render_history(ui),
        );
        let texts = shown_texts(&output);
        discard_output(output);
        let headings: Vec<usize> = texts
            .iter()
            .enumerate()
            .filter(|(_, text)| text.contains(", ") && text.matches('-').count() == 2)
            .map(|(index, _)| index)
            .collect();
        let position = |wanted: &str| texts.iter().position(|text| text == wanted).unwrap();
        assert_eq!(headings.len(), 2, "{texts:?}");
        assert!(headings[0] < position("Neu"));
        assert!(position("Neu") < position("Gleicher Tag"));
        assert!(position("Gleicher Tag") < headings[1]);
        assert!(headings[1] < position("Älter"));
        // The start of the order is shown with seconds.
        let time = output_folder::local_time(base + 60 - 300).unwrap();
        let clock = format!("{:02}:{:02}:{:02}", time.hour, time.minute, time.second);
        assert!(texts.contains(&clock), "{texts:?}");

        // A collapsed day shows only its heading.
        let newest = output_folder::local_time(base + 60 - 300).unwrap();
        app.collapsed_history_days
            .insert(Some((newest.year, newest.month, newest.day)));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| app.render_history(ui),
        );
        let texts = shown_texts(&output);
        discard_output(output);
        assert_eq!(
            texts
                .iter()
                .filter(|text| text.contains(", ") && text.matches('-').count() == 2)
                .count(),
            2,
            "{texts:?}"
        );
        assert!(!texts
            .iter()
            .any(|text| text == "Neu" || text == "Gleicher Tag"));
        assert!(texts.iter().any(|text| text == "Älter"), "{texts:?}");
    }

    #[test]
    fn task_diagnostics_appear_only_when_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let shown = |app: &mut AudioLibraryApp| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
                },
            );
            let texts = shown_texts(&output);
            discard_output(output);
            texts
        };
        let texts = shown(&mut app);
        assert!(
            texts.iter().any(|text| text == "Diagnose anzeigen"),
            "{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text == "Zustand: Noch keine Meldung"),
            "{texts:?}"
        );
        app.show_task_diagnostics = true;
        let texts = shown(&mut app);
        assert!(
            texts
                .iter()
                .any(|text| text == "Zustand: Noch keine Meldung"),
            "{texts:?}"
        );
    }

    #[test]
    fn player_diagnostics_are_readable_and_keep_details_for_the_tooltip() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.show_task_diagnostics = true;
        app.slot.playback_state = Some(tracks::PlaybackState::Playing);
        app.slot.current_track = Some(track("A"));
        let has = |texts: &[String], text: &str| texts.iter().any(|shown| shown == text);

        let texts = task_page_texts(&mut app);
        assert!(has(&texts, "Zustand: Wiedergabe läuft"), "{texts:?}");
        assert!(
            has(
                &texts,
                "Titel im Webplayer: „Titel A“ · Anfang noch nicht erkannt"
            ),
            "{texts:?}"
        );

        let mut observation = observed(&track("A"));
        observation.duration = 171.1;
        observation.end = None;
        app.slot.track_boundary = Some(observation);
        let texts = task_page_texts(&mut app);
        assert!(
            has(
                &texts,
                "Beobachteter Titel: „Titel A“ · Länge 2:51 · Anfang bei 0:00 erkannt · Ende noch nicht erreicht"
            ),
            "{texts:?}"
        );
        for technical in ["QPC", "WAV-Frame", "Titel im Webplayer"] {
            assert!(
                !texts.iter().any(|text| text.contains(technical)),
                "{texts:?}"
            );
        }

        let mut observation = observed(&track("A"));
        let details = observation.technical_details();
        for part in ["Titel-ID: A", "WAV-Frame 48000", "WAV-Frame 528000", "QPC"] {
            assert!(details.contains(part), "{details}");
        }
        assert!(observation.summary("").ends_with("Ende bei 0:10 erkannt"));
        observation.interrupted = true;
        assert!(observation
            .summary("")
            .ends_with("nicht bis zum Ende beobachtet: Grund nicht gemeldet"));
        observation.interruption_reason = Some(tracks::InterruptionReason::Paused);
        observation.interruption_trigger = Some(tracks::InterruptionTrigger {
            event: "pause".into(),
            position: Some(7.0),
            duration: None,
        });
        assert!(observation
            .summary("")
            .ends_with("nicht bis zum Ende beobachtet bei 0:07: Wiedergabe angehalten"));
    }

    #[test]
    fn tasks_are_grouped_by_album_and_groups_collapse() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A"), track("B"), track("C")];
        app.task_playlists.clear();
        for id in ["A", "B"] {
            app.task_playlists.insert(id.into(), "Album X".into());
        }
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let shown = |app: &mut AudioLibraryApp| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
                },
            );
            let texts = shown_texts(&output);
            discard_output(output);
            texts
        };
        let has = |texts: &[String], wanted: &str| texts.iter().any(|text| text == wanted);
        // Line number: the last indication “<n>.” before the track; it is at the front of
        // the line, just behind the box.
        let number = |texts: &[String], title: &str| {
            let at = texts.iter().position(|text| text == title)?;
            texts[..at]
                .iter()
                .rev()
                .find(|text| {
                    text.strip_suffix('.')
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                })
                .cloned()
        };
        // Each group counts from 1.
        let texts = shown(&mut app);
        assert!(has(&texts, "Album X (2)"), "{texts:?}");
        assert!(has(&texts, "Ohne Album oder Playlist (1)"), "{texts:?}");
        assert_eq!(
            number(&texts, "Titel A").as_deref(),
            Some("1."),
            "{texts:?}"
        );
        assert_eq!(
            number(&texts, "Titel B").as_deref(),
            Some("2."),
            "{texts:?}"
        );
        assert_eq!(
            number(&texts, "Titel C").as_deref(),
            Some("1."),
            "{texts:?}"
        );
        app.collapsed_task_groups.insert("Album X".into());
        let texts = shown(&mut app);
        assert!(has(&texts, "Album X (2)"), "{texts:?}");
        assert!(
            !has(&texts, "Titel A") && !has(&texts, "Titel B"),
            "{texts:?}"
        );
        assert_eq!(
            number(&texts, "Titel C").as_deref(),
            Some("1."),
            "{texts:?}"
        );
        // Without any assignment, the list remains without headings and counts through.
        app.task_playlists.clear();
        let texts = shown(&mut app);
        assert!(
            !texts.iter().any(|text| text.contains("Ohne Album")),
            "{texts:?}"
        );
        assert_eq!(
            number(&texts, "Titel A").as_deref(),
            Some("1."),
            "{texts:?}"
        );
        assert_eq!(
            number(&texts, "Titel C").as_deref(),
            Some("3."),
            "{texts:?}"
        );
    }

    #[test]
    fn fold_arrow_points_right_when_collapsed_and_down_when_open() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(12.0, 12.0));
        let [_, tip, _] = fold_arrow(rect, true);
        assert_eq!(tip, egui::pos2(10.0, 6.0));
        let [_, _, tip] = fold_arrow(rect, false);
        assert_eq!(tip, egui::pos2(6.0, 10.0));
    }

    #[test]
    fn waiting_titles_can_be_paused_and_removed_during_a_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);

        // The running track cannot be paused or removed.
        app.toggle_pause("A");
        assert!(!app.task_paused.contains("A"));
        app.remove_tasks(&["A".into()], false);
        assert_eq!(app.tasks.len(), 4);

        // Pausing is stored and skips B.
        app.toggle_pause("B");
        assert!(app.task_paused.contains("B"));
        assert_eq!(
            app.next_unclaimed_task().map(|track| track.id),
            Some("C".into())
        );
        let path = app.task_paused_path.clone().unwrap();
        assert!(task_store::load_paused(&path).unwrap().contains("B"));

        // Removal during the run: all except the running track.
        app.remove_tasks(&["A".into(), "C".into(), "D".into()], false);
        let left: Vec<_> = app.tasks.iter().map(|track| track.id.as_str()).collect();
        assert_eq!(left, ["A", "B"]);
        assert!(app.slot.automatic_recording.is_some());
        assert!(
            app.track_status.contains("der laufende Titel bleibt"),
            "{}",
            app.track_status
        );

        // Continue making B back to the next track.
        app.toggle_pause("B");
        assert!(!app.task_paused.contains("B"));
        assert_eq!(
            app.next_unclaimed_task().map(|track| track.id),
            Some("B".into())
        );
    }

    #[test]
    fn page_is_locked_while_an_automatic_run_lasts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        // Without a run, the page is free; this is passed once.
        let (locked, script) = app.page_lock_change().unwrap();
        assert!(!locked && script.ends_with("(false);"), "{script}");
        app.slot.page_lock_sent = Some(false);
        assert!(app.page_lock_change().is_none());
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        let (locked, script) = app.page_lock_change().unwrap();
        assert!(locked && script.ends_with("(true);"), "{script}");
        app.slot.page_lock_sent = Some(true);
        assert!(app.page_lock_change().is_none());
        // A new document does not know the block and gets it again.
        app.slot
            .track_sender
            .send(Ok(tracks::Message::RecognitionReady))
            .unwrap();
        app.poll_tracks();
        assert_eq!(app.page_lock_change().map(|change| change.0), Some(true));
        app.slot.page_lock_sent = Some(true);
        app.slot.automatic_recording = None;
        assert_eq!(app.page_lock_change().map(|change| change.0), Some(false));
    }

    #[test]
    fn page_load_while_playing_aborts_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.automatic_session = true;
        let mut run = automatic_recording::Run::new(vec![track("A")]).unwrap();
        let now = std::time::Instant::now();
        run.capture_started(now.checked_sub(std::time::Duration::from_secs(2)).unwrap());
        assert!(run.start_playback(now));
        assert!(run.playback_started(&track("A"), now, 200.0));
        app.slot.automatic_recording = Some(run);
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Playback { state: None }))
            .unwrap();
        app.poll_tracks();
        assert!(app.slot.automatic_recording.is_none());
        assert!(
            app.track_status.contains("neu geladen oder verlassen"),
            "{}",
            app.track_status
        );
    }

    #[test]
    fn own_navigation_before_playback_keeps_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let mut run = automatic_recording::Run::new(vec![track("A")]).unwrap();
        let now = std::time::Instant::now();
        run.capture_started(now.checked_sub(std::time::Duration::from_secs(2)).unwrap());
        assert!(run.start_playback(now));
        app.slot.automatic_recording = Some(run);
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Playback { state: None }))
            .unwrap();
        app.poll_tracks();
        assert!(app.slot.automatic_recording.is_some());
    }

    #[test]
    fn session_waits_for_the_player_and_ends_when_nothing_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        // Open track, but not a web player in tests: The session is waiting.
        app.automatic_session = true;
        app.distribute_tasks();
        assert!(app.automatic_session);
        assert!(app.slot.automatic_recording.is_none());
        app.task_outputs
            .insert("A".into(), dir.path().join("A.wav"));
        app.distribute_tasks();
        assert!(!app.automatic_session);
    }

    /// 16-bit stereo WAV as from the process recording: `lead` silent frames (values −1 ...
    /// 1), then `signal` frames with signal.
    fn capture_wav(path: &std::path::Path, lead: usize, signal: usize) -> Vec<i16> {
        let mut samples = Vec::new();
        for index in 0..lead {
            let quiet = [0_i16, 1, -1][index % 3];
            samples.extend([quiet, 0]);
        }
        for index in 0..signal {
            let value = 1000 + i16::try_from(index).unwrap();
            samples.extend([value, -value]);
        }
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut bytes = process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
        bytes.extend_from_slice(&data);
        std::fs::write(path, bytes).unwrap();
        samples
    }

    /// Samples of the `data` chunk; chunks behind it (tags) do not count.
    fn wav_samples(path: &std::path::Path) -> Vec<i16> {
        hound::WavReader::open(path)
            .unwrap()
            .samples::<i16>()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    const CAPTURE_START: u64 = 10_000_000;

    /// Observation of a fully played track for recording starting with [`CAPTURE_START`].
    fn observed(track: &tracks::Track) -> TrackBoundaryObservation {
        TrackBoundaryObservation {
            track: track.clone(),
            start: 0.01,
            end: Some(10.0),
            duration: 10.0,
            interrupted: false,
            interruption_reason: None,
            interruption_trigger: None,
            capture_started: Some(CAPTURE_START),
            start_received_frame: Some(48_000),
            end_received_frame: Some(528_000),
            // 625 or 1250 × 100 ns after the start of recording: Frame 3 or 6.
            media_origin: Some(MediaOrigin {
                earliest: CAPTURE_START + 625,
                latest: CAPTURE_START + 1250,
                samples: 4,
            }),
        }
    }

    /// Drops the WAV under `path` as a sealed, unreleased recording with target name `path`.
    fn sealed_at(path: &std::path::Path) -> process_capture::SealedWav {
        let mut name = path.file_name().unwrap().to_os_string();
        name.push(".0-0.part");
        let temp = path.with_file_name(name);
        std::fs::rename(path, &temp).unwrap();
        let frames = u64::from(hound::WavReader::open(&temp).unwrap().duration());
        process_capture::SealedWav::new(temp, path.to_path_buf(), frames)
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "Gleiche Form wie das Ergebnis der echten Aufnahme"
    )]
    fn capture(
        path: &std::path::Path,
        frames: u64,
    ) -> Result<process_loopback::CaptureResult, String> {
        let wav = sealed_at(path);
        Ok(process_loopback::CaptureResult {
            summary: process_loopback::RecordingSummary {
                info: process_loopback::RecordingInfo {
                    path: wav.temp_path().to_path_buf(),
                    sample_rate: 48_000,
                    channels: 2,
                },
                frames,
            },
            wav,
            warning: None,
            gaps_end: None,
            gaps: 0,
            gap_frames: 0,
            gap_list: Some(Vec::new()),
            silences: Vec::new(),
        })
    }

    #[test]
    fn recording_with_capture_gaps_stays_in_the_task_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Testtitel.wav");
        capture_wav(&path, 7, 5);
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        let mut result = capture(&path, 12).unwrap();
        result.warning = Some("Die Prozessaufnahme enthält eine Unterbrechung".into());
        app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.task_outputs.get("A"), Some(&path));
        assert!(app.history.iter().all(|entry| entry.path != path));
        assert!(!app.slot.capture_problem);
    }

    #[test]
    fn gaps_only_in_the_cut_off_silence_still_finish_the_task() {
        for (gaps_end, finished) in [(Some(7), true), (Some(8), false), (None, false)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Testtitel.wav");
            // Seven frames of silence before the track are cut off.
            capture_wav(&path, 7, 5);
            let ctx = egui::Context::default();
            let mut app = test_app(dir.path());
            app.tasks = vec![track("A")];
            app.slot.automatic_recording = Some(finished_run(&track("A")));
            app.slot.track_boundary = Some(observed(&track("A")));
            app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
            let mut result = capture(&path, 12).unwrap();
            result.warning = Some("Die Prozessaufnahme enthält eine Unterbrechung".into());
            result.gaps_end = gaps_end;
            app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
            wait_for_output(&mut app, &ctx);
            assert_eq!(app.tasks.is_empty(), finished, "Lücken bis {gaps_end:?}");
            assert_eq!(
                app.history.iter().any(|entry| entry.path == path),
                finished,
                "Lücken bis {gaps_end:?}"
            );
            let reports = take_reports();
            if finished {
                // Only in the log: no reference in the history, no warning above.
                let entry = app.history.iter().find(|entry| entry.path == path).unwrap();
                assert!(entry.note.is_none());
                assert!(app.recording_warning.is_none());
                assert!(reports.iter().any(|text| text
                    .contains("Warnung: Nur im abgeschnittenen Vorlauf: Die Prozessaufnahme")));
            }
        }
    }

    #[test]
    fn gap_note_names_count_duration_and_place_in_the_track() {
        // Measured on 07-12-2026: "God Is a DJ" and "Empty Shell".
        let god = gap_note(1, 1440, Some(6_489_120), Some(186_405), 48_000);
        assert!(god.starts_with("Die Rohaufnahme hat 1 Lücke mit zusammen 30 ms Stille"));
        assert!(god.contains("die letzte endet bei 2:11 im Titel"));
        let shell = gap_note(2, 2340, Some(5_264_100), Some(215_665), 48_000);
        assert!(shell.starts_with("Die Rohaufnahme hat 2 Lücken mit zusammen 48 ms Stille"));
        assert!(shell.contains("bei 1:45 im Titel"));
        // Without advance, the position counts from the start of recording, with
        // Discontinuity it is unknown.
        assert!(gap_note(1, 480, Some(96_000), None, 48_000).contains("bei 0:02 der Aufnahme"));
        let unknown = gap_note(0, 0, None, Some(10), 48_000);
        assert!(unknown.starts_with("Die Aufnahme meldet eine Störung (Discontinuity)"));
        assert!(unknown.contains("die Stelle ist nicht bekannt"));
    }

    #[test]
    fn recording_with_a_gap_in_the_music_explains_itself_in_the_task_row() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Testtitel.wav");
        capture_wav(&path, 7, 5);
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        let mut result = capture(&path, 12).unwrap();
        result.warning = Some("Die Prozessaufnahme enthält eine Unterbrechung".into());
        // The gap ends after the cut-off lead of 7 frames.
        result.gaps_end = Some(9);
        result.gaps = 1;
        result.gap_frames = 2;
        app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        assert_eq!(app.tasks.len(), 1, "bleibt zur Prüfung");
        let note = app.task_output_notes.get("A").unwrap().clone();
        assert!(note.starts_with("Die Rohaufnahme hat 1 Lücke"));
        // Saved: back there after loading.
        let path = task_store::notes_path().unwrap();
        assert_eq!(task_store::load_notes(&path).unwrap().get("A"), Some(&note));
        // The line shows the state, the page the explanation.
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        assert!(texts.iter().any(|text| text == gap_label()), "{texts:?}");
        assert!(texts
            .iter()
            .any(|text| text.contains("kommen nicht in den Verlauf")));
        // Without output, the note is omitted during storage.
        app.task_outputs.clear();
        app.save_task_output_notes();
        assert!(task_store::load_notes(&path).unwrap().is_empty());
    }

    #[test]
    fn gap_in_the_music_is_recorded_once_more_without_touching_the_first_file() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let gap_result = |path: &std::path::Path| {
            let mut result = capture(path, 12).unwrap();
            result.warning = Some("Die Prozessaufnahme enthält eine Unterbrechung".into());
            result.gaps_end = Some(9);
            result.gaps = 1;
            result.gap_frames = 2;
            result
        };
        // First attempt with gap: same track again.
        let raw = dir.path().join("erster.wav");
        capture_wav(&raw, 7, 5);
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(&ctx, Ok(gap_result(&raw)), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        let first = app.task_outputs.get("A").unwrap().clone();
        let first_bytes = std::fs::read(&first).unwrap();
        let run = app
            .slot
            .automatic_recording
            .as_ref()
            .expect("Lauf geht weiter");
        assert_eq!(run.track().id, "A");
        assert!(matches!(
            run.phase(),
            automatic_recording::Phase::WaitingForSilence { .. }
        ));
        assert_eq!(
            app.gap_retries.get("A").map(|take| &take.path),
            Some(&first)
        );
        assert!(app.track_status.contains("einmal neu aufgenommen"));
        // Second attempt again with gap: no third, both files there.
        let raw = dir.path().join("zweiter.wav");
        capture_wav(&raw, 7, 5);
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(&ctx, Ok(gap_result(&raw)), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        let second = app.task_outputs.get("A").unwrap().clone();
        assert_ne!(second, first);
        assert_eq!(std::fs::read(&first).unwrap(), first_bytes);
        assert!(second.exists());
        assert!(
            app.slot.automatic_recording.is_none(),
            "kein dritter Versuch"
        );
        assert!(app.gap_retries.is_empty());
        assert_eq!(app.tasks.len(), 1, "bleibt zur Prüfung");
        let note = app.task_output_notes.get("A").unwrap();
        assert!(note.contains(&format!(
            "die erste Aufnahme liegt unter {}",
            first.display()
        )));
    }

    #[test]
    fn mute_ends_only_when_the_player_is_paused_or_after_the_limit() {
        use tracks::PlaybackState;
        let now = std::time::Instant::now();
        let mut hold = None;
        // If the web player is still running (or starts the next track), the device remains
        // muted.
        for state in [
            Some(PlaybackState::Playing),
            Some(PlaybackState::Ended),
            Some(PlaybackState::NoMedia),
            Some(PlaybackState::Loading),
            None,
        ] {
            assert!(!may_unmute(state, &mut hold, now), "{state:?}");
        }
        assert_eq!(hold, Some(now + UNMUTE_HOLD));
        // Shortly before the border not yet, “paused” immediately.
        assert!(!may_unmute(
            Some(PlaybackState::Playing),
            &mut hold,
            (now + UNMUTE_HOLD)
                .checked_sub(std::time::Duration::from_millis(1))
                .unwrap()
        ));
        assert!(may_unmute(Some(PlaybackState::Paused), &mut hold, now));
        assert_eq!(hold, None);
        // Without pause, the muting ends after the limit.
        assert!(!may_unmute(Some(PlaybackState::Playing), &mut hold, now));
        assert!(may_unmute(
            Some(PlaybackState::Playing),
            &mut hold,
            now + UNMUTE_HOLD
        ));
        assert_eq!(hold, None);
    }

    #[test]
    fn task_buttons_are_tinted_by_their_action() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A"), track("B")];
        app.task_paused.insert("A".into());
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
            },
        );
        fn collect(shape: &egui::Shape, found: &mut Vec<(String, egui::Color32)>) {
            match shape {
                egui::Shape::Text(text) => {
                    if let Some(section) = text.galley.job.sections.first() {
                        found.push((text.galley.text().to_owned(), section.format.color));
                    }
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, found);
                    }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut found);
        }
        discard_output(output);
        let colors = |label: &str| -> Vec<egui::Color32> {
            found
                .iter()
                .filter(|(text, _)| text == label)
                .map(|(_, color)| *color)
                .collect()
        };
        // Without symbol font (as here in the test), the name is on the button. "Paused" and
        // "Noted" are also in the row as a state.
        assert!(colors("Pausiert").contains(&TaskAction::Paused.colors().0));
        assert!(colors("Vorgemerkt").contains(&TaskAction::Queued.colors().0));
        assert_eq!(
            colors("Aufnehmen"),
            [TaskAction::Record.colors().0, TaskAction::Record.colors().0]
        );
        assert_eq!(
            colors("Entfernen"),
            [TaskAction::Remove.colors().0, TaskAction::Remove.colors().0]
        );
        assert_eq!(TaskAction::Paused.colors().0, GAP_COLOR);
        assert_eq!(TaskAction::Queued.colors().0, TASK_DONE);
    }

    #[test]
    fn task_buttons_show_symbols_when_the_windows_icon_font_is_there() {
        let fonts = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
        let available = ["SegoeIcons.ttf", "segmdl2.ttf"]
            .iter()
            .any(|name| fonts.join(name).is_file());
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        // The font is valid from the second image.
        discard_output(ctx.run_ui(input(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
        }));
        let output = ctx.run_ui(input(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
        });
        let texts = shown_texts(&output);
        discard_output(output);
        if available {
            // The row also displays the queued status as text, so check only the icon.
            assert!(texts.iter().any(|text| text == TaskAction::Queued.symbol()));
            for action in [TaskAction::Record, TaskAction::Remove] {
                assert!(
                    texts.iter().any(|text| text == action.symbol()),
                    "{action:?}"
                );
                assert!(
                    !texts.iter().any(|text| text == action.label()),
                    "{action:?}"
                );
            }
        } else {
            assert!(texts.iter().any(|text| text == "Vorgemerkt"));
        }
        assert_eq!(
            TaskAction::Remove.hint("Erklärung"),
            "Entfernen
Erklärung"
        );
    }

    #[test]
    fn gap_in_the_music_shows_in_the_running_row_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        let mut observation = observed(&track("A"));
        observation.end = None;
        observation.end_received_frame = None;
        app.slot.track_boundary = Some(observation);
        let note = |app: &mut AudioLibraryApp, start: u64, frames: u64| {
            AudioLibraryApp::note_live_gap(
                &mut app.slot.live_gaps,
                app.slot.automatic_recording.as_ref(),
                app.slot.track_boundary.as_ref(),
                process_capture::Gap { start, frames },
            );
        };
        // Before the received start (frame 48 000): Forward, no display.
        note(&mut app, 47_999, 480);
        assert_eq!(app.slot.live_gaps, None);
        // 131 s after the start: in the music.
        note(&mut app, 48_000 + 131 * 48_000, 480);
        assert_eq!(
            app.slot.live_gaps,
            Some(LiveGaps {
                count: 1,
                frames: 480,
                last_at: 0.01 + 131.0
            })
        );
        let text = live_gap_text(app.slot.live_gaps.as_ref().unwrap(), false);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    AudioLibraryApp::render_task_row(
                        ui,
                        &track("A"),
                        None,
                        (None, None),
                        Some((131.0, 270.0, Some(text.as_str()))),
                        None,
                        None,
                    );
                });
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        assert!(
            texts.iter().any(|text| text.ends_with("% · Lücke")),
            "{texts:?}"
        );
        assert!(live_gap_text(app.slot.live_gaps.as_ref().unwrap(), false)
            .starts_with("Lücke in der laufenden Aufnahme erkannt: 1 Lücke, zusammen 10 ms, zuletzt bei etwa 2:11 im Titel."));
        // The message appears as a WARN in the log and appears orange there.
        assert_eq!(log_color(app_log::Level::Warn), GAP_COLOR);
        // After the received end, a gap no longer counts.
        app.slot.track_boundary.as_mut().unwrap().end_received_frame = Some(48_000 + 200 * 48_000);
        note(&mut app, 48_000 + 201 * 48_000, 480);
        assert_eq!(app.slot.live_gaps.unwrap().count, 1);
    }

    #[test]
    fn player_title_names_the_file_the_history_and_the_task() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let raw = dir.path().join("Titel A.wav");
        capture_wav(&raw, 7, 5);
        // The list showed “Track A”, the web player reports a different text at the start of
        // the same ID.
        let mut run = finished_run(&track("A"));
        assert_eq!(run.retitle("Titel laut Webplayer"), Some("Titel A".into()));
        app.slot.automatic_recording = Some(run);
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.apply_player_title("A", "Titel A", "Titel laut Webplayer");
        assert_eq!(app.tasks[0].title, "Titel laut Webplayer");
        assert_eq!(task_store::load().unwrap()[0].title, "Titel laut Webplayer");
        app.finish_process_capture(&ctx, Ok(capture(&raw, 12).unwrap()), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        let entry = app
            .history
            .iter()
            .find(|entry| entry.track_id.as_deref() == Some("A"))
            .expect("im Verlauf");
        assert_eq!(entry.title.as_deref(), Some("Titel laut Webplayer"));
        assert_eq!(
            entry.path,
            dir.path().join("Titel laut Webplayer.wav"),
            "Dateiname folgt dem Webplayer"
        );
        assert!(entry.path.is_file());
        assert!(!raw.exists());
        assert!(!app.slot.retitled);
    }

    /// Two recordings of the same track with gaps in different places: the repetition is
    /// filled from the first and is finished with it.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Ein Ablauf von der ersten Aufnahme bis zur reparierten Datei"
    )]
    fn gap_of_the_repeat_is_filled_from_the_first_take() {
        for format in [
            output_folder::OutputFormat::Wav,
            output_folder::OutputFormat::Flac,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = egui::Context::default();
            let mut app = test_app(dir.path());
            app.tasks = vec![track("A")];
            let history_count = app.history.len();
            // Noise with a fixed starting value as music, before silent lead.
            let mut state = 88_172_645_463_325_252_u64;
            let music: Vec<i16> = (0..60_000)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 51) as i16 + 100
                })
                .collect();
            let record = |app: &mut AudioLibraryApp, lead: usize, start: usize| {
                let mut samples = vec![0_i16; lead * 2];
                samples.extend(&music);
                let gap = process_capture::Gap {
                    start: (lead + start) as u64,
                    frames: 480,
                };
                let at = (lead + start) * 2;
                samples[at..at + 960].fill(0);
                for index in 0..128 {
                    samples[at + 960 + index] = music[start * 2 + index];
                }
                let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                let mut bytes =
                    process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
                bytes.extend(data);
                let path = dir.path().join(format!("Lauf {lead}.wav"));
                std::fs::write(&path, bytes).unwrap();
                let mut result = capture(&path, (samples.len() / 2) as u64).unwrap();
                result.warning = Some("Die Prozessaufnahme enthält eine Unterbrechung".into());
                result.gaps_end = Some(gap.start + gap.frames);
                result.gaps = 1;
                result.gap_frames = gap.frames;
                result.gap_list = Some(vec![gap]);
                app.slot.automatic_recording = Some(finished_run(&track("A")));
                app.slot.track_boundary = Some(observed(&track("A")));
                app.slot.recording_format = Some(format);
                app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
                wait_for_output(app, &ctx);
                take_reports()
            };
            record(&mut app, 700, 8_000);
            let first = app.gap_retries.get("A").unwrap().clone();
            assert_eq!(
                first.gaps.as_deref(),
                Some(
                    [process_capture::Gap {
                        start: 8_000,
                        frames: 480
                    }]
                    .as_slice()
                )
            );
            let first_bytes = std::fs::read(&first.path).unwrap();
            app.recording_warning = None;

            let reports = record(&mut app, 300, 20_000);
            assert!(app.tasks.is_empty(), "fertig, im Verlauf");
            assert_eq!(app.history.len(), history_count + 1);
            assert!(app.task_output_notes.is_empty());
            assert!(app.gap_retries.is_empty());
            assert!(app.recording_warning.is_none());
            let outcomes: Vec<_> = app
                .gap_log
                .newest_first()
                .map(|report| (report.repeat, report.outcome.clone()))
                .collect();
            assert_eq!(
                outcomes,
                [
                    (true, gap_log::Outcome::Filled),
                    (false, gap_log::Outcome::Repeated)
                ]
            );
            assert!(reports
                .iter()
                .any(|report| report.contains("gefüllt: 1 Stelle, 544 Frames")));
            assert_eq!(std::fs::read(&first.path).unwrap(), first_bytes);
            let output = app
                .history
                .iter()
                .map(|entry| entry.path.clone())
                .find(|path| path.starts_with(dir.path()))
                .unwrap();
            assert_ne!(output, first.path);
            let stored: Vec<i16> = if format == output_folder::OutputFormat::Flac {
                claxon::FlacReader::open(&output)
                    .unwrap()
                    .samples()
                    .map(|sample| i16::try_from(sample.unwrap()).unwrap())
                    .collect()
            } else {
                wav_samples(&output)
            };
            assert_eq!(stored, music, "jedes Sample des Titels");
        }
    }

    #[test]
    fn clock_mismatch_leaves_the_title_open_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B"].map(track).to_vec();
        app.automatic_session = true;
        app.page = Page::Tasks;
        let abort = |app: &mut AudioLibraryApp, reason| {
            // As in `start_slot_run`, starting the run clears the queued status.
            app.restart_next = None;
            app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
            app.abort_automatic_recording_with_media(
                "Wiedergabe wurde vor dem Titelende unterbrochen",
                Some((Some(reason), None)),
            );
            app.next_unclaimed_task().map(|track| track.id)
        };
        let mismatch = tracks::InterruptionReason::ClockMismatch;
        assert_eq!(abort(&mut app, mismatch), Some("A".into()));
        assert!(app.track_status.contains("einmal neu aufgenommen"));
        assert!(app.automatic_active());
        // The second abort skips the track like any other.
        assert_eq!(abort(&mut app, mismatch), Some("B".into()));
        assert!(!app.track_status.contains("einmal neu aufgenommen"));
        // Other reasons do not repeat.
        app.session_skipped.clear();
        app.clock_retries.clear();
        assert_eq!(
            abort(&mut app, tracks::InterruptionReason::Paused),
            Some("B".into())
        );
        // Without a session or with an existing edition also not.
        app.session_skipped.clear();
        app.automatic_session = false;
        assert_eq!(abort(&mut app, mismatch), Some("B".into()));
        app.session_skipped.clear();
        app.automatic_session = true;
        app.task_outputs
            .insert("A".into(), dir.path().join("A.wav"));
        assert_eq!(abort(&mut app, mismatch), Some("B".into()));
        assert!(app.clock_retries.is_empty());
    }

    #[test]
    fn gap_free_repeat_moves_the_title_to_the_history_and_keeps_the_first_file() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let history_count = app.history.len();
        let first = dir.path().join("erste Aufnahme.wav");
        std::fs::write(&first, b"erster Versuch").unwrap();
        app.gap_retries.insert(
            "A".into(),
            FirstTake {
                path: first.clone(),
                gaps: None,
                silences: Vec::new(),
            },
        );
        app.task_output_notes.insert("A".into(), "Lücke".into());
        let raw = dir.path().join("zweiter.wav");
        capture_wav(&raw, 7, 5);
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(&ctx, Ok(capture(&raw, 12).unwrap()), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        assert!(app.tasks.is_empty(), "fertig, im Verlauf");
        assert_eq!(app.history.len(), history_count + 1);
        assert!(!app.task_output_notes.contains_key("A"));
        assert!(app.gap_retries.is_empty());
        assert_eq!(std::fs::read(&first).unwrap(), b"erster Versuch");
    }

    #[test]
    fn pending_start_waits_for_the_pause_and_gives_up_after_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        app.tasks = vec![track("A")];
        app.session_group = Some(Some("Album X".into()));
        app.slot.playback_state = Some(tracks::PlaybackState::Playing);
        // Within the deadline, the start waits, the group remains selected.
        app.pending_start = Some(PendingStart {
            preferred: Some("A".into()),
            until: std::time::Instant::now() + PAUSE_BEFORE_START,
        });
        app.drive_pending_start(&ctx);
        assert!(app.pending_start.is_some());
        assert_eq!(app.session_group, Some(Some("Album X".into())));
        // After the period without pause: abandoned, with reason.
        app.pending_start.as_mut().unwrap().until = std::time::Instant::now();
        app.drive_pending_start(&ctx);
        assert!(app.pending_start.is_none());
        assert_eq!(app.session_group, None);
        assert!(!app.automatic_active());
        assert!(app
            .track_status
            .contains("nicht innerhalb von 5 s angehalten"));
    }

    #[test]
    fn webplayer_is_paused_after_the_last_task_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Testtitel.wav");
        capture_wav(&path, 7, 5);
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.automatic_session = true;
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        // Measured: The web player plays the next track of his list after the end.
        app.slot.playback_state = Some(tracks::PlaybackState::Playing);
        PAUSE_REQUESTS.with(|count| count.set(0));
        app.finish_process_capture(&ctx, Ok(capture(&path, 12).unwrap()), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        assert!(app.tasks.is_empty());
        assert!(app.slot.automatic_recording.is_none());
        assert!(app.track_status.starts_with("Aufgaben bearbeitet."));
        assert_eq!(PAUSE_REQUESTS.with(std::cell::Cell::get), 1);
    }

    /// Ask the output worker until he is finished.
    fn wait_for_output(app: &mut AudioLibraryApp, ctx: &egui::Context) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.slot.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.slot.conversion.is_none());
    }

    /// Contents of the recording logs of this test thread; emptys the folder.
    fn take_reports() -> Vec<String> {
        let folder = output_folder::app_data_dir()
            .unwrap()
            .join("Aufnahmeprotokolle");
        let mut texts: Vec<String> = std::fs::read_dir(&folder)
            .map(|entries| {
                entries
                    .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
                    .collect()
            })
            .unwrap_or_default();
        texts.sort();
        let _ = std::fs::remove_dir_all(&folder);
        texts
    }

    #[test]
    fn automatic_wav_loses_its_leading_silence_and_gets_a_report() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Testtitel.wav");
        let samples = capture_wav(&path, 7, 5);
        take_reports();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(&ctx, capture(&path, 12), Some(CAPTURE_START));
        assert!(app.slot.conversion.is_some());
        wait_for_output(&mut app, &ctx);
        assert_eq!(wav_samples(&path), samples[14..]);
        // The finished task is now in history, no longer in the list.
        assert!(app.tasks.is_empty());
        assert!(app.task_outputs.is_empty());
        assert!(app
            .history
            .iter()
            .any(|entry| entry.path == path && entry.title.as_deref() == Some("Titel A")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        let reports = take_reports();
        let [report] = reports.as_slice() else {
            panic!("{reports:?}");
        };
        for expected in [
            "Titel-ID: A",
            "Titel: Titel A",
            "Länge der Aufnahme: 12 Frames",
            "Titelstart: Position 0.010 s, empfangen bei Frame 48000 (1.000 s)",
            "Medienzeit 0 laut Rückrechnung: Frame 3 bis 6",
            "Erstes Signal in der Aufnahme: Frame 7 (0.000 s)",
            "Am Anfang entfernt: 7 Frames (0.000 s)",
            "Titelende: Position 10.000 s, empfangen bei Frame 528000 (11.000 s)",
            "Unterbrechung: keine",
        ] {
            assert!(report.contains(expected), "{expected}\n{report}");
        }
        assert!(
            report.contains(&format!("Datei: {}", path.display())),
            "{report}"
        );
    }

    #[test]
    fn automatic_flac_starts_at_the_first_signal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Testtitel.wav");
        let samples = capture_wav(&path, 4, 3);
        take_reports();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        app.finish_process_capture(&ctx, capture(&path, 7), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        let flac = path.with_extension("flac");
        assert!(app.tasks.is_empty());
        assert!(app.history.iter().any(|entry| entry.path == flac));
        let mut reader = claxon::FlacReader::open(&flac).unwrap();
        let decoded: Vec<i16> = reader
            .samples()
            .map(|sample| i16::try_from(sample.unwrap()).unwrap())
            .collect();
        assert_eq!(decoded, samples[8..]);
        let reports = take_reports();
        assert_eq!(reports.len(), 1);
        assert!(
            reports[0].contains("Am Anfang entfernt: 4 Frames"),
            "{}",
            reports[0]
        );
    }

    #[test]
    fn manual_capture_keeps_its_silence_but_gets_a_report() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Webplayer-Aufnahme.wav");
        let samples = capture_wav(&path, 5, 2);
        take_reports();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(&ctx, capture(&path, 7), Some(CAPTURE_START));
        assert!(app.slot.conversion.is_none());
        assert_eq!(wav_samples(&path), samples);
        let reports = take_reports();
        assert_eq!(reports.len(), 1);
        for expected in [
            "Titel-ID: nicht gemeldet",
            "Erstes Signal in der Aufnahme: nicht bekannt",
            "Am Anfang entfernt: nichts",
        ] {
            assert!(reports[0].contains(expected), "{expected}\n{}", reports[0]);
        }
    }

    #[test]
    fn finished_title_is_followed_by_the_next_open_title() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("A.wav");
        std::fs::write(&output, b"A").unwrap();
        let summary = |path: &std::path::Path| {
            Ok(process_loopback::RecordingSummary {
                info: process_loopback::RecordingInfo {
                    path: path.to_path_buf(),
                    sample_rate: 48_000,
                    channels: 2,
                },
                frames: 2,
            })
        };
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B"].map(track).to_vec();
        app.automatic_session = true;
        app.page = Page::Tasks;
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.conversion_warning = Some("Nicht geprüft".into());
        app.finish_recording(summary(&output));
        assert_eq!(app.task_outputs.get("A"), Some(&output));
        let run = app.slot.automatic_recording.as_ref().unwrap();
        assert_eq!(run.track().id, "B");
        assert!(matches!(
            run.phase(),
            automatic_recording::Phase::WaitingForSilence { .. }
        ));
        // The recording does not change sides.
        assert!(app.page == Page::Tasks);
        // Without another open track, the run ends, then the session.
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.automatic_session = true;
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.conversion_warning = Some("Nicht geprüft".into());
        app.finish_recording(summary(&output));
        assert!(app.slot.automatic_recording.is_none());
        app.distribute_tasks();
        assert!(!app.automatic_active());
    }

    #[test]
    fn music_page_shows_the_player_without_recording_controls() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_music(ui));
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        assert!(
            !texts.iter().any(|text| text.starts_with("Platz")),
            "{texts:?}"
        );
        // No more recording is done from here; no luminaire without recording.
        assert!(
            !texts
                .iter()
                .any(|text| text == "Aufnahme" || text == "Stopp" || text == "REC"),
            "{texts:?}"
        );
        assert!(app
            .slot
            .webview_rect
            .is_some_and(|rect| rect.width() > 1000.0));
        app.page = Page::Music;
        assert!(app.slot_shown());
    }

    #[test]
    fn added_title_without_a_loaded_player_is_not_started() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.output_folder = Some(dir.path().to_path_buf());
        app.output_format = Some(output_folder::OutputFormat::Wav);
        app.recognition_enabled = true;
        app.tasks = vec![track("A")];
        app.page = Page::Tasks;
        app.start_automatic_recording(Some("A"));
        assert!(app.slot.automatic_recording.is_none());
        assert!(!app.automatic_session);
        assert!(
            app.track_status
                .starts_with("Automatische Aufnahme nicht gestartet: Webplayer"),
            "{}",
            app.track_status
        );
        assert!(app.page == Page::Tasks);
    }

    #[test]
    fn hidden_webview_is_parked_with_the_same_size() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 60.0), egui::vec2(800.0, 500.0));
        let physical = |bounds: wry::Rect| {
            let wry::dpi::Position::Physical(position) = bounds.position else {
                panic!("physische Lage erwartet");
            };
            let wry::dpi::Size::Physical(size) = bounds.size else {
                panic!("physische Größe erwartet");
            };
            (position.x, position.y, size.width, size.height)
        };
        assert_eq!(
            physical(webview_bounds(rect, 1.5, false)),
            (15, 90, 1200, 750)
        );
        assert_eq!(
            physical(webview_bounds(rect, 1.5, true)),
            (PARKED_X, 90, 1200, 750)
        );
    }

    /// Values from the user tests: Excerpt `30.000 s`, full track `300.327 s` at 5:00 on the
    /// page.
    #[test]
    fn excerpt_aborts_the_run_and_keeps_the_known_length() {
        let dir = tempfile::tempdir().unwrap();
        // Measured preview length was 30.000 s. Full tracks measured 300.327 s and 518.322 s
        // despite displayed durations of 5:00 and 8:42.
        for (known, reported, aborted) in [
            (300.0, 30.0, true),
            (300.0, 300.327, false),
            (522.0, 518.322, false),
        ] {
            let mut app = test_app(dir.path());
            app.tasks = vec![track("A")];
            app.task_durations.insert(track("A").id, known);
            {
                app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
                app.slot
                    .track_sender
                    .send(Ok(tracks::Message::TrackBoundary {
                        boundary: tracks::TrackBoundary::Start,
                        track: track("A"),
                        position: 0.0,
                        duration: reported,
                        reason: None,
                        trigger: None,
                        received_at: None,
                    }))
                    .unwrap();
                app.poll_tracks();
                assert_eq!(
                    app.slot.automatic_recording.is_none(),
                    aborted,
                    "{reported}"
                );
            }
            let kept = app.task_durations.get(&track("A").id).copied().unwrap();
            if aborted {
                assert_eq!(kept, known);
                assert!(app.session_skipped.contains(&track("A").id));
            } else {
                // The stored value remains below 0.5 s deviation, otherwise the length from
                // the web player applies.
                let expected = if (reported - known).abs() < 0.5 {
                    known
                } else {
                    reported
                };
                assert_eq!(kept, expected, "{reported}");
                assert!(!app.session_skipped.contains(&track("A").id));
            }
        }
    }

    #[test]
    fn length_shown_next_to_an_added_title_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.task_durations.clear();
        {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::Add {
                    track: track("A"),
                    duration: Some("5:00".into()),
                    playlist: None,
                    details: None,
                }))
                .unwrap();
            app.poll_tracks();
        }
        assert_eq!(app.task_durations.get(&track("A").id), Some(&300.0));
    }

    #[test]
    fn artist_album_and_year_of_an_added_row_become_task_tags() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.task_tags.clear();
        app.task_tags_path = Some(dir.path().join("task-tags.json"));
        let details = |id: &str, artist: &str| tracks::TrackDetails {
            id: id.into(),
            artist: Some(artist.into()),
            album: Some("Forever Faithless".into()),
            duration: None,
            year: Some("2005".into()),
        };
        // Information about another ID is not taken over.
        for (id, row) in [
            ("A", details("A", "Faithless")),
            ("B", details("X", "Fremd")),
        ] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::Add {
                    track: track(id),
                    duration: None,
                    playlist: None,
                    details: Some(row),
                }))
                .unwrap();
        }
        app.poll_tracks();
        assert_eq!(
            track_about(app.task_tags.get("A")).as_deref(),
            Some("Faithless · Forever Faithless (2005)")
        );
        assert!(!app.task_tags.contains_key("B"));
        let saved = std::fs::read_to_string(dir.path().join("task-tags.json")).unwrap();
        assert!(saved.contains("Faithless"), "{saved}");
    }

    #[test]
    fn artist_and_album_of_the_player_fill_missing_tags_of_the_running_title() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.task_tags.clear();
        app.task_tags_path = Some(dir.path().join("task-tags.json"));
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        let now_playing = |title: &str| tracks::Message::NowPlaying {
            title: Some(title.into()),
            artist: Some("Faithless".into()),
            album: Some("Sunday 8PM".into()),
            artwork: None,
        };
        // Metadata for another track text: nothing taken over.
        app.slot
            .track_sender
            .send(Ok(now_playing("Titel B")))
            .unwrap();
        app.slot
            .track_sender
            .send(Ok(tracks::Message::CurrentTrack {
                track: Some(track("A")),
            }))
            .unwrap();
        app.poll_tracks();
        assert!(app.task_tags.is_empty());
        // The bar and metadata show the running track: information is added, an existing
        // year remains.
        app.task_tags.insert(
            "A".into(),
            task_store::TrackTags {
                artist: None,
                album: None,
                year: Some("1998".into()),
            },
        );
        app.slot
            .track_sender
            .send(Ok(now_playing("Titel A")))
            .unwrap();
        app.poll_tracks();
        assert_eq!(
            track_about(app.task_tags.get("A")).as_deref(),
            Some("Faithless · Sunday 8PM (1998)")
        );
        let saved = std::fs::read_to_string(dir.path().join("task-tags.json")).unwrap();
        assert!(saved.contains("Sunday 8PM"), "{saved}");

        // Cover from the media metadata: only to the track text of the run; an equally large
        // one does not replace the existing one, a larger one already.
        let covers = dir.path().join("covers");
        app.task_covers_dir = Some(covers.clone());
        let sized = |side: u32, shade: u8| {
            let mut bytes = Vec::new();
            image::RgbImage::from_pixel(side, side, image::Rgb([shade; 3]))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Jpeg,
                )
                .unwrap();
            bytes
        };
        let jpeg = |shade: u8| sized(2, shade);
        for (title, shade) in [("Titel B", 1), ("Titel A", 2), ("Titel A", 3)] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::NowPlayingCover {
                    title: title.into(),
                    bytes: jpeg(shade),
                }))
                .unwrap();
            app.poll_tracks();
        }
        assert_eq!(task_store::load_cover(&covers, "A").unwrap(), Some(jpeg(2)));
        for side in [1000, 64] {
            app.take_cover.key = "A".into();
            app.remember_cover("A", &sized(side, 5), "Test");
            assert_eq!(
                task_store::load_cover(&covers, "A").unwrap(),
                Some(sized(1000, 5))
            );
            // Only a new image is loaded into the map.
            assert_eq!(app.take_cover.key.is_empty(), side == 1000);
        }
        // So it also comes in the tags of the file and in the display.
        let tags = app.tags_for(&track("A"));
        let cover = decode_cover(&tags.cover.unwrap()).unwrap();
        assert_eq!(cover.resolution(), [1000, 1000]);
        // Cover from the line of a queued track; unknown IDs not.
        app.tasks.push(track("C"));
        for id in ["C", "X"] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::TrackCover {
                    track: id.into(),
                    bytes: jpeg(4),
                }))
                .unwrap();
        }
        app.poll_tracks();
        assert_eq!(task_store::load_cover(&covers, "C").unwrap(), Some(jpeg(4)));
        assert_eq!(task_store::load_cover(&covers, "X").unwrap(), None);
    }

    #[test]
    fn title_page_fills_only_what_is_missing_and_everything_reaches_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.task_tags.clear();
        app.task_tags_path = Some(dir.path().join("task-tags.json"));
        app.task_covers_dir = Some(dir.path().join("covers"));
        // As if from a tile of search: without any indication.
        app.tasks = vec![track("A")];
        assert!(app.details_missing("A"));
        let page = |id: &str, artist: &str| {
            Ok(tracks::Message::TrackDetails {
                details: tracks::TrackDetails {
                    id: id.into(),
                    artist: Some(artist.into()),
                    album: Some("Oceanborn".into()),
                    duration: None,
                    year: Some("1998".into()),
                },
            })
        };
        // Unquestioned, an answer does not count.
        app.slot.track_sender.send(page("A", "Fremd")).unwrap();
        app.poll_tracks();
        assert!(!app.task_tags.contains_key("A"));

        let now = std::time::Instant::now();
        let asked = app.details_queue.next(["A"].into_iter(), |_| true, now);
        assert_eq!(asked.as_deref(), Some("A"));
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(1000, 1000, image::Rgb([9; 3]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackCover {
                track: "A".into(),
                bytes: jpeg.clone(),
            }))
            .unwrap();
        app.slot.track_sender.send(page("A", "Nightwish")).unwrap();
        app.poll_tracks();
        assert!(!app.details_missing("A"));
        assert!(!app.details_queue.waiting());
        let tags = app.tags_for(&track("A"));
        assert_eq!(tags.artist.as_deref(), Some("Nightwish"));
        assert_eq!(tags.album.as_deref(), Some("Oceanborn"));
        assert_eq!(tags.year.as_deref(), Some("1998"));
        assert_eq!(tags.cover, Some(jpeg));

        // A path with less information does not delete any known ones, and the track page
        // does not replace any.
        app.store_tags(
            "A",
            &tracks::TrackDetails {
                id: "A".into(),
                artist: Some("Andere Schreibweise".into()),
                album: None,
                duration: None,
                year: None,
            },
        );
        app.details_queue.forget(&["A".into()]);
        app.details_queue.next(["A"].into_iter(), |_| true, now);
        app.slot.track_sender.send(page("A", "Nightwish")).unwrap();
        app.poll_tracks();
        assert_eq!(
            track_about(app.task_tags.get("A")).as_deref(),
            Some("Andere Schreibweise · Oceanborn (1998)")
        );
    }

    #[test]
    fn length_played_before_adding_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.task_durations.clear();
        {
            // First played (not yet queued), then added; the page shows an additional 5:00.
            for message in [
                tracks::Message::TrackBoundary {
                    boundary: tracks::TrackBoundary::Start,
                    track: track("A"),
                    position: 0.0,
                    duration: 300.327,
                    reason: None,
                    trigger: None,
                    received_at: None,
                },
                tracks::Message::Add {
                    track: track("A"),
                    duration: Some("5:00".into()),
                    playlist: None,
                    details: None,
                },
            ] {
                app.slot.track_sender.send(Ok(message)).unwrap();
            }
            app.poll_tracks();
        }
        assert_eq!(app.task_durations.get(&track("A").id), Some(&300.327));

        // The playback provided only one excerpt: The display of the page applies.
        let mut app = test_app(dir.path());
        app.task_durations.clear();
        {
            for message in [
                tracks::Message::TrackBoundary {
                    boundary: tracks::TrackBoundary::Start,
                    track: track("B"),
                    position: 0.0,
                    duration: 30.0,
                    reason: None,
                    trigger: None,
                    received_at: None,
                },
                tracks::Message::Add {
                    track: track("B"),
                    duration: Some("5:00".into()),
                    playlist: None,
                    details: None,
                },
            ] {
                app.slot.track_sender.send(Ok(message)).unwrap();
            }
            app.poll_tracks();
        }
        assert_eq!(app.task_durations.get(&track("B").id), Some(&300.0));
    }

    #[test]
    fn playlist_of_an_added_title_is_kept_and_removed_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let path = dir.path().join("task-playlists.json");
        app.task_playlists.clear();
        app.task_playlists_path = Some(path.clone());
        let playlist = |name: Option<&str>| tracks::Playlist {
            id: "340a73f0-6e69-4e35-9b46-a214242451ac".into(),
            name: name.map(str::to_owned),
            source: Some("Überschrift".into()),
            tracks: Vec::new(),
        };
        for (id, list) in [("A", Some(playlist(Some("Sommer")))), ("B", None)] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::Add {
                    track: track(id),
                    duration: None,
                    playlist: list,
                    details: None,
                }))
                .unwrap();
        }
        app.poll_tracks();
        assert_eq!(app.tasks.len(), 2);
        assert_eq!(
            app.task_playlists.get("A").map(String::as_str),
            Some("Sommer")
        );
        assert!(!app.task_playlists.contains_key("B"));
        assert_eq!(
            task_store::load_playlists(&path)
                .unwrap()
                .get("A")
                .map(String::as_str),
            Some("Sommer")
        );
        // Without a displayed name, the playlist ID applies.
        app.remember_playlist(["B".to_owned()], &playlist(None));
        assert_eq!(
            app.task_playlists.get("B").map(String::as_str),
            Some("340a73f0-6e69-4e35-9b46-a214242451ac")
        );
        app.remove_tasks(&["A".to_owned()], false);
        assert!(!app.task_playlists.contains_key("A"));
        assert!(!task_store::load_playlists(&path).unwrap().contains_key("A"));
    }

    #[test]
    fn listening_stays_on_across_titles_until_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let a = track("A");
        let b = track("B");
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_secs(2);
        assert!(!app.mute_wanted());
        let mut run = automatic_recording::Run::new(vec![a.clone()]).unwrap();
        run.add(b.clone());
        app.slot.automatic_recording = Some(run);
        assert!(app.mute_wanted());
        app.listening = true;
        // Before the start of your own track, it remains mute.
        assert!(app.mute_wanted());
        let run = app.slot.automatic_recording.as_mut().unwrap();
        run.capture_started(now);
        assert!(app.mute_wanted());
        let run = app.slot.automatic_recording.as_mut().unwrap();
        assert!(run.start_playback(later));
        assert!(!app.mute_wanted());
        let run = app.slot.automatic_recording.as_mut().unwrap();
        assert!(run.playback_started(&a, later, 10.0));
        assert!(!app.mute_wanted());
        // Track end and change to the next track: mute, but the listening remains on.
        let run = app.slot.automatic_recording.as_mut().unwrap();
        assert!(run.playback_ended(&a));
        assert!(app.mute_wanted());
        let run = app.slot.automatic_recording.as_mut().unwrap();
        assert!(run.advance(later));
        assert!(app.mute_wanted());
        assert!(app.listening);
        // The next own track can be heard again.
        app.slot.automatic_recording = Some(finished_run(&b));
        assert!(app.mute_wanted());
        let mut run = automatic_recording::Run::new(vec![b.clone()]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(later));
        assert!(run.playback_started(&b, later, 10.0));
        app.slot.automatic_recording = Some(run);
        assert!(!app.mute_wanted());
        // Run to the end: nothing silent, the listening remains on.
        app.slot.automatic_recording = None;
        assert!(!app.mute_wanted());
        assert!(!app.listening_now());
        assert!(app.listening);
        // Turned off: the playing track is mute again.
        let mut run = automatic_recording::Run::new(vec![a.clone()]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(later));
        assert!(run.playback_started(&a, later, 10.0));
        app.slot.automatic_recording = Some(run);
        assert!(!app.mute_wanted());
        app.listening = false;
        assert!(app.mute_wanted());
    }

    #[test]
    fn speaker_button_toggles_listening() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        let rect = std::cell::Cell::new(egui::Rect::NOTHING);
        let frame = |app: &mut AudioLibraryApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            discard_output(ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let before = ui.cursor().min;
                    app.render_listen_button(ui);
                    rect.set(egui::Rect::from_min_size(before, egui::vec2(32.0, 22.0)));
                });
            }));
        };
        frame(&mut app, Vec::new());
        // Even without running, the listening can be switched on.
        for (listening, running) in [(true, false), (false, true), (true, true)] {
            app.slot.automatic_recording = running
                .then(|| automatic_recording::Run::new(vec![track("A")]))
                .flatten();
            let pos = rect.get().center();
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(app.listening, listening);
        }
    }

    #[test]
    fn pausing_one_by_one_counts_all_paused_titles() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B", "C"].map(track).to_vec();
        app.toggle_pause("A");
        assert_eq!(
            app.track_status,
            "„Titel A“ pausiert; die automatische Aufnahme überspringt ihn."
        );
        app.toggle_pause("B");
        assert_eq!(
            app.track_status,
            "2 Titel pausiert; die automatische Aufnahme überspringt sie."
        );
        app.toggle_pause("C");
        assert_eq!(
            app.track_status,
            "3 Titel pausiert; die automatische Aufnahme überspringt sie."
        );
    }

    #[test]
    fn english_interface_shows_english_texts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
        crate::i18n::use_for_test(crate::i18n::Language::English);
        app.toggle_pause("A");
        let single = app.track_status.clone();
        app.toggle_pause("B");
        let several = app.track_status.clone();
        app.task_selection = ["C", "D"].map(str::to_owned).into();
        let texts = task_page_texts(&mut app);
        crate::i18n::use_for_test(crate::i18n::Language::German);
        assert_eq!(single, "“Titel A” paused; automatic recording skips it.");
        assert_eq!(several, "2 tracks paused; automatic recording skips them.");
        for label in ["Recordings", "Pause selection (2)", "Remove selection (2)"] {
            assert!(texts.iter().any(|text| text == label), "{texts:?}");
        }
        assert!(
            !texts.iter().any(|text| text.contains("Auswahl")),
            "{texts:?}"
        );
    }

    #[test]
    fn selected_titles_are_paused_and_resumed_together() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let path = dir.path().join("paused.json");
        app.task_paused_path = Some(path.clone());
        app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.task_paused = ["D".to_owned()].into();
        let all = ["A", "B", "C", "D"].map(str::to_owned);

        // The running track A remains, D was already paused.
        app.task_selection = ["B", "C", "D"].map(str::to_owned).into();
        let texts = task_page_texts(&mut app);
        for label in ["Auswahl pausieren (2)", "Auswahl fortsetzen (1)"] {
            assert!(texts.iter().any(|text| text == label), "{texts:?}");
        }
        app.set_paused(&all, true);
        assert_eq!(app.task_paused, ["B", "C", "D"].map(str::to_owned).into());
        assert_eq!(task_store::load_paused(&path).unwrap(), app.task_paused);
        // D was paused before; the status counts every paused track of the list.
        assert_eq!(
            app.track_status,
            "3 Titel pausiert; die automatische Aufnahme überspringt sie."
        );
        assert!(app.next_unclaimed_task().is_none());

        app.set_paused(&all, false);
        assert!(app.task_paused.is_empty());
        assert!(task_store::load_paused(&path).unwrap().is_empty());
        assert_eq!(app.track_status, "3 Titel wieder vorgemerkt.");
        assert_eq!(
            app.next_unclaimed_task().map(|track| track.id),
            Some("B".into())
        );
    }

    #[test]
    fn failed_saving_leaves_every_title_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        // A folder in the location of the file makes saving fail.
        app.task_paused_path = Some(dir.path().to_path_buf());
        app.tasks = ["A", "B"].map(track).to_vec();
        app.task_paused = ["B".to_owned()].into();
        app.set_paused(&["A".to_owned()], true);
        app.set_paused(&["B".to_owned()], false);
        assert_eq!(app.task_paused, ["B".to_owned()].into());
        assert!(app
            .track_status
            .starts_with("Pause konnte nicht gespeichert werden"));
    }

    #[test]
    fn unpausing_without_a_run_says_that_nothing_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.task_paused_path = Some(dir.path().join("paused.json"));
        app.tasks = vec![track("A")];
        app.task_paused = ["A".to_owned()].into();
        app.toggle_pause("A");
        assert!(app.track_status.contains("Es läuft keine Aufnahme"));
        app.toggle_pause("A");
        app.automatic_session = true;
        app.toggle_pause("A");
        assert!(app.track_status.ends_with("wieder vorgemerkt."));
    }

    #[test]
    fn details_from_the_selection_end_up_as_tags_in_the_saved_wav() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let tags_path = dir.path().join("task-tags.json");
        app.task_tags.clear();
        app.task_tags_path = Some(tags_path.clone());
        app.task_covers_dir = Some(dir.path().join("covers"));
        app.tasks = vec![track("A")];
        app.selection_details.insert(
            "A".into(),
            tracks::TrackDetails {
                id: "A".into(),
                artist: Some("Minuit Machine".into()),
                album: Some("Infrarouge".into()),
                year: None,
                duration: Some("4:22".into()),
            },
        );
        let mut cover = Vec::new();
        image::RgbImage::from_pixel(2, 2, image::Rgb([9, 9, 9]))
            .write_to(
                &mut std::io::Cursor::new(&mut cover),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        app.selection_cover_bytes.insert("A".into(), cover.clone());
        app.remember_selection_tags(&["A".to_owned()]);
        assert_eq!(
            task_store::load_tags(&tags_path).unwrap().get("A"),
            Some(&task_store::TrackTags {
                artist: Some("Minuit Machine".into()),
                album: Some("Infrarouge".into()),
                year: None,
            })
        );
        let tags = app.tags_for(&track("A"));
        assert_eq!(tags.title.as_deref(), Some("Titel A"));
        assert_eq!(tags.cover.as_deref(), Some(cover.as_slice()));

        // Saved WAV of the automatic recording.
        let path = dir.path().join("Titel A.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for sample in [1_i16, -1, 2, -2] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        // The tags come into the as yet unpublished file.
        let wav = sealed_at(&path);
        let summary = process_loopback::RecordingSummary {
            info: process_loopback::RecordingInfo {
                path: wav.temp_path().to_path_buf(),
                sample_rate: 48_000,
                channels: 2,
            },
            frames: 2,
        };
        app.finish_capture(&egui::Context::default(), Ok((summary, wav)), None, None);
        let bytes = std::fs::read(&path).unwrap();
        for expected in [
            b"Titel A\0".as_slice(),
            b"Minuit Machine\0",
            b"Infrarouge\0",
            b"APIC",
        ] {
            assert!(
                bytes.windows(expected.len()).any(|w| w == expected),
                "{}",
                String::from_utf8_lossy(expected)
            );
        }
        assert_eq!(wav_samples(&path), [1, -1, 2, -2]);
        // With the task, information and cover disappear.
        app.remove_tasks(&["A".to_owned()], false);
        assert!(app.task_tags.is_empty());
        assert!(!dir.path().join("covers").join("A.jpg").exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn recording_failure_shows_a_warning_in_the_top_bar_of_the_player() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let shown = |app: &mut AudioLibraryApp| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| app.render_top_bar(ui),
            );
            let texts = shown_texts(&output);
            discard_output(output);
            texts
        };
        app.page = Page::Music;
        app.automatic_session = true;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.abort_automatic_recording("Testabbruch");
        // The later reporting of the finished recording does not displace the reason.
        app.show_recording_failure("Diagnose fehlgeschlagen: Folgefehler");
        assert!(app.page == Page::Music);
        let texts = shown(&mut app);
        assert!(
            texts
                .iter()
                .any(|t| t == "Aufnahme abgebrochen: Testabbruch"),
            "{texts:?}"
        );
        // The task list also shows the error and stops.
        app.page = Page::Tasks;
        let texts = shown(&mut app);
        assert!(texts
            .iter()
            .any(|t| t == "Aufnahme abgebrochen: Testabbruch"));
        app.show_recording_failure("Folgefehler");
        assert!(app.page == Page::Tasks);
        // On other pages, the header remains free.
        app.page = Page::History;
        let texts = shown(&mut app);
        assert!(!texts.iter().any(|t| t.starts_with("Aufnahme abgebrochen")));
        // From there it goes as before to the attitudes.
        app.recording_warning = None;
        app.show_recording_failure("Fehler");
        assert!(app.page == Page::Settings);
        assert_eq!(app.recording_warning.as_deref(), Some("Fehler"));
    }

    #[test]
    fn settings_show_the_log_folder_with_its_default() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let shown = |app: &mut AudioLibraryApp| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| app.render_settings(ui),
            );
            let texts = shown_texts(&output);
            discard_output(output);
            texts
        };
        let output = dir.path().join("Ausgabe");
        app.output_folder = Some(output.clone());
        app.log_folder = None;
        let texts = shown(&mut app);
        let default = output.join("log").display().to_string();
        assert!(texts.iter().any(|t| t == "Protokoll"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Log-Ordner"), "{texts:?}");
        assert!(texts.contains(&default), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Vorgabe"), "{texts:?}");
        let custom = dir.path().join("Protokolle");
        app.log_folder = Some(custom.clone());
        let texts = shown(&mut app);
        assert!(
            texts.iter().any(|t| *t == custom.display().to_string()),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t == "Vorgabe"), "{texts:?}");
    }

    #[test]
    fn adding_shows_a_short_notice_in_the_top_bar() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let shown = |app: &mut AudioLibraryApp| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| app.render_top_bar(ui),
            );
            let texts = shown_texts(&output);
            discard_output(output);
            texts
        };
        app.tasks.clear();
        assert!(app.add_tracks([track("A")]));
        assert_eq!(app.notice.as_ref().map(|n| n.1), Some(NoticeKind::Success));
        let texts = shown(&mut app);
        assert!(
            texts.iter().any(|t| t == "Hinzugefügt: Titel A"),
            "{texts:?}"
        );
        assert!(app.add_tracks([track("A")]));
        assert_eq!(
            app.notice.as_ref().map(|n| n.1),
            Some(NoticeKind::Unchanged)
        );
        assert!(app.add_tracks([track("B"), track("C")]));
        assert_eq!(
            app.notice.as_ref().map(|n| n.0.as_str()),
            Some("2 Titel hinzugefügt")
        );
        app.tasks_load_error = Some("kaputt".into());
        assert!(!app.add_tracks([track("D")]));
        assert_eq!(app.notice.as_ref().map(|n| n.1), Some(NoticeKind::Failure));
        let texts = shown(&mut app);
        assert!(
            texts
                .iter()
                .any(|t| t == "Nicht hinzugefügt: Aufgabenliste nicht geladen"),
            "{texts:?}"
        );
        // After expiration, the message disappears.
        if let Some(notice) = &mut app.notice {
            notice.2 -= std::time::Duration::from_secs(NOTICE_SECONDS);
        }
        let texts = shown(&mut app);
        assert!(
            !texts.iter().any(|t| t.starts_with("Nicht hinzugefügt")),
            "{texts:?}"
        );
        assert!(app.notice.is_none());
    }

    #[test]
    fn second_start_while_recording_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.output_folder = Some(dir.path().to_path_buf());
        app.output_format = Some(output_folder::OutputFormat::Wav);
        app.recognition_enabled = true;
        app.tasks = vec![track("A"), track("B")];
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.start_automatic_recording(Some("B"));
        assert!(
            app.track_status.contains(slot_busy()),
            "{}",
            app.track_status
        );
    }

    #[test]
    fn reset_returns_a_task_to_pending_and_keeps_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("Titel.wav");
        std::fs::write(&output, b"x").unwrap();
        let track = tracks::Track {
            id: "A1".into(),
            title: "Titel".into(),
        };
        let failed = tracks::Track {
            id: "B2".into(),
            title: "Anderer".into(),
        };
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![track.clone(), failed.clone()];
        app.task_outputs.clear();
        app.task_outputs.insert(track.id.clone(), output.clone());
        app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
        app.task_errors.insert(
            failed.id.clone(),
            "Wiedergabe wurde nicht angehalten".into(),
        );

        // The running track remains as it is.
        app.slot.automatic_recording = automatic_recording::Run::new(app.tasks.clone());
        app.reset_task(&track.id);
        assert!(app.task_outputs.contains_key(&track.id));
        assert!(app.track_status.contains("gerade aufgenommen"));

        // Any other track can also be reset during the run.
        app.slot.automatic_recording = automatic_recording::Run::new(vec![failed.clone()]);
        app.task_output_notes
            .insert(track.id.clone(), "Lücke".into());
        app.reset_task(&track.id);
        assert!(!app.task_outputs.contains_key(&track.id));
        assert!(!app.task_output_notes.contains_key(&track.id));
        app.slot.automatic_recording = None;
        assert!(output.is_file());
        assert!(dir.path().join("task-outputs.json").is_file());
        app.reset_task(&failed.id);
        assert!(app.task_errors.is_empty());
        assert_eq!(app.tasks.len(), 2);
    }

    #[test]
    fn recognition_button_toggles_directly_and_ignores_stale_detection() {
        let ctx = egui::Context::default();
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let mut rect = egui::Rect::NOTHING;
        let frame = |app: &mut AudioLibraryApp, events: Vec<egui::Event>, rect: &mut egui::Rect| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            discard_output(ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    *rect = app.render_recognition_toggle(ui).rect;
                });
            }));
        };
        frame(&mut app, vec![], &mut rect);
        assert!(app.recognition_enabled);
        for enabled in [false, true, false] {
            let pos = rect.center();
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    &mut rect,
                );
            }
            assert_eq!(app.recognition_enabled, enabled);
            assert!(app.slot.recognition_needs_sync);
            assert!(!app.selection_open);
            app.slot.recognition_needs_sync = false;
            if enabled {
                app.detected_tracks.push(tracks::Track {
                    id: "A1".into(),
                    title: "Testtitel".into(),
                });
            } else {
                assert!(app.detected_tracks.is_empty());
            }
        }
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Detected {
                tracks: vec![tracks::Track {
                    id: "A1".into(),
                    title: "Testtitel".into(),
                }],
            }))
            .unwrap();
        app.poll_tracks();
        assert!(app.detected_tracks.is_empty());
    }

    #[test]
    fn rec_led_shows_label() {
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                AudioLibraryApp::render_rec_led(ui);
            });
        });
        let texts = shown_texts(&output);
        discard_output(output);
        assert_eq!(texts, ["REC"]);
    }

    #[test]
    fn rec_led_blinks_every_two_seconds() {
        assert!(rec_led_lit(0.0));
        assert!(rec_led_lit(0.99));
        assert!(!rec_led_lit(1.0));
        assert!(!rec_led_lit(1.99));
        assert!(rec_led_lit(2.0));
        assert!(!rec_led_lit(13.4));
    }

    #[test]
    fn webplayer_recording_button_requires_recording_profile_and_webview() {
        let ctx = egui::Context::default();
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let mut enabled = true;
        discard_output(ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                enabled = app.render_webplayer_recording_button(ui).enabled();
            });
        }));
        assert!(!enabled);
        assert!(app.slot.process_recording.is_none());
    }

    #[test]
    fn playback_observation_can_be_reset() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.slot
            .track_sender
            .send(Ok(tracks::Message::CurrentTrack {
                track: Some(tracks::Track {
                    id: "B123".into(),
                    title: "Testtitel".into(),
                }),
            }))
            .unwrap();
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Playback {
                state: Some(tracks::PlaybackState::Paused),
            }))
            .unwrap();
        app.poll_tracks();
        assert_eq!(app.slot.playback_state, Some(tracks::PlaybackState::Paused));
        assert_eq!(
            app.slot.current_track.as_ref().map(|track| &*track.id),
            Some("B123")
        );
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Playback { state: None }))
            .unwrap();
        app.slot
            .track_sender
            .send(Ok(tracks::Message::CurrentTrack { track: None }))
            .unwrap();
        app.poll_tracks();
        assert_eq!(app.slot.playback_state, None);
        assert!(app.slot.current_track.is_none());
    }

    #[test]
    fn next_track_preserves_previous_boundary_observation() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.slot.process_recording_started = Some(10_000_000);
        let first = tracks::Track {
            id: "A1".into(),
            title: "Testtitel A".into(),
        };
        let second = tracks::Track {
            id: "B2".into(),
            title: "Testtitel B".into(),
        };
        for (boundary, track, position, received_at) in [
            (tracks::TrackBoundary::Start, first.clone(), 0.0, 20_000_000),
            (tracks::TrackBoundary::End, first, 10.0, 120_000_000),
            (tracks::TrackBoundary::Start, second, 0.0, 130_000_000),
        ] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::TrackBoundary {
                    boundary,
                    track,
                    position,
                    duration: 10.0,
                    reason: None,
                    trigger: None,
                    received_at: Some(received_at),
                }))
                .unwrap();
            app.slot
                .track_sender
                .send(Ok(tracks::Message::CurrentTrack { track: None }))
                .unwrap();
        }
        app.poll_tracks();
        let previous = app.slot.previous_track_boundary.as_ref().unwrap();
        assert_eq!(previous.track.id, "A1");
        assert_eq!(previous.end, Some(10.0));
        assert_eq!(previous.start_received_frame, Some(48_000));
        assert_eq!(previous.end_received_frame, Some(528_000));
        let current = app.slot.track_boundary.as_ref().unwrap();
        assert_eq!(current.track.id, "B2");
        assert_eq!(current.end, None);
    }

    #[test]
    fn completed_observation_uses_final_duration_only_for_matching_track() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let track = tracks::Track {
            id: "A1".into(),
            title: "Testtitel".into(),
        };
        for (boundary, id, duration) in [
            (tracks::TrackBoundary::Start, "A1", 262.1),
            (tracks::TrackBoundary::End, "B2", 300.213),
        ] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::TrackBoundary {
                    boundary,
                    track: tracks::Track {
                        id: id.into(),
                        title: track.title.clone(),
                    },
                    position: 0.0,
                    duration,
                    reason: None,
                    trigger: None,
                    received_at: None,
                }))
                .unwrap();
        }
        app.poll_tracks();
        let observation = app.slot.track_boundary.as_ref().unwrap();
        assert_eq!(observation.duration, 262.1);
        assert_eq!(observation.end, None);

        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::End,
                track,
                position: 262.007,
                duration: 262.007,
                reason: None,
                trigger: None,
                received_at: None,
            }))
            .unwrap();
        app.poll_tracks();
        let observation = app.slot.track_boundary.as_ref().unwrap();
        assert_eq!(observation.duration, 262.007);
        assert_eq!(observation.end, Some(262.007));
    }

    #[test]
    fn media_origin_uses_matching_received_positions() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let track = tracks::Track {
            id: "A1".into(),
            title: "Testtitel".into(),
        };
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::Start,
                track: track.clone(),
                position: 0.016,
                duration: 262.1,
                reason: None,
                trigger: None,
                received_at: None,
            }))
            .unwrap();
        // QPC and positions from `timeupdate` events measured in the web player on
        // 04-12-2026.
        for (position, received_at) in [(0.043, 935_309_250), (0.304, 937_919_930)] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::MediaPosition {
                    track: track.clone(),
                    position,
                    received_at: Some(received_at),
                }))
                .unwrap();
        }
        app.slot
            .track_sender
            .send(Ok(tracks::Message::MediaPosition {
                track: tracks::Track {
                    id: "B2".into(),
                    title: "Anderer Titel".into(),
                },
                position: 0.0,
                received_at: Some(1_000),
            }))
            .unwrap();
        app.poll_tracks();
        assert_eq!(
            app.slot.track_boundary.as_ref().unwrap().media_origin,
            Some(MediaOrigin {
                earliest: 934_879_250,
                latest: 934_879_930,
                samples: 2,
            })
        );
        assert!(MediaOrigin::from_observation(f64::NAN, 1_000).is_none());
        assert!(MediaOrigin::from_observation(-1.0, 1_000).is_none());
        assert!(MediaOrigin::from_observation(1.0, 1_000).is_none());
    }

    #[test]
    fn automatic_abort_keeps_the_reported_media_diagnosis_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("task-aborts.json");
        let track = tracks::Track {
            id: "A1".into(),
            title: "Testtitel".into(),
        };
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.task_aborts_path = Some(path.clone());
        app.task_aborts.clear();

        // The web player observer reports “paused” or “clock_mismatch” regardless of the
        // triggering event.
        for (reason, event, duration, expected) in [
            ("paused", "pause", "10.0", "Wiedergabe angehalten"),
            (
                "clock_mismatch",
                "timeupdate",
                "null",
                "Wiedergabe lief nicht gleichmäßig",
            ),
        ] {
            let now = std::time::Instant::now();
            let mut run = automatic_recording::Run::new(vec![track.clone()]).unwrap();
            run.capture_started(now);
            assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
            assert!(run.playback_started(&track, now, 10.0));
            app.slot.automatic_recording = Some(run);
            let json = format!(
                r#"{{"type":"track_boundary","boundary":"interrupted","track":{{"id":"A1","title":"Testtitel"}},"position":5.0,"duration":10.0,"reason":"{reason}","trigger":{{"event":"{event}","position":5.125,"duration":{duration}}}}}"#
            );
            app.slot
                .track_sender
                .send(Ok(serde_json::from_str(&json).unwrap()))
                .unwrap();
            app.poll_tracks();
            assert!(app.slot.automatic_recording.is_none());
            assert!(app.task_aborts_error.is_none());

            let restored = task_store::load_aborts(&path).unwrap();
            let abort = restored.get(&track.id).unwrap();
            assert_eq!(abort.summary(), expected);
            let details = abort.details(&track.id);
            assert!(details.contains(" UTC"));
            assert!(details.contains("Titel-ID: A1"));
            assert!(details.contains("Position: 5.125 s"));
            assert!(details.contains(&format!("Medienereignis: {event}")));
            if reason != "paused" {
                assert!(details.contains("Dauer: nicht gemeldet"));
                assert!(!details.contains("angehalten"));
            }
        }

        app.reset_task(&track.id);
        assert!(task_store::load_aborts(&path).unwrap().is_empty());
    }

    #[test]
    fn interrupted_track_cannot_be_completed_by_a_late_end_event() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let track = tracks::Track {
            id: "A1".into(),
            title: "Testtitel".into(),
        };
        for (boundary, position) in [
            (tracks::TrackBoundary::Start, 0.0),
            (tracks::TrackBoundary::Interrupted, 5.0),
            (tracks::TrackBoundary::End, 10.0),
        ] {
            app.slot
                .track_sender
                .send(Ok(tracks::Message::TrackBoundary {
                    boundary,
                    track: track.clone(),
                    position,
                    duration: 10.0,
                    reason: (matches!(boundary, tracks::TrackBoundary::Interrupted))
                        .then_some(tracks::InterruptionReason::ClockMismatch),
                    trigger: (matches!(boundary, tracks::TrackBoundary::Interrupted)).then_some(
                        tracks::InterruptionTrigger {
                            event: "timeupdate".into(),
                            position: Some(5.1),
                            duration: Some(11.0),
                        },
                    ),
                    received_at: None,
                }))
                .unwrap();
        }

        app.poll_tracks();
        let observation = app.slot.track_boundary.as_ref().unwrap();
        assert!(observation.interrupted);
        assert_eq!(
            observation.interruption_reason,
            Some(tracks::InterruptionReason::ClockMismatch)
        );
        let trigger = observation.interruption_trigger.as_ref().unwrap();
        assert_eq!(trigger.event, "timeupdate");
        assert_eq!(trigger.position, Some(5.1));
        assert_eq!(trigger.duration, Some(11.0));
        assert_eq!(observation.end, None);

        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::Interrupted,
                track,
                position: 5.0,
                duration: 10.0,
                reason: Some(tracks::InterruptionReason::ClockMismatch),
                trigger: Some(tracks::InterruptionTrigger {
                    event: "invalid event".into(),
                    position: Some(5.0),
                    duration: Some(10.0),
                }),
                received_at: None,
            }))
            .unwrap();
        app.poll_tracks();
        assert!(app
            .slot
            .track_boundary
            .as_ref()
            .unwrap()
            .interruption_trigger
            .is_none());
        assert!(app.track_status.contains("Ungültige Diagnose"));
    }

    #[test]
    fn boundary_receive_time_does_not_cross_recordings() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let track = tracks::Track {
            id: "A1".into(),
            title: "Testtitel".into(),
        };
        assert_eq!(received_frame(Some(20), Some(19)), None);
        assert_eq!(received_frame(None, Some(20)), None);
        app.slot.process_recording_started = Some(10_000_000);
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::Start,
                track: track.clone(),
                position: 0.0,
                duration: 10.0,
                reason: None,
                trigger: None,
                received_at: Some(20_000_000),
            }))
            .unwrap();
        app.poll_tracks();
        app.slot.process_recording_started = Some(30_000_000);
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::End,
                track,
                position: 10.0,
                duration: 10.0,
                reason: None,
                trigger: None,
                received_at: Some(40_000_000),
            }))
            .unwrap();
        app.poll_tracks();
        let observation = app.slot.track_boundary.as_ref().unwrap();
        assert_eq!(observation.start_received_frame, Some(48_000));
        assert_eq!(observation.end_received_frame, None);
    }

    #[test]
    fn failed_process_capture_does_not_finish_a_task_or_publish_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.wav");
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![tracks::Track {
            id: "B123".into(),
            title: "Testtitel".into(),
        }];
        app.slot.process_recording =
            Some(process_loopback::ProcessRecording::start(0, path.clone()).unwrap());
        app.slot.output_target = Some(path.clone());
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.slot.process_recording.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.slot.process_recording.is_none(),
            "Aufnahmearbeiter antwortete nicht: {}",
            app.slot.recording_status
        );
        assert!(app.slot.recording_status.contains("fehlgeschlagen"));
        assert!(app.slot.conversion.is_none());
        assert_eq!(app.tasks.len(), 1);
        assert!(!path.exists());
        assert!(!path.with_extension("flac").exists());
    }

    #[test]
    fn diagnostic_capture_never_starts_conversion_or_completes_a_task() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.wav");
        capture_wav(&path, 1, 2);
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![tracks::Track {
            id: "B123".into(),
            title: "Testtitel".into(),
        }];
        let history_count = app.history.len();
        app.slot.process_diagnostic = true;
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        app.slot.recording_stopping = true;
        app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
        assert!(app
            .slot
            .recording_status
            .contains("Keine FLAC, kein Verlauf"));
        // The diagnostic WAV has started and ended by the user himself.
        assert!(path.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(!app.slot.process_diagnostic);
        assert!(!app.slot.recording_stopping);
        assert!(app.slot.conversion.is_none());
        assert!(app.slot.recording_format.is_none());
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.history.len(), history_count);
        assert!(!path.with_extension("flac").exists());
        app.slot.process_diagnostic = true;
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        app.finish_process_capture(&egui::Context::default(), Err("Lücke".into()), None);
        assert!(app
            .slot
            .recording_status
            .contains("Diagnose fehlgeschlagen: Lücke"));
        assert!(app.slot.recording_format.is_none());
        assert!(app.slot.conversion.is_none());
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.history.len(), history_count);
    }

    #[test]
    fn aborted_capture_is_removed_without_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Titel.wav");
        capture_wav(&path, 1, 2);
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let history_count = app.history.len();
        app.slot.process_aborted = true;
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        app.slot.recording_stopping = true;
        app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
        assert!(app
            .slot
            .recording_status
            .starts_with("Aufnahme abgebrochen"));
        assert!(app
            .slot
            .recording_status
            .contains("die Datei wurde entfernt"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!app.slot.process_aborted);
        assert!(app.slot.recording_format.is_none());
        assert!(app.slot.conversion.is_none());
        assert_eq!(app.history.len(), history_count);
    }

    #[test]
    fn interrupted_process_capture_converts_with_warning_without_completing_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Ungeprueft-Webplayer-Aufnahme.wav");
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for sample in 0..960 {
            writer
                .write_sample(if sample == 0 { 10i16 } else { 0 })
                .unwrap();
        }
        writer.finalize().unwrap();
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![tracks::Track {
            id: "B123".into(),
            title: "Testtitel".into(),
        }];
        let history_count = app.history.len();
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        let ctx = egui::Context::default();
        let captured = process_loopback::checked_summary(process_capture::Captured {
            summary: process_capture::Summary {
                frames: 480,
                reason: process_capture::EndReason::Stopped,
                timeline: process_capture::Report {
                    gaps: 1,
                    gap_frames: 120,
                    gap_span: Some((120, 240)),
                    ..process_capture::Report::default()
                },
                timing: process_capture::CaptureTiming::default(),
                buffer_frames: None,
                mmcss: process_capture::Mmcss::NotTried,
            },
            wav: sealed_at(&path),
        })
        .unwrap();
        app.finish_process_capture(&ctx, Ok(captured), None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.slot.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.slot.conversion.is_none(),
            "Konvertierung antwortete nicht"
        );
        // The tested FLAC contains the same samples; the WAV is discarded.
        assert!(!path.exists());
        assert!(path.with_extension("flac").exists());
        assert!(app.slot.recording_status.contains("Ausgabe:"));
        assert!(app.slot.recording_status.contains("1 Lücken mit 120"));
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.history.len(), history_count);
    }

    #[test]
    fn automatic_capture_converts_and_queues_next_without_claiming_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Ungeprueft - A.wav");
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for value in [10_i16, -10, 0, 0] {
            writer.write_sample(value).unwrap();
        }
        writer.finalize().unwrap();
        let first = tracks::Track {
            id: "A".into(),
            title: "A".into(),
        };
        let second = tracks::Track {
            id: "B".into(),
            title: "B".into(),
        };
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![first.clone(), second.clone()];
        app.task_outputs.clear();
        app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
        let mut run = automatic_recording::Run::new(app.tasks.clone()).unwrap();
        let now = std::time::Instant::now();
        run.capture_started(now);
        assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
        assert!(run.playback_started(&first, now, 10.0));
        assert!(run.playback_ended(&first));
        app.slot.automatic_recording = Some(run);
        app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
        let history_count = app.history.len();
        let result = process_loopback::checked_summary(process_capture::Captured {
            summary: process_capture::Summary {
                frames: 2,
                reason: process_capture::EndReason::Stopped,
                timeline: process_capture::Report::default(),
                timing: process_capture::CaptureTiming::default(),
                buffer_frames: None,
                mmcss: process_capture::Mmcss::NotTried,
            },
            wav: sealed_at(&path),
        });
        let ctx = egui::Context::default();
        app.finish_process_capture(&ctx, result, None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.slot.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.slot.conversion.is_none(),
            "Konvertierung antwortete nicht"
        );
        assert!(path.with_extension("flac").exists());
        assert!(app.slot.recording_status.starts_with("Gespeichert:"));
        // A is finished and wanders into history.
        assert_eq!(app.history.len(), history_count + 1);
        let entry = &app.history[0];
        assert_eq!(entry.title.as_deref(), Some("A"));
        assert_eq!(entry.path, path.with_extension("flac"));
        assert!(entry.note.is_none());
        let left: Vec<_> = app.tasks.iter().map(|track| track.id.as_str()).collect();
        assert_eq!(left, [second.id.as_str()]);
        assert!(
            !task_store::load_outputs(app.task_outputs_path.as_ref().unwrap())
                .unwrap()
                .contains_key(&first.id)
        );
        let run = app.slot.automatic_recording.as_ref().unwrap();
        assert_eq!(run.track().id, second.id);
        assert!(matches!(
            run.phase(),
            automatic_recording::Phase::WaitingForSilence { .. }
        ));
    }

    #[test]
    fn automatic_queue_stops_when_output_status_cannot_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let first = tracks::Track {
            id: "A".into(),
            title: "A".into(),
        };
        let second = tracks::Track {
            id: "B".into(),
            title: "B".into(),
        };
        let mut run = automatic_recording::Run::new(vec![first.clone(), second]).unwrap();
        let now = std::time::Instant::now();
        run.capture_started(now);
        assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
        assert!(run.playback_started(&first, now, 10.0));
        assert!(run.playback_ended(&first));
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.task_outputs.clear();
        app.task_outputs_path = Some(dir.path().to_path_buf());
        app.slot.automatic_recording = Some(run);
        app.slot.conversion_warning = Some("Nicht geprüft".into());
        let output = dir.path().join("output.wav");
        std::fs::write(&output, b"saved output").unwrap();
        app.finish_recording(Ok(process_loopback::RecordingSummary {
            info: process_loopback::RecordingInfo {
                path: output.clone(),
                sample_rate: 48_000,
                channels: 2,
            },
            frames: 2,
        }));
        assert!(app.slot.automatic_recording.is_none());
        assert!(app.task_outputs.is_empty());
        assert!(app
            .slot
            .recording_status
            .contains("konnte nicht gespeichert werden"));
        assert!(output.exists());
    }

    #[test]
    fn automatic_queue_reports_pause_failure_after_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let first = tracks::Track {
            id: "A".into(),
            title: "A".into(),
        };
        let second = tracks::Track {
            id: "B".into(),
            title: "B".into(),
        };
        let now = std::time::Instant::now();
        let mut run = automatic_recording::Run::new(vec![first.clone(), second]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
        assert!(run.playback_started(&first, now, 10.0));
        assert!(run.playback_ended(&first));
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.slot.automatic_recording = Some(run);
        app.task_outputs.clear();
        app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
        app.slot.playback_state = Some(tracks::PlaybackState::Playing);
        app.slot.conversion_warning = Some("Nicht geprüft".into());
        app.finish_recording(Ok(process_loopback::RecordingSummary {
            info: process_loopback::RecordingInfo {
                path: dir.path().join("A.flac"),
                sample_rate: 48_000,
                channels: 2,
            },
            frames: 480,
        }));
        assert!(app.slot.automatic_recording.is_none());
        assert!(app.track_status.contains("Webplayer ist nicht verfügbar"));
        assert!(app.task_outputs.contains_key("A"));
    }

    #[test]
    fn interrupted_wav_is_not_added_to_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Ungeprueft-Webplayer-Aufnahme.wav");
        capture_wav(&path, 1, 2);
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let history_count = app.history.len();
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        let mut result = capture(&path, 3).unwrap();
        result.warning = Some("Eine Lücke".into());
        app.finish_process_capture(&egui::Context::default(), Ok(result), None);
        assert!(app.slot.recording_status.contains("Ausgabe:"));
        assert!(app.slot.recording_status.contains("Eine Lücke"));
        assert!(path.exists());
        assert_eq!(app.history.len(), history_count);
        assert!(app.slot.conversion_warning.is_none());
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Prüft alle Teile der Aufnahme-Karte in einem Bild"
    )]
    fn recording_card_shows_title_time_levels_and_gap_above_a_plain_row() {
        let ctx = egui::Context::default();
        let mut levels = level_view::Levels::default();
        let block = u64::from(process_capture::levels::BLOCK_FRAMES);
        levels.add(
            (0..200)
                .map(|index| process_capture::Level {
                    start: index * block,
                    peak: [0.5, 0.25],
                    rms: [0.2, 0.1],
                })
                .collect(),
            std::time::Instant::now(),
        );
        levels.add_gap(process_capture::Gap {
            start: 100 * block,
            frames: 480,
        });
        let card = RecordingCard {
            title: "Titel",
            cover: None,
            about: Some("Faithless · Album (2005)"),
            time: Some("0:10 / 0:30".into()),
            status: "33 % · Lücke".into(),
            status_color: level_view::FAULT,
            hint: Some("Lücke bei 0:05".into()),
            levels: &levels,
            view: level_view::View {
                base: Some(level_view::Timebase {
                    start_frame: 0,
                    start_seconds: 0.0,
                    end_frame: None,
                }),
                hint: "",
                position: 10.0,
                duration: 30.0,
                broken_at: None,
                live: true,
            },
        };
        let track = tracks::Track {
            id: "A".into(),
            title: "Titel".into(),
        };
        let mut heights = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                AudioLibraryApp::render_recording_card(ui, &card);
                for progress in [None, Some((10.0, 30.0, None))] {
                    let row = AudioLibraryApp::render_task_row(
                        ui,
                        &track,
                        None,
                        (Some(30.0), Some("Faithless · Album (2005)")),
                        progress,
                        None,
                        None,
                    );
                    heights.push(row.rect.height());
                }
            });
        });
        let texts = shown_texts(&output);
        for text in [
            "AUFNAHME",
            "Titel",
            "Faithless · Album (2005)",
            // Line: Track and muted artist, album and year.
            "TitelFaithless · Album (2005)",
            "0:10 / 0:30",
            "33 % · Lücke",
            "0:00",
            "0:15",
            "L",
            "R",
            "−6,0",
            "−12,0",
            "Aufnahme 33 %",
        ] {
            assert!(texts.iter().any(|shown| shown == text), "{text}: {texts:?}");
        }
        // The table shows duration only, without elapsed time.
        assert!(
            !texts.iter().any(|shown| shown.contains("von")),
            "{texts:?}"
        );
        assert_eq!(texts.iter().filter(|shown| *shown == "0:30").count(), 2);
        // The gap is drawn as a red mark.
        let gap_marks = output
            .shapes
            .iter()
            .filter(|clipped| match &clipped.shape {
                egui::Shape::Path(path) => path.fill == level_view::FAULT,
                _ => false,
            })
            .count();
        // Width of the progress filling and the whole line.
        let mut fills = Vec::new();
        let mut frames = 0;
        for clipped in &output.shapes {
            if let egui::Shape::Vec(shapes) = &clipped.shape {
                frames += shapes
                    .iter()
                    .filter(|shape| {
                        matches!(shape, egui::Shape::Rect(rect)
                            if rect.stroke.color == TASK_DONE.gamma_multiply(0.55))
                    })
                    .count();
                let rects: Vec<_> = shapes
                    .iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Rect(rect) => Some(rect),
                        _ => None,
                    })
                    .collect();
                if let (Some(row), Some(fill)) = (
                    rects.first(),
                    rects.iter().find(|rect| rect.fill == TASK_PROGRESS),
                ) {
                    fills.push((fill.rect.width(), row.rect.width()));
                }
            }
        }
        discard_output(output);
        assert_eq!(gap_marks, 1);
        // The running line does not fill; it has a frame.
        assert!(fills.is_empty(), "{fills:?}");
        assert_eq!(frames, 1);
        // Running and other lines are the same height: only one line of text.
        assert!((heights[1] - heights[0]).abs() < 0.5, "{heights:?}");
    }

    /// Texts of the task page.
    fn task_page_texts(app: &mut AudioLibraryApp) -> Vec<String> {
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        texts
    }

    #[test]
    fn level_card_stays_and_shows_the_last_recorded_title() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.tasks.clear();
        let has = |texts: &[String], text: &str| texts.iter().any(|shown| shown == text);
        let texts = task_page_texts(&mut app);
        assert!(has(&texts, "Noch keine Aufnahme"), "{texts:?}");
        assert!(has(&texts, "Keine aktiven Aufgaben"));

        app.slot.take = take::Take {
            title: "Letzter Titel".into(),
            base: Some(level_view::Timebase {
                start_frame: 0,
                start_seconds: 0.0,
                end_frame: None,
            }),
            position: 65.0,
            duration: 200.0,
            ..Default::default()
        };
        app.slot.take.end = take::End::Saved;
        for tasks in [Vec::new(), vec![track("A")]] {
            app.tasks = tasks;
            let texts = task_page_texts(&mut app);
            for text in [
                "ZULETZT AUFGENOMMEN",
                "Letzter Titel",
                "3:20",
                "gespeichert",
            ] {
                assert!(has(&texts, text), "{text}: {texts:?}");
            }
            assert!(!has(&texts, "AUFNAHME"));
        }
        // A gap and a break can be seen in the condition.
        app.slot.take.levels.add_gap(process_capture::Gap {
            start: 48_000,
            frames: 480,
        });
        assert!(has(&task_page_texts(&mut app), "gespeichert · Lücke"));
        app.slot.take.end = take::End::Recording;
        app.slot.take.break_off("Wiedergabe unterbrochen");
        let card = app.recording_card();
        assert_eq!(card.status, "Fehler");
        assert_eq!(card.hint.as_deref(), Some("Wiedergabe unterbrochen"));
        assert_eq!(card.view.broken_at, Some(65.0));
    }

    #[test]
    fn cover_of_the_shown_title_is_found_late_and_stays_until_the_next_title() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        let covers = dir.path().join("covers");
        app.task_covers_dir = Some(covers.clone());
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(256, 256, image::Rgb([200, 30, 30]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        app.slot.take.title = "A".into();
        app.slot.take.track_id = Some("A".into());
        app.update_take_cover(&ctx);
        assert!(app.recording_card().cover.is_none());

        // The web player reports the image only after the track start.
        task_store::save_cover(&covers, "A", &jpeg).unwrap();
        app.update_take_cover(&ctx);
        assert!(app.take_cover.texture.is_none(), "nicht bei jedem Bild");
        app.take_cover.next_check = None;
        app.update_take_cover(&ctx);
        assert!(app.recording_card().cover.is_some());

        // After saving, the task together with the image file disappears.
        task_store::remove_cover(&covers, "A").unwrap();
        app.take_cover.next_check = None;
        app.update_take_cover(&ctx);
        assert!(app.recording_card().cover.is_some());

        // The next track never shows the cover of the previous one.
        app.slot.take.track_id = Some("B".into());
        app.update_take_cover(&ctx);
        assert!(app.recording_card().cover.is_none());

        // After the app launch, the image comes out of the file; a defective one leaves the
        // field empty.
        app.slot.take = take::Take {
            title: "C".into(),
            cover: Some(jpeg),
            ..Default::default()
        };
        app.update_take_cover(&ctx);
        assert!(app.recording_card().cover.is_some());
        app.slot.take = take::Take {
            title: "D".into(),
            cover: Some(vec![0xFF, 0xD8]),
            ..Default::default()
        };
        app.update_take_cover(&ctx);
        assert!(app.recording_card().cover.is_none());
    }

    #[test]
    fn gaps_of_a_lost_recording_stay_in_the_diagnosis() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks.clear();
        app.show_task_diagnostics = true;
        let has = |texts: &[String], part: &str| texts.iter().any(|text| text.contains(part));
        assert!(has(
            &task_page_texts(&mut app),
            "Keine Lücke in der Musik erkannt."
        ));
        app.slot.take = take::Take {
            title: "Abgebrochen".into(),
            base: Some(level_view::Timebase {
                start_frame: 48_000,
                start_seconds: 0.0,
                end_frame: None,
            }),
            ..Default::default()
        };
        app.slot.take.levels.add_gap(process_capture::Gap {
            start: 48_000 * 4,
            frames: 480,
        });
        app.slot.process_aborted = true;
        app.finish_process_capture(&ctx, Err("verworfen".into()), Some(CAPTURE_START));
        let texts = task_page_texts(&mut app);
        assert!(
            has(&texts, "bei etwa 0:03,000 im Titel · 10 ms Stille"),
            "{texts:?}"
        );
        assert!(has(
            &texts,
            "Nicht behoben: Die Aufnahme wurde abgebrochen und verworfen"
        ));
    }

    #[test]
    fn loaded_take_never_replaces_a_newer_recording() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let loaded = |title: &str| take::Take {
            title: title.into(),
            end: take::End::Saved,
            ..Default::default()
        };
        let deliver = |app: &mut AudioLibraryApp, result| {
            let (sender, receiver) = std::sync::mpsc::channel();
            app.last_take = Some(receiver);
            app.poll_last_take();
            assert!(app.last_take.is_some(), "noch nicht gelesen");
            sender.send(result).unwrap();
            app.poll_last_take();
            assert!(app.last_take.is_none());
        };
        deliver(&mut app, Err("nicht lesbar".into()));
        assert_eq!(app.slot.take.title, "");
        deliver(&mut app, Ok(Some(loaded("aus der Datei"))));
        assert_eq!(app.slot.take.title, "aus der Datei");
        app.slot.take = loaded("gerade aufgenommen");
        deliver(&mut app, Ok(Some(loaded("aus der Datei"))));
        assert_eq!(app.slot.take.title, "gerade aufgenommen");
    }

    #[test]
    fn take_keeps_the_recorded_title_when_the_player_moves_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let started = app.slot.process_recording_started;
        assert_eq!(started, None);
        app.slot.process_recording_started = Some(CAPTURE_START);
        app.slot.take.track_id = Some("A".into());
        let mut ended = observed(&track("A"));
        ended.capture_started = Some(CAPTURE_START);
        let mut next = observed(&track("B"));
        next.capture_started = Some(CAPTURE_START);
        // The web player has already started the next track.
        app.slot.previous_track_boundary = Some(ended);
        app.slot.track_boundary = Some(next);
        assert_eq!(app.slot.observed_take().unwrap().track.id, "A");
        // A diagnosis recording follows the running track.
        app.slot.take.track_id = None;
        assert_eq!(app.slot.observed_take().unwrap().track.id, "B");
        // Observations from an earlier recording do not count.
        app.slot.process_recording_started = Some(CAPTURE_START + 1);
        assert!(app.slot.observed_take().is_none());
    }

    #[test]
    fn report_describes_the_recorded_title_when_the_next_one_has_started() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        let mut next = observed(&track("B"));
        next.duration = 214.7;
        next.end = None;
        app.slot.previous_track_boundary = Some(observed(&track("A")));
        app.slot.track_boundary = Some(next);
        let report = app.capture_report(Some(CAPTURE_START));
        assert_eq!(report.track_id.as_deref(), Some("A"));
        assert_eq!(report.duration, Some(10.0));
        assert_eq!(report.end.and_then(|end| end.received_frame), Some(528_000));
        // Without observations for the recorded track, omit boundaries from other tracks.
        app.slot.previous_track_boundary = None;
        let report = app.capture_report(Some(CAPTURE_START));
        assert_eq!(report.track_id.as_deref(), Some("A"));
        assert!(report.start.is_none() && report.duration.is_none());
        // Outside of a run, the running track applies.
        app.slot.automatic_recording = None;
        let report = app.capture_report(Some(CAPTURE_START));
        assert_eq!(report.track_id.as_deref(), Some("B"));
    }

    /// Control 1000 with forward and quiet on `holes`.
    fn tone_with_holes(lead: usize, holes: &[process_capture::Gap]) -> Vec<u8> {
        let mut samples = vec![0_i16; lead * 2];
        samples.extend(std::iter::repeat_n(1000_i16, 96_000 * 2));
        for hole in holes {
            let at = hole.start as usize * 2;
            samples[at..at + hole.frames as usize * 2].fill(0);
        }
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut bytes = process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
        bytes.extend(data);
        bytes
    }

    #[test]
    fn silence_found_in_the_content_is_repeated_once_and_accepted_if_it_belongs_there() {
        let hole = |lead: u64, at: u64| process_capture::Gap {
            start: lead + at,
            frames: 960,
        };
        // Second recording: same location, another location.
        for (second_at, belongs) in [(30_000, true), (60_000, false)] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = egui::Context::default();
            let mut app = test_app(dir.path());
            app.tasks = vec![track("A")];
            let record = |app: &mut AudioLibraryApp, lead: u64, at: u64| {
                let hole = hole(lead, at);
                let path = dir.path().join(format!("Lauf {lead}.wav"));
                std::fs::write(&path, tone_with_holes(lead as usize, &[hole])).unwrap();
                let mut result = capture(&path, lead + 96_000).unwrap();
                result.silences = vec![hole];
                app.slot.take = take::Take::default();
                app.slot.automatic_recording = Some(finished_run(&track("A")));
                app.slot.track_boundary = Some(observed(&track("A")));
                app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
                app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
                wait_for_output(app, &ctx);
                take_reports()
            };
            let reports = record(&mut app, 700, 30_000);
            assert!(
                reports
                    .iter()
                    .any(|text| text.contains("bei 0.625 s 20 ms")),
                "{reports:?}"
            );
            assert_eq!(
                app.gap_retries.get("A").unwrap().silences,
                [hole(0, 30_000)]
            );
            assert!(app
                .task_output_notes
                .get("A")
                .unwrap()
                .starts_with("Die Rohaufnahme hat 1 Lücke mit zusammen 20 ms Stille"));
            assert_eq!(app.slot.take.end, take::End::Saved);

            let outcomes = |app: &AudioLibraryApp| -> Vec<gap_log::Outcome> {
                app.gap_log
                    .newest_first()
                    .map(|report| report.outcome.clone())
                    .collect()
            };
            assert_eq!(outcomes(&app), [gap_log::Outcome::Repeating]);
            app.show_task_diagnostics = true;
            let texts = task_page_texts(&mut app);
            assert!(
                texts.iter().any(|text| text.contains(
                    "bei 0:00,625 (Frame 30000 der Datei) · 20 ms Stille · am Inhalt erkannt"
                )),
                "{texts:?}"
            );

            record(&mut app, 300, second_at);
            assert_eq!(app.tasks.is_empty(), belongs, "Stelle {second_at}");
            let outcomes = outcomes(&app);
            if belongs {
                assert_eq!(outcomes, [gap_log::Outcome::PartOfTitle]);
            } else {
                // Uniform tone: The offset is not clear.
                assert_eq!(outcomes.len(), 2);
                assert!(outcomes
                    .iter()
                    .all(|outcome| matches!(outcome, gap_log::Outcome::Unrepaired(_))));
            }
            // Even with an empty task list, the report remains accessible.
            let texts = task_page_texts(&mut app);
            let expected = if belongs {
                "Kein Fehler: "
            } else {
                "Nicht behoben: "
            };
            assert!(
                texts.iter().any(|text| text.starts_with(expected)),
                "{texts:?}"
            );
        }
    }

    #[test]
    fn silence_after_the_reported_end_is_no_fault() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_app(dir.path());
        let silence = process_capture::Gap {
            start: 1_000,
            frames: 480,
        };
        let report = |received_frame| recording_report::Report {
            end: Some(recording_report::Mark {
                position: 0.0,
                received_frame,
            }),
            ..Default::default()
        };
        let kept = |frame| app.unexpected_silences(vec![silence], None, &report(frame));
        assert_eq!(kept(Some(1_481)), (vec![silence], false));
        assert_eq!(kept(Some(1_480)), (Vec::new(), false));
        assert_eq!(kept(None), (vec![silence], false));
    }

    #[test]
    fn only_gaps_behind_the_cut_off_silence_are_repaired() {
        let gap = |start, frames| process_capture::Gap { start, frames };
        let gaps = [gap(100, 480), gap(600, 480), gap(5_000, 480)];
        assert_eq!(in_music(&gaps, Some(1_000)), gaps[1..]);
        assert_eq!(in_music(&gaps, Some(1_080)), gaps[2..]);
        assert_eq!(in_music(&gaps, None), gaps);
    }

    #[test]
    fn track_about_joins_artist_album_and_year_that_are_known() {
        let tags =
            |artist: Option<&str>, album: Option<&str>, year: Option<&str>| task_store::TrackTags {
                artist: artist.map(str::to_owned),
                album: album.map(str::to_owned),
                year: year.map(str::to_owned),
            };
        assert_eq!(
            track_about(Some(&tags(
                Some("Faithless"),
                Some("Forever Faithless"),
                Some("2005")
            ))),
            Some("Faithless · Forever Faithless (2005)".into())
        );
        assert_eq!(
            track_about(Some(&tags(Some("Faithless"), None, Some("2005")))),
            Some("Faithless · 2005".into())
        );
        assert_eq!(
            track_about(Some(&tags(None, Some("Album"), None))),
            Some("Album".into())
        );
        assert_eq!(track_about(Some(&tags(Some(" "), None, None))), None);
        assert_eq!(track_about(None), None);
    }

    fn shown_texts(output: &egui::FullOutput) -> Vec<String> {
        fn collect(shape: &egui::Shape, texts: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, texts);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        texts
    }

    fn log_entry(level: app_log::Level, area: app_log::Area, text: &str) -> app_log::Entry {
        app_log::Entry {
            utc_ms: 1_798_720_496_789,
            level,
            area,
            text: text.into(),
        }
    }

    const LOG_CENTER: egui::Pos2 = egui::pos2(450.0, 250.0);

    fn wheel_down() -> egui::Event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Draws an image of the log at input time `time` (seconds).
    fn log_frame(
        ctx: &egui::Context,
        book: &mut app_log::Logbook,
        time: f64,
        mut events: Vec<egui::Event>,
    ) {
        events.insert(0, egui::Event::PointerMoved(LOG_CENTER));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 400.0),
            )),
            time: Some(time),
            predicted_dt: 1.0 / 60.0,
            events,
            ..Default::default()
        };
        discard_output(ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| AudioLibraryApp::render_log(ui, book));
        }));
    }

    /// Draws the log for a while from `from`; in the second image, the mouse wheel rotates
    /// over the list when `wheel` is set.
    fn scroll_log(ctx: &egui::Context, book: &mut app_log::Logbook, from: f64, wheel: bool) {
        for frame in 0..40_u32 {
            let events = if wheel && frame == 1 {
                vec![wheel_down()]
            } else {
                Vec::new()
            };
            log_frame(ctx, book, from + f64::from(frame) / 60.0, events);
        }
    }

    fn log_context() -> egui::Context {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        ctx
    }

    fn long_logbook() -> app_log::Logbook {
        let mut book = app_log::Logbook::new();
        for index in 0..200 {
            book.push(log_entry(
                app_log::Level::Info,
                app_log::Area::App,
                &format!("Meldung {index}"),
            ));
        }
        book
    }

    #[test]
    fn mouse_wheel_scrolls_the_log_and_stops_following() {
        let ctx = log_context();
        let mut book = long_logbook();
        assert!(book.follow);
        scroll_log(&ctx, &mut book, 0.0, true);
        assert!(!book.follow);
        assert!(book.follow_paused_at.is_some());
    }

    #[test]
    fn log_keeps_following_without_scrolling() {
        let ctx = log_context();
        let mut book = long_logbook();
        scroll_log(&ctx, &mut book, 0.0, false);
        assert!(book.follow);
    }

    #[test]
    fn follow_returns_after_ten_idle_seconds() {
        let ctx = log_context();
        let mut book = long_logbook();
        scroll_log(&ctx, &mut book, 0.0, true);
        let last = book.follow_paused_at.unwrap();
        log_frame(&ctx, &mut book, last + 9.9, Vec::new());
        assert!(!book.follow);
        log_frame(&ctx, &mut book, last + 10.0, Vec::new());
        assert!(book.follow);
        assert_eq!(book.follow_paused_at, None);
    }

    #[test]
    fn operating_the_log_restarts_the_idle_time() {
        let ctx = log_context();
        let mut book = long_logbook();
        scroll_log(&ctx, &mut book, 0.0, true);
        let last = book.follow_paused_at.unwrap();
        log_frame(&ctx, &mut book, last + 5.0, vec![wheel_down()]);
        log_frame(&ctx, &mut book, last + 12.0, Vec::new());
        assert!(!book.follow);
        let press = |pressed| egui::Event::PointerButton {
            pos: LOG_CENTER,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        log_frame(&ctx, &mut book, last + 13.0, vec![press(true)]);
        log_frame(&ctx, &mut book, last + 13.1, vec![press(false)]);
        log_frame(&ctx, &mut book, last + 22.9, Vec::new());
        assert!(!book.follow);
        log_frame(&ctx, &mut book, last + 23.1, Vec::new());
        assert!(book.follow);
    }

    #[test]
    fn follow_switched_off_by_hand_stays_off() {
        let ctx = log_context();
        let mut book = long_logbook();
        book.follow = false;
        log_frame(&ctx, &mut book, 0.0, Vec::new());
        log_frame(&ctx, &mut book, 60.0, Vec::new());
        assert!(!book.follow);
        assert_eq!(book.follow_paused_at, None);
    }

    #[test]
    fn log_view_shows_newest_first_and_follows_filters() {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut book = app_log::Logbook::new();
        book.push(log_entry(
            app_log::Level::Info,
            app_log::Area::Recording,
            "Aufnahme beendet",
        ));
        book.push(log_entry(
            app_log::Level::Debug,
            app_log::Area::Recognition,
            "Titelgrenze Start",
        ));
        let render = |book: &mut app_log::Logbook| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 400.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| AudioLibraryApp::render_log(ui, book));
            });
            let texts = shown_texts(&output);
            discard_output(output);
            let row = |needle: &str| {
                texts
                    .iter()
                    .flat_map(|text| text.lines())
                    .position(|text| text.contains(needle))
            };
            (row("Aufnahme beendet"), row("Titelgrenze Start"))
        };
        let (older, newer) = render(&mut book);
        // The last added message is at the top.
        assert!(newer.zip(older).is_some_and(|(newer, older)| newer < older));
        book.show_debug = false;
        let (older, newer) = render(&mut book);
        assert!(older.is_some() && newer.is_none());
        book.show_debug = true;
        book.area = Some(app_log::Area::Recognition);
        let (older, newer) = render(&mut book);
        assert!(older.is_none() && newer.is_some());
        book.area = None;
        book.clear();
        assert_eq!(render(&mut book), (None, None));
    }

    #[test]
    fn long_log_messages_wrap_at_the_window_width() {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut book = app_log::Logbook::new();
        let path = "C:\\Musik\\".to_owned() + &"Ordner".repeat(40) + "\\Titel.wav";
        book.push(log_entry(
            app_log::Level::Info,
            app_log::Area::Output,
            &format!("Umgewandelt: {path} und noch einige Wörter dahinter"),
        ));
        let width = 420.0;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .show(ui, |ui| AudioLibraryApp::render_log(ui, &mut book));
            },
        );
        fn find(shape: &egui::Shape, found: &mut Vec<std::sync::Arc<egui::Galley>>) {
            match shape {
                egui::Shape::Text(text) if text.galley.text().contains("Umgewandelt") => {
                    found.push(text.galley.clone());
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| find(shape, found)),
                _ => {}
            }
        }
        let mut galleys = Vec::new();
        for clipped in &output.shapes {
            find(&clipped.shape, &mut galleys);
        }
        discard_output(output);
        let galley = galleys.first().expect("Meldung wird angezeigt");
        // The path without spaces also breaks over; nothing reaches over the edge.
        assert!(galley.rows.len() >= 3, "{} Zeilen", galley.rows.len());
        assert!(galley.size().x <= width, "Breite {}", galley.size().x);
    }

    #[test]
    fn log_pin_switches_window_level_in_both_directions() {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut pinned = false;
        let render = |pinned: &mut bool, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    AudioLibraryApp::render_log_title_bar(ui, pinned, |pinned| {
                        if pinned {
                            egui::WindowLevel::AlwaysOnTop
                        } else {
                            egui::WindowLevel::Normal
                        }
                    });
                },
            );
            output.textures_delta.clear();
            output
        };
        let first = render(&mut pinned, Vec::new());
        let position = first
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if matches!(text.galley.text(), "\u{e718}" | "•") => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap();
        for expected in [egui::WindowLevel::AlwaysOnTop, egui::WindowLevel::Normal] {
            let mut events = vec![egui::Event::PointerMoved(position)];
            events.extend([true, false].map(|pressed| egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
            let output = render(&mut pinned, events);
            assert_eq!(pinned, expected == egui::WindowLevel::AlwaysOnTop);
            assert!(output.viewport_output.values().any(|viewport| {
                viewport.commands.iter().any(|command| {
                    matches!(command, egui::ViewportCommand::WindowLevel(level) if *level == expected)
                })
            }));
        }
    }

    #[test]
    fn log_secondary_click_copies_selection_once() {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut book = app_log::Logbook::new();
        book.push(log_entry(
            app_log::Level::Info,
            app_log::Area::App,
            "Einträge prüfen",
        ));
        let render = |book: &mut app_log::Logbook, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .show(ui, |ui| AudioLibraryApp::render_log(ui, book));
                },
            );
            output.textures_delta.clear();
            output
        };
        let first = render(&mut book, Vec::new());
        let position = first
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().contains("Einträge prüfen") => {
                    Some(text.pos + egui::vec2(5.0, text.galley.size().y / 2.0))
                }
                _ => None,
            })
            .unwrap();
        let click = |button| {
            let mut events = vec![egui::Event::PointerMoved(position)];
            events.extend([true, false].map(|pressed| egui::Event::PointerButton {
                pos: position,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
            events
        };
        let _ = render(&mut book, click(egui::PointerButton::Primary));
        let _ = render(
            &mut book,
            vec![egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
        );
        let expected = book.visible_text(app_log::local_clock);
        book.push(log_entry(
            app_log::Level::Info,
            app_log::Area::App,
            "Neu eingetroffene Meldung",
        ));
        // With a real mouse, pressing and letting go arrive in separate frames; egui resets
        // the selection when pressing.
        let [press, release] = click(egui::PointerButton::Secondary)
            .into_iter()
            .partition::<Vec<_>, _>(|event| {
                !matches!(event, egui::Event::PointerButton { pressed: false, .. })
            })
            .into();
        let pressed = render(&mut book, press);
        let copy = render(&mut book, release);
        assert!([pressed, copy].iter().any(|output| output
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText(expected.clone()))));
        let repeat = render(&mut book, click(egui::PointerButton::Secondary));
        assert!(!repeat
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::CopyText(_))));
        assert!(shown_texts(&repeat)
            .iter()
            .any(|text| text.contains("Neu eingetroffene Meldung")));
    }

    #[test]
    fn open_log_window_shows_messages_from_other_threads() {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let (sender, receiver) = std::sync::mpsc::channel();
        app.logbook.attach(receiver);
        app.logbook.open = true;
        std::thread::spawn(move || {
            sender
                .send(log_entry(
                    app_log::Level::Info,
                    app_log::Area::Output,
                    "Meldung aus einem Arbeitsthread",
                ))
                .unwrap();
        })
        .join()
        .unwrap();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        // Without renderers for more windows, egui embeds the log as a window; a new window
        // remains invisible in the first image as long as egui measures its size.
        let mut texts = Vec::new();
        for _ in 0..2 {
            let output = ctx.run_ui(input.clone(), |ui| {
                eframe::App::ui(&mut app, ui, &mut frame);
            });
            texts = shown_texts(&output);
            discard_output(output);
        }
        assert_eq!(app.logbook.len(), 1);
        assert!(app.logbook.open);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("Meldung aus einem Arbeitsthread")),
            "{texts:?}"
        );
    }

    #[test]
    fn tasks_use_full_width_single_line_rows() {
        for width in [500.0, 1200.0] {
            let ctx = egui::Context::default();
            AudioLibraryApp::configure_style(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 400.0),
                )),
                ..Default::default()
            };
            let track = tracks::Track {
                id: "A1".into(),
                title: "Langer Titel ".repeat(80),
            };
            discard_output(ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let available = ui.available_width();
                    let first = AudioLibraryApp::render_task_row(
                        ui,
                        &track,
                        None,
                        (Some(300.0), None),
                        None,
                        None,
                        None,
                    )
                    .rect;
                    let second = AudioLibraryApp::render_task_row(
                        ui,
                        &track,
                        None,
                        (None, None),
                        Some((83.0, 475.88, None)),
                        Some("x"),
                        None,
                    )
                    .rect;
                    assert!((first.width() - available).abs() < 1.0, "{first:?}");
                    assert!((second.width() - available).abs() < 1.0, "{second:?}");
                    assert!(first.height() < 50.0, "{first:?}");
                    assert!(second.top() >= first.bottom(), "{first:?} {second:?}");
                });
            }));
        }
    }

    #[test]
    fn durations_are_kept_only_for_queued_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("task-durations.json");
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks.clear();
        app.task_durations.clear();
        app.task_durations_path = Some(path.clone());
        app.selection_details.insert(
            "A1".into(),
            tracks::TrackDetails {
                id: "A1".into(),
                artist: None,
                album: None,
                year: None,
                duration: Some("5:00".into()),
            },
        );
        let track = |id: &str| tracks::Track {
            id: id.into(),
            title: format!("Titel {id}"),
        };
        // The task list itself is not stored here.
        app.tasks = vec![track("A1"), track("B2")];
        app.remember_durations([
            ("A1".to_owned(), 300.0),
            ("C3".to_owned(), 120.0),
            ("B2".to_owned(), f64::NAN),
        ]);
        assert_eq!(app.task_durations.get("A1"), Some(&300.0));
        assert_eq!(app.task_durations.len(), 1);
        app.remember_durations([("B2".to_owned(), 475.88)]);
        let saved = task_store::load_durations(&path).unwrap();
        assert_eq!(saved.get("B2"), Some(&475.88));
        assert_eq!(saved.len(), 2);
    }

    #[test]
    fn task_row_diagnosis_stays_inside_the_row() {
        // As in the task list: checkmarks and buttons are on the left in a horizontal line,
        // the task row fills the rest. The reason for discontinuation is on the right of the
        // same line.
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 400.0),
            )),
            ..Default::default()
        };
        let track = tracks::Track {
            id: "A1".into(),
            title: "God Is a DJ".into(),
        };
        discard_output(ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let right = ui.max_rect().right();
                ui.horizontal(|ui| {
                    let _ = ui.button("Entfernen");
                    let row = AudioLibraryApp::render_task_row(
                        ui,
                        &track,
                        None,
                        (Some(300.0), None),
                        None,
                        None,
                        Some(("Vom Benutzer abgebrochen", "Einzelheiten")),
                    )
                    .rect;
                    assert!(row.right() <= right + 1.0, "{row:?} rechts von {right}");
                    assert!(
                        row.height() < 50.0,
                        "Abbruchgrund in zweiter Zeile: {row:?}"
                    );
                });
                ui.horizontal(|ui| {
                    let _ = ui.button("Entfernen");
                    let row = AudioLibraryApp::render_task_row(
                        ui,
                        &track,
                        None,
                        (Some(300.0), None),
                        Some((14.0, 300.0, None)),
                        None,
                        None,
                    )
                    .rect;
                    assert!(row.right() <= right + 1.0, "{row:?} rechts von {right}");
                });
            });
        }));
    }

    /// Mono WAV with `samples` under a temporary name, Target `destination`.
    fn sealed_mono(destination: &std::path::Path, samples: &[i16]) -> process_capture::SealedWav {
        let mut writer = hound::WavWriter::create(
            destination,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for &sample in samples {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        sealed_at(destination)
    }

    fn mono_summary(wav: &process_capture::SealedWav) -> process_loopback::RecordingSummary {
        process_loopback::RecordingSummary {
            info: process_loopback::RecordingInfo {
                path: wav.temp_path().to_path_buf(),
                sample_rate: 48_000,
                channels: 1,
            },
            frames: wav.frames(),
        }
    }

    /// Wait for the output worker’s result.
    fn output_result(app: &mut AudioLibraryApp) -> Result<OutputDone, String> {
        app.slot
            .conversion
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    }

    #[test]
    fn flac_worker_keeps_only_the_checked_flac_and_never_overwrites() {
        let directory = tempfile::tempdir().unwrap();
        let wav_path = directory.path().join("test.wav");
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let ctx = egui::Context::default();
        let wav = sealed_mono(&wav_path, &[1234]);
        let temp = wav.temp_path().to_path_buf();
        app.start_flac_conversion(&ctx, mono_summary(&wav), wav, None, None)
            .unwrap();
        let output = output_result(&mut app).unwrap();
        assert!(output.note.is_none());
        let output = output.summary;
        assert_eq!(output.info.path, wav_path.with_extension("flac"));
        assert!(history_store::Entry::from_summary(&output).is_ok());
        // After passing the examination, only the FLAC remains; the WAV was an intermediate
        // stage.
        assert!(!wav_path.exists());
        assert!(!temp.exists());
        let flac = std::fs::read(&output.info.path).unwrap();

        // A second run with the same target does not overwrite the FLAC; without a valid
        // FLAC, its recording is stored as WAV.
        let other = directory.path().join("other.wav");
        let wav = sealed_mono(&other, &[999]);
        let temp = wav.temp_path().to_path_buf();
        let second = std::fs::read(&temp).unwrap();
        let wav = process_capture::SealedWav::new(temp.clone(), wav_path.clone(), 1);
        app.start_flac_conversion(&ctx, mono_summary(&wav), wav, None, None)
            .unwrap();
        let error = output_result(&mut app).unwrap_err();
        assert!(
            error.contains("FLAC-Konvertierung fehlgeschlagen"),
            "{error}"
        );
        assert!(error.contains("WAV-Aufnahme gespeichert"), "{error}");
        assert_eq!(std::fs::read(&wav_path).unwrap(), second);
        assert_eq!(std::fs::read(&output.info.path).unwrap(), flac);
        assert!(!temp.exists());

        // A third run also does not overwrite the stored WAV; its recording is removed.
        let third = directory.path().join("third.wav");
        let wav = sealed_mono(&third, &[7]);
        let temp = wav.temp_path().to_path_buf();
        let wav = process_capture::SealedWav::new(temp.clone(), wav_path.clone(), 1);
        app.start_flac_conversion(&ctx, mono_summary(&wav), wav, None, None)
            .unwrap();
        let error = output_result(&mut app).unwrap_err();
        assert!(
            error.contains("WAV-Aufnahme konnte nicht gespeichert werden"),
            "{error}"
        );
        assert_eq!(std::fs::read(&wav_path).unwrap(), second);
        assert!(!temp.exists());
    }

    #[test]
    fn flac_worker_publishes_only_requested_frames() {
        let directory = tempfile::tempdir().unwrap();
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let ctx = egui::Context::default();
        let samples = [11_i16, 22, 33, 44, 55];

        // Invalid area: no FLAC, the full WAV is stored.
        let invalid = directory.path().join("invalid.wav");
        let wav = sealed_mono(&invalid, &samples);
        let original = std::fs::read(wav.temp_path()).unwrap();
        app.start_flac_conversion(&ctx, mono_summary(&wav), wav, Some(4..6), None)
            .unwrap();
        let error = output_result(&mut app).unwrap_err();
        assert!(error.contains("FLAC-Konvertierung fehlgeschlagen"));
        assert!(error.contains("WAV-Aufnahme gespeichert"));
        assert!(!invalid.with_extension("flac").exists());
        assert_eq!(std::fs::read(&invalid).unwrap(), original);

        let range = directory.path().join("range.wav");
        let wav = sealed_mono(&range, &samples);
        app.start_flac_conversion(&ctx, mono_summary(&wav), wav, Some(1..4), None)
            .unwrap();
        let output = output_result(&mut app).unwrap();
        assert_eq!(output.trimmed, Some(1));
        assert!(output.note.is_none());
        let output = output.summary;
        assert_eq!(output.frames, 3);
        let mut reader = claxon::FlacReader::open(&output.info.path).unwrap();
        let decoded: Vec<_> = reader.samples().map(Result::unwrap).collect();
        assert_eq!(decoded, [22, 33, 44]);
        assert!(!range.exists());
    }

    #[test]
    fn music_layout_keeps_dark_theme_and_space_for_webplayer() {
        for size in [[1400.0, 980.0], [800.0, 600.0]] {
            let ctx = egui::Context::default();
            AudioLibraryApp::configure_style(&ctx);
            let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0], size[1]),
                )),
                system_theme: Some(egui::Theme::Light),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                app.render_sidebar(ui);
                app.render_top_bar(ui);
                app.render_content(ui);
            });
            let texts = shown_texts(&output);
            discard_output(output);
            assert!(!texts.iter().any(|text| text == "Werkzeuge"));
            for label in ["Musik", "Aufnahmen", "Verlauf", "Einstellungen"] {
                assert!(texts.iter().any(|text| text == label), "{label} fehlt");
            }
            let rect = app.slot.webview_rect.expect("Webplayer area");
            assert!(ctx.global_style().visuals.dark_mode);
            assert_eq!(
                ctx.global_style().visuals.widgets.inactive.weak_bg_fill,
                SURFACE
            );
            assert!(rect.top() < 130.0, "toolbar used too much height: {rect:?}");
            assert!(rect.height() > size[1] - 140.0, "webplayer area: {rect:?}");
            assert!(rect.width() > size[0] - 200.0, "webplayer area: {rect:?}");
        }
    }
}
