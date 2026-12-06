#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

use eframe::egui;
use std::path::PathBuf;

mod app_log;
#[cfg(target_os = "windows")]
mod automatic_recording;
#[cfg(target_os = "windows")]
mod convert;
#[cfg(target_os = "windows")]
mod exclusive_webview;
#[cfg(target_os = "windows")]
mod flac;
#[cfg(target_os = "windows")]
mod history_store;
#[cfg(target_os = "windows")]
mod loopback;
#[cfg(target_os = "windows")]
mod output_folder;
#[cfg(target_os = "windows")]
mod process_capture;
#[cfg(target_os = "windows")]
pub mod process_loopback;
#[cfg(target_os = "windows")]
mod recording_profile;
#[cfg(target_os = "windows")]
mod single_instance;
#[cfg(target_os = "windows")]
mod task_store;
mod tracks;

const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(15, 19, 25);
const SIDEBAR: egui::Color32 = egui::Color32::from_rgb(22, 27, 35);
const SURFACE: egui::Color32 = egui::Color32::from_rgb(35, 42, 52);
const MUTED: egui::Color32 = egui::Color32::from_rgb(159, 172, 185);
const TASK_PROGRESS: egui::Color32 = egui::Color32::from_rgb(34, 112, 78);
const TASK_DONE: egui::Color32 = egui::Color32::from_rgb(110, 210, 150);
/// Abbruchgrund, wenn der Benutzer die automatische Aufnahme beendet.
const USER_ABORT: &str = "Vom Benutzer abgebrochen";
const ACCENT: egui::Color32 = egui::Color32::from_rgb(80, 211, 176);
const CAPTION_ICONS: &str = "windows_caption_icons";

#[cfg(target_os = "windows")]
fn set_window_title_bar(context: &eframe::CreationContext<'_>) -> Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };

    let handle = context.window_handle().map_err(|error| error.to_string())?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err("Kein Windows-Fensterhandle verfügbar".into());
    };
    let hwnd = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
    let dark_mode = 1_i32;
    let caption_color = 0x0021_2530_u32;
    let text_color = 0x00ee_f2f5_u32;
    // The creation context keeps the window alive and the attributes are copied by DWM.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_mode as *const i32).cast(),
            std::mem::size_of_val(&dark_mode) as u32,
        )
        .map_err(|error| format!("Dunkler Fenstermodus: {error}"))?;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&caption_color as *const u32).cast(),
            std::mem::size_of_val(&caption_color) as u32,
        )
        .map_err(|error| format!("Titelleistenfarbe: {error}"))?;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            (&text_color as *const u32).cast(),
            std::mem::size_of_val(&text_color) as u32,
        )
        .map_err(|error| format!("Titelleistentext: {error}"))?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Music,
    Tasks,
    History,
    Convert,
    Settings,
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

/// Position und Dauer für die Fortschrittsanzeige der laufenden
/// Titelbeobachtung. Nach dem Ende steht die Anzeige auf der Endposition;
/// Positionen anderer Titel werden nicht verwendet.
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

/// Sekunden als `m:ss` oder `h:mm:ss`.
fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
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
            || elapsed > received as f64
        {
            return None;
        }
        received.checked_sub(elapsed.round() as u64)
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

/// Spaltenaufteilung der Titelauswahl: Auswahlkästchen, rechtsbündige
/// Nummer, Cover, Titel mit Künstler darunter, Album und rechts die Dauer.
const SELECTION_ROW_HEIGHT: f32 = 50.0;
const SELECTION_CHECK_X: f32 = 10.0;
const SELECTION_NUMBER_RIGHT: f32 = 56.0;
const SELECTION_COVER_X: f32 = 66.0;
const SELECTION_COVER_SIZE: f32 = 40.0;
const SELECTION_TITLE_X: f32 = 116.0;
const SELECTION_DURATION_WIDTH: f32 = 52.0;

/// Linke Kante der Albumspalte und rechte Kante der Dauer.
fn selection_columns(rect: egui::Rect) -> (f32, f32) {
    let duration_right = rect.right() - 12.0;
    let album_x = (rect.left() + rect.width() * 0.58)
        .max(rect.left() + SELECTION_TITLE_X + 160.0)
        .min(duration_right - SELECTION_DURATION_WIDTH - 80.0);
    (album_x, duration_right)
}

/// Höchstgröße eines Coverbilds: Die Seite liefert 64 × 64 Pixel mit
/// knapp 1 KB; alles deutlich darüber wird nicht entschlüsselt.
const COVER_MAX_BYTES: usize = 64 * 1024;
const COVER_MAX_SIDE: u32 = 256;

fn decode_cover(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    if bytes.is_empty() || bytes.len() > COVER_MAX_BYTES {
        return Err(format!("{} Bytes", bytes.len()));
    }
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(COVER_MAX_SIDE);
    limits.max_image_height = Some(COVER_MAX_SIDE);
    limits.max_alloc = Some(4 * 1024 * 1024);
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

/// Einzeiliger Text, bei Überlänge mit Auslassungszeichen gekürzt.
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

/// Eine Zeile der Titelauswahl. Die ganze Zeile schaltet die Auswahl um.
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
        // PNG-Daten gelten nicht als Cover.
        let mut png = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(decode_cover(&png).is_err());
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

/// Löschvorgang, der noch auf die Entscheidung im Dialog wartet.
#[cfg(target_os = "windows")]
#[derive(Clone, Debug, PartialEq)]
enum DeleteRequest {
    /// Eine oder mehrere Aufgaben, nach Titel-ID.
    Tasks(Vec<String>),
    /// Ein Verlaufseintrag, erkannt an seiner Datei im Verlaufsordner.
    HistoryEntry(PathBuf),
    /// Der gesamte Verlauf.
    History,
}

struct AudioLibraryApp {
    page: Page,
    logbook: app_log::Logbook,
    search: String,
    screenshot_path: Option<PathBuf>,
    screenshot_requested: bool,
    detected_tracks: Vec<tracks::Track>,
    tasks: Vec<tracks::Track>,
    /// In der Aufgabenliste angehakte Titel-IDs.
    task_selection: std::collections::HashSet<String>,
    #[cfg(target_os = "windows")]
    tasks_load_error: Option<String>,
    #[cfg(target_os = "windows")]
    task_outputs_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_outputs: task_store::Outputs,
    #[cfg(target_os = "windows")]
    task_outputs_error: Option<String>,
    #[cfg(target_os = "windows")]
    task_aborts_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_aborts: task_store::Aborts,
    #[cfg(target_os = "windows")]
    task_aborts_error: Option<String>,
    /// Laufzeiten der vorgemerkten Titel; `None` als Pfad, wenn die Datei
    /// nicht gelesen werden konnte und deshalb nicht überschrieben wird.
    #[cfg(target_os = "windows")]
    task_durations_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    task_durations: task_store::Durations,
    #[cfg(target_os = "windows")]
    history: Vec<history_store::Entry>,
    #[cfg(target_os = "windows")]
    history_error: Option<String>,
    #[cfg(target_os = "windows")]
    delete_request: Option<DeleteRequest>,
    #[cfg(target_os = "windows")]
    history_status: String,
    #[cfg(target_os = "windows")]
    convert_page: convert::ConvertPage,
    selection: Vec<(tracks::Track, bool)>,
    /// Künstler, Album und Dauer der Auswahl, nach Titel-ID.
    selection_details: std::collections::HashMap<String, tracks::TrackDetails>,
    /// Entschlüsselte Coverbilder, die beim nächsten Zeichnen zu Texturen werden.
    selection_cover_images: Vec<(String, egui::ColorImage)>,
    selection_covers: std::collections::HashMap<String, egui::TextureHandle>,
    selection_open: bool,
    analysis_id: u32,
    analysis_started: Option<std::time::Instant>,
    analysis_error: String,
    recognition_enabled: bool,
    #[cfg(target_os = "windows")]
    title_bar_error: Option<String>,
    #[cfg(target_os = "windows")]
    recognition_needs_sync: bool,
    track_status: String,
    #[cfg(target_os = "windows")]
    track_sender: std::sync::mpsc::Sender<Result<tracks::Message, String>>,
    #[cfg(target_os = "windows")]
    track_receiver: std::sync::mpsc::Receiver<Result<tracks::Message, String>>,
    #[cfg(target_os = "windows")]
    webview: Option<wry::WebView>,
    #[cfg(target_os = "windows")]
    webview_context: Option<wry::WebContext>,
    #[cfg(target_os = "windows")]
    pending_recording_environment:
        Option<(exclusive_webview::PendingEnvironment, std::time::Instant)>,
    #[cfg(target_os = "windows")]
    recording_environment:
        Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>,
    #[cfg(target_os = "windows")]
    recording_profile: Option<recording_profile::RecordingProfile>,
    #[cfg(target_os = "windows")]
    webview_rect: Option<egui::Rect>,
    #[cfg(target_os = "windows")]
    webview_error: Option<String>,
    #[cfg(target_os = "windows")]
    recording: Option<loopback::LoopbackRecording>,
    #[cfg(target_os = "windows")]
    process_recording: Option<process_loopback::ProcessRecording>,
    #[cfg(target_os = "windows")]
    automatic_recording: Option<automatic_recording::Run>,
    #[cfg(target_os = "windows")]
    process_recording_path: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    process_recording_started: Option<u64>,
    #[cfg(target_os = "windows")]
    process_diagnostic: bool,
    #[cfg(target_os = "windows")]
    recording_format: Option<output_folder::OutputFormat>,
    #[cfg(target_os = "windows")]
    conversion: Option<std::sync::mpsc::Receiver<Result<loopback::RecordingSummary, String>>>,
    #[cfg(target_os = "windows")]
    conversion_warning: Option<String>,
    #[cfg(target_os = "windows")]
    playing_title: Option<String>,
    #[cfg(target_os = "windows")]
    current_track: Option<tracks::Track>,
    #[cfg(target_os = "windows")]
    playback_state: Option<tracks::PlaybackState>,
    #[cfg(target_os = "windows")]
    track_boundary: Option<TrackBoundaryObservation>,
    #[cfg(target_os = "windows")]
    previous_track_boundary: Option<TrackBoundaryObservation>,
    /// Zuletzt gemeldete Wiedergabeposition (Titel-ID, Sekunden); nur für
    /// die Fortschrittsanzeige.
    #[cfg(target_os = "windows")]
    media_progress: Option<(String, f64)>,
    /// Abbruchgrund je Titel-ID für die Anzeige in der Aufgabenliste; wird
    /// nicht gespeichert.
    #[cfg(target_os = "windows")]
    task_errors: std::collections::HashMap<String, String>,
    #[cfg(target_os = "windows")]
    output_folder: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    output_folder_status: String,
    #[cfg(target_os = "windows")]
    output_format: Option<output_folder::OutputFormat>,
    #[cfg(target_os = "windows")]
    output_format_status: String,
    #[cfg(target_os = "windows")]
    recording_stopping: bool,
    #[cfg(target_os = "windows")]
    close_after_recording: bool,
    #[cfg(target_os = "windows")]
    recording_status: String,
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

    fn new(screenshot_path: Option<PathBuf>) -> Self {
        #[cfg(target_os = "windows")]
        let (track_sender, track_receiver) = std::sync::mpsc::channel();
        #[cfg(target_os = "windows")]
        let (output_folder, output_folder_status) = match output_folder::load() {
            Ok(folder) => (folder, String::new()),
            Err(error) => (
                None,
                format!("Ausgabeordner konnte nicht geladen werden: {error}"),
            ),
        };
        #[cfg(target_os = "windows")]
        let (output_format, output_format_status) = match output_folder::load_format() {
            Ok(format) => (Some(format), String::new()),
            Err(error) => (
                None,
                format!("Ausgabeformat konnte nicht geladen werden: {error}"),
            ),
        };
        #[cfg(target_os = "windows")]
        let (tasks, tasks_load_error) = match task_store::load() {
            Ok(tasks) => (tasks, None),
            Err(error) => (
                Vec::new(),
                Some(format!(
                    "Aufgabenliste konnte nicht geladen werden: {error}"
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
                Some(format!(
                    "Aufgabenausgaben konnten nicht geladen werden: {error}"
                )),
            ),
        };
        #[cfg(target_os = "windows")]
        let (task_aborts_path, task_aborts, task_aborts_error) = match task_store::aborts_path()
            .and_then(|path| task_store::load_aborts(&path).map(|aborts| (path, aborts)))
        {
            Ok((path, aborts)) => (Some(path), aborts, None),
            Err(error) => {
                let message = format!("Abbruchdiagnosen konnten nicht geladen werden: {error}");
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
        let (history, history_error) = match history_store::load() {
            Ok(history) => (history, None),
            Err(error) => (
                Vec::new(),
                Some(format!("Verlauf konnte nicht geladen werden: {error}")),
            ),
        };
        #[cfg(not(target_os = "windows"))]
        let tasks = Vec::new();
        #[cfg(target_os = "windows")]
        {
            use app_log::Area;
            match &output_folder {
                Some(folder) => {
                    app_log::debug(Area::Output, format!("Ausgabeordner: {}", folder.display()))
                }
                None if output_folder_status.is_empty() => {
                    app_log::debug(Area::Output, "Kein Ausgabeordner festgelegt")
                }
                None => app_log::info(Area::Output, &output_folder_status),
            }
            match output_format {
                Some(format) => {
                    app_log::debug(Area::Output, format!("Ausgabeformat: {}", format.label()))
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
            history,
            #[cfg(target_os = "windows")]
            history_error,
            #[cfg(target_os = "windows")]
            delete_request: None,
            #[cfg(target_os = "windows")]
            history_status: String::new(),
            #[cfg(target_os = "windows")]
            convert_page: convert::ConvertPage::default(),
            selection: Vec::new(),
            selection_details: std::collections::HashMap::new(),
            selection_cover_images: Vec::new(),
            selection_covers: std::collections::HashMap::new(),
            selection_open: false,
            analysis_id: 0,
            analysis_started: None,
            analysis_error: String::new(),
            recognition_enabled: true,
            #[cfg(target_os = "windows")]
            title_bar_error: None,
            #[cfg(target_os = "windows")]
            recognition_needs_sync: false,
            track_status: String::new(),
            #[cfg(target_os = "windows")]
            track_sender,
            #[cfg(target_os = "windows")]
            track_receiver,
            #[cfg(target_os = "windows")]
            webview: None,
            #[cfg(target_os = "windows")]
            webview_context: None,
            #[cfg(target_os = "windows")]
            pending_recording_environment: None,
            #[cfg(target_os = "windows")]
            recording_environment: None,
            #[cfg(target_os = "windows")]
            recording_profile: None,
            #[cfg(target_os = "windows")]
            webview_rect: None,
            #[cfg(target_os = "windows")]
            webview_error: None,
            #[cfg(target_os = "windows")]
            recording: None,
            #[cfg(target_os = "windows")]
            process_recording: None,
            #[cfg(target_os = "windows")]
            automatic_recording: None,
            #[cfg(target_os = "windows")]
            process_recording_path: None,
            #[cfg(target_os = "windows")]
            process_recording_started: None,
            #[cfg(target_os = "windows")]
            process_diagnostic: false,
            #[cfg(target_os = "windows")]
            recording_format: None,
            #[cfg(target_os = "windows")]
            conversion: None,
            #[cfg(target_os = "windows")]
            conversion_warning: None,
            #[cfg(target_os = "windows")]
            playing_title: None,
            #[cfg(target_os = "windows")]
            current_track: None,
            #[cfg(target_os = "windows")]
            playback_state: None,
            #[cfg(target_os = "windows")]
            track_boundary: None,
            #[cfg(target_os = "windows")]
            previous_track_boundary: None,
            #[cfg(target_os = "windows")]
            media_progress: None,
            #[cfg(target_os = "windows")]
            task_errors: Default::default(),
            #[cfg(target_os = "windows")]
            output_folder,
            #[cfg(target_os = "windows")]
            output_folder_status,
            #[cfg(target_os = "windows")]
            output_format,
            #[cfg(target_os = "windows")]
            output_format_status,
            #[cfg(target_os = "windows")]
            recording_stopping: false,
            #[cfg(target_os = "windows")]
            close_after_recording: false,
            #[cfg(target_os = "windows")]
            recording_status: String::new(),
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
                    (Page::Music, "Musik"),
                    (Page::Tasks, "Aufgaben"),
                    (Page::History, "Verlauf"),
                    (Page::Convert, "Konvertierung"),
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
                            egui::Button::new("Einstellungen")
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
                            egui::Button::new("Protokoll")
                                .selected(self.logbook.open)
                                .corner_radius(7),
                        )
                        .on_hover_text("Öffnet das Protokoll in einem eigenen Fenster.")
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
                            Page::Music => "Amazon Music Webplayer",
                            Page::Tasks => "Aufgaben",
                            Page::History => "Verlauf",
                            Page::Convert => "Konvertierung",
                            Page::Settings => "Einstellungen",
                        })
                        .size(16.0)
                        .strong(),
                    );
                    ui.add_space(14.0);

                    if self.page == Page::History {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("Nach Titel, Künstler oder Album suchen")
                                .desired_width(360.0),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        #[cfg(target_os = "windows")]
                        if let Some(error) = &self.title_bar_error {
                            ui.colored_label(
                                egui::Color32::from_rgb(245, 181, 109),
                                format!("Titelleiste: {error}"),
                            );
                        }
                        #[cfg(target_os = "windows")]
                        let status = if self.recording.is_some() || self.process_recording.is_some()
                        {
                            "Aufnahme aktiv"
                        } else if self.conversion.is_some() || self.convert_page.running() {
                            "Konvertierung läuft"
                        } else {
                            "Bereit"
                        };
                        #[cfg(not(target_os = "windows"))]
                        let status = "Bereit";
                        ui.label(status);
                    });
                });
            });
    }

    fn render_content(&mut self, ui: &mut egui::Ui) {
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
                    let ready = self.webview.is_some();
                    #[cfg(not(target_os = "windows"))]
                    let ready = false;
                    for (label, tooltip, action) in [
                        ("Start", "Webplayer-Startseite", "home"),
                        ("Zurück", "Zurück", "back"),
                        ("Vorwärts", "Vorwärts", "forward"),
                        ("Neu laden", "Neu laden", "reload"),
                    ] {
                        if ui
                            .add_enabled(ready, egui::Button::new(label))
                            .on_hover_text(tooltip)
                            .clicked()
                        {
                            self.browser_action(action);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        #[cfg(target_os = "windows")]
                        self.render_webplayer_recording_button(ui, true);
                        self.render_recognition_toggle(ui);
                    });
                });
            });
        #[cfg(target_os = "windows")]
        if !self.recording_status.is_empty() {
            ui.label(&self.recording_status);
        }
        if !self.track_status.is_empty() {
            ui.label(&self.track_status);
        }
        let rect = ui.available_rect_before_wrap();
        #[cfg(target_os = "windows")]
        {
            self.webview_rect = Some(rect);
        }
        ui.painter()
            .rect_filled(rect, 4.0, egui::Color32::from_rgb(20, 20, 20));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.centered_and_justified(|ui| {
                #[cfg(target_os = "windows")]
                let message = if self.screenshot_path.is_some() {
                    "Screenshot-Modus: Webplayer nicht gestartet."
                } else {
                    self.webview_error
                        .as_deref()
                        .unwrap_or("Webplayer wird geladen …")
                };
                #[cfg(not(target_os = "windows"))]
                let message = "Der eingebettete Webplayer ist nur unter Windows verfügbar.";
                ui.label(
                    egui::RichText::new(message)
                        .size(22.0)
                        .color(egui::Color32::from_gray(190)),
                );
            });
        });
    }

    fn browser_action(&mut self, action: &str) {
        #[cfg(target_os = "windows")]
        if let Some(webview) = &self.webview {
            let result = match action {
                "home" => webview.load_url("https://music.amazon.de/"),
                "back" => webview.evaluate_script("history.back()"),
                "forward" => webview.evaluate_script("history.forward()"),
                "reload" => webview.evaluate_script("location.reload()"),
                _ => return,
            };
            app_log::debug(app_log::Area::Webplayer, format!("Navigation: {action}"));
            if let Err(error) = result {
                self.track_status = format!("Webplayer-Navigation fehlgeschlagen: {error}");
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
            if let Some(webview) = &self.webview {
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
                        self.analysis_error =
                            format!("Analyse konnte nicht gestartet werden: {error}");
                        app_log::info(app_log::Area::Recognition, &self.analysis_error);
                    }
                }
            } else {
                self.analysis_started = None;
                self.analysis_error = "Webplayer ist nicht verfügbar.".into();
                app_log::info(app_log::Area::Recognition, &self.analysis_error);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.analysis_error = "Webplayer ist nur unter Windows verfügbar.".into();
        }
    }

    fn render_tasks(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        if let Some(error) = &self.tasks_load_error {
            ui.heading("Aufgaben");
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            return;
        }
        if self.tasks.is_empty() {
            Self::render_empty_state(
                ui,
                "Keine aktiven Aufgaben",
                "Füge Titel aus dem Webplayer hinzu.",
            );
            return;
        }
        ui.heading("Aufgaben");
        #[cfg(target_os = "windows")]
        {
            if let Some(error) = &self.task_outputs_error {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
            if let Some(error) = &self.task_aborts_error {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
            if self.automatic_recording.is_some() {
                if ui.button("Automatische Aufnahme abbrechen").clicked() {
                    self.abort_automatic_recording(USER_ABORT);
                }
            } else if ui.button("Aufgaben aufnehmen").clicked() {
                self.start_automatic_recording(None);
            }
            if self.automatic_recording.is_none()
                && self
                    .tasks
                    .iter()
                    .any(|track| self.task_outputs.contains_key(&track.id))
                && ui.button("Aufgenommene Titel erneut vormerken").clicked()
            {
                self.retry_unverified_tasks();
            }
        }
        ui.label(egui::RichText::new("Titelgrenzen sind nicht samplegenau geprüft.").color(MUTED));
        if !self.track_status.is_empty() {
            ui.label(&self.track_status);
        }
        #[cfg(target_os = "windows")]
        ui.label(
            egui::RichText::new(format!(
                "Letzte Webplayer-Beobachtung: {}",
                self.playback_state
                    .map(tracks::PlaybackState::description)
                    .unwrap_or("noch keine")
            ))
            .color(MUTED),
        );
        #[cfg(target_os = "windows")]
        if let Some(track) = &self.current_track {
            ui.label(
                egui::RichText::new(format!(
                    "Titel in der Webplayer-Leiste: {} ({})",
                    track.title, track.id
                ))
                .color(MUTED),
            );
        }
        #[cfg(target_os = "windows")]
        if self.track_boundary.is_none() {
            ui.label(
                egui::RichText::new("Webplayer-Ereignisse · kein Titelstart erkannt").color(MUTED),
            );
        }
        #[cfg(target_os = "windows")]
        for (label, observation) in [
            ("Webplayer-Ereignisse", &self.track_boundary),
            ("Vorheriger Titel", &self.previous_track_boundary),
        ] {
            let Some(observation) = observation else {
                continue;
            };
            let end = if observation.interrupted {
                let reason = observation
                    .interruption_reason
                    .map(tracks::InterruptionReason::description)
                    .unwrap_or("Grund nicht gemeldet");
                format!("Beobachtung abgebrochen: {reason}; kein vollständiger Ablauf")
            } else {
                observation.end.map_or_else(
                    || "kein Ende erkannt".to_owned(),
                    |position| format!("Ende bei {position:.2} s"),
                )
            };
            ui.label(
                egui::RichText::new(format!(
                    "{label} · {} ({}) · Start bei {:.2} s · {end} · Mediendauer {:.2} s",
                    observation.track.title,
                    observation.track.id,
                    observation.start,
                    observation.duration
                ))
                .color(MUTED),
            );
            if let Some(origin) = observation.media_origin {
                ui.label(
                    egui::RichText::new(format!(
                        "Rückrechnung Medienzeit 0 aus {} Empfangszeiten: QPC {}–{} (100 ns); keine Audiogrenzen",
                        origin.samples, origin.earliest, origin.latest
                    ))
                    .color(MUTED),
                );
            }
            if let Some(trigger) = &observation.interruption_trigger {
                ui.label(
                    egui::RichText::new(format!(
                        "Auslöser: {} · Position {} · Dauer {} (keine Audiogrenzen)",
                        trigger.event,
                        trigger
                            .position
                            .map_or_else(|| "unbekannt".into(), |value| format!("{value:.2} s")),
                        trigger
                            .duration
                            .map_or_else(|| "unbekannt".into(), |value| format!("{value:.2} s"))
                    ))
                    .color(MUTED),
                );
            }
            if let Some(start) = observation.start_received_frame {
                let end = observation.end_received_frame.map_or_else(
                    || "kein Ende empfangen".to_owned(),
                    |end| format!("Ende bei WAV-Frame {end} empfangen"),
                );
                ui.label(
                    egui::RichText::new(format!(
                    "Diagnose: Start bei WAV-Frame {start} empfangen, {end}; keine Audiogrenzen"
                ))
                    .color(MUTED),
                );
            }
        }
        ui.separator();
        #[cfg(target_os = "windows")]
        let mut start = None;
        #[cfg(target_os = "windows")]
        let mut reset: Option<String> = None;
        let mut remove: Option<Vec<String>> = None;
        #[cfg(target_os = "windows")]
        let removable = self.automatic_recording.is_none();
        #[cfg(not(target_os = "windows"))]
        let removable = true;
        let tasks = &self.tasks;
        self.task_selection
            .retain(|id| tasks.iter().any(|track| &track.id == id));
        #[cfg(target_os = "windows")]
        self.task_errors
            .retain(|id, _| tasks.iter().any(|track| &track.id == id));
        let selected = self.task_selection.len();
        // Fortschritt der Zeile, deren Titel gerade läuft und aufgenommen wird.
        #[cfg(target_os = "windows")]
        let recorded = self.recorded_track_progress();
        #[cfg(not(target_os = "windows"))]
        let recorded: Option<(String, f64, f64)> = None;
        if recorded.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        ui.horizontal(|ui| {
            let mut all = selected == self.tasks.len();
            if ui
                .add_enabled(removable, egui::Checkbox::new(&mut all, "Alle auswählen"))
                .changed()
            {
                self.task_selection = if all {
                    self.tasks.iter().map(|track| track.id.clone()).collect()
                } else {
                    Default::default()
                };
            }
            if ui
                .add_enabled(
                    removable && selected > 0,
                    egui::Button::new(format!("Auswahl entfernen ({selected})")),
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
            if ui
                .add_enabled(removable, egui::Button::new("Alle entfernen"))
                .clicked()
            {
                remove = Some(self.tasks.iter().map(|track| track.id.clone()).collect());
            }
        });
        egui::ScrollArea::vertical().show(ui, |ui| {
            for track in &self.tasks {
                #[cfg(target_os = "windows")]
                let output = self.task_outputs.get(&track.id);
                #[cfg(not(target_os = "windows"))]
                let output: Option<&PathBuf> = None;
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
                    #[cfg(target_os = "windows")]
                    if ui
                        .add_enabled(
                            output.is_none() && self.automatic_recording.is_none(),
                            egui::Button::new("Aufnehmen"),
                        )
                        .clicked()
                    {
                        start = Some(track.id.clone());
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let resettable = output.is_some()
                            || self.task_errors.contains_key(&track.id)
                            || self.task_aborts.contains_key(&track.id);
                        let hint = if !removable {
                            "Während der automatischen Aufnahme nicht möglich"
                        } else if resettable {
                            "Wieder auf „Vorgemerkt“ setzen; vorhandene Dateien bleiben erhalten"
                        } else {
                            "Die Aufgabe ist bereits vorgemerkt"
                        };
                        if ui
                            .add_enabled(removable && resettable, egui::Button::new("Zurücksetzen"))
                            .on_hover_text(hint)
                            .on_disabled_hover_text(hint)
                            .clicked()
                        {
                            reset = Some(track.id.clone());
                        }
                    }
                    let hint = if removable {
                        "Aufgabe entfernen"
                    } else {
                        "Während der automatischen Aufnahme nicht möglich"
                    };
                    if ui
                        .add_enabled(removable, egui::Button::new("Entfernen"))
                        .on_hover_text(hint)
                        .on_disabled_hover_text(hint)
                        .clicked()
                    {
                        remove = Some(vec![track.id.clone()]);
                    }
                    let progress = recorded
                        .as_ref()
                        .filter(|(id, _, _)| *id == track.id)
                        .map(|(_, position, duration)| (*position, *duration));
                    #[cfg(target_os = "windows")]
                    let error = self.task_errors.get(&track.id).map(String::as_str);
                    #[cfg(not(target_os = "windows"))]
                    let error: Option<&str> = None;
                    #[cfg(target_os = "windows")]
                    let diagnosis = self.task_aborts.get(&track.id).filter(|_| {
                        output.is_none()
                            && error.is_none()
                            && self
                                .automatic_recording
                                .as_ref()
                                .is_none_or(|run| run.track().id != track.id)
                    });
                    #[cfg(target_os = "windows")]
                    let diagnosis =
                        diagnosis.map(|abort| (abort.summary(), abort.details(&track.id)));
                    #[cfg(not(target_os = "windows"))]
                    let diagnosis = None;
                    #[cfg(target_os = "windows")]
                    let length = self.task_durations.get(&track.id).copied();
                    #[cfg(not(target_os = "windows"))]
                    let length = None;
                    Self::render_task_row(ui, track, output, length, progress, error, diagnosis);
                });
            }
        });
        #[cfg(target_os = "windows")]
        if let Some(id) = start {
            self.start_automatic_recording(Some(&id));
        }
        #[cfg(target_os = "windows")]
        if let Some(id) = reset {
            self.reset_task(&id);
        }
        if let Some(ids) = remove {
            // Mehrere Aufgaben oder eine mit vorhandener Ausgabe gehen über
            // den Dialog; eine einzelne vorgemerkte Aufgabe wird direkt entfernt.
            #[cfg(target_os = "windows")]
            if ids.len() > 1 || ids.iter().any(|id| self.task_outputs.contains_key(id)) {
                self.delete_request = Some(DeleteRequest::Tasks(ids));
                return;
            }
            self.remove_tasks(&ids, false);
        }
    }

    /// Nimmt Titel aus der Aufgabenliste. Bereits erzeugte Ausgabedateien
    /// werden nur mit `with_audio` gelöscht, sonst verfällt nur ihr Status.
    /// Lässt sich eine Datei nicht löschen, bleibt ihre Aufgabe bestehen.
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
    fn remove_tasks(&mut self, ids: &[String], with_audio: bool) {
        #[cfg(target_os = "windows")]
        {
            if self.automatic_recording.is_some() {
                self.track_status =
                    "Aufgaben können während der automatischen Aufnahme nicht entfernt werden."
                        .into();
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
            if let Some(error) = &self.tasks_load_error {
                self.track_status = format!("{error} Es wurde nichts entfernt.");
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
        }
        let mut targets: Vec<&String> = ids
            .iter()
            .filter(|id| self.tasks.iter().any(|track| &track.id == *id))
            .collect();
        if targets.is_empty() {
            return;
        }
        #[allow(unused_mut)]
        let mut notes: Vec<String> = Vec::new();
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
            notes.push(format!("{deleted} Audiodatei(en) gelöscht"));
            if missing > 0 {
                notes.push(format!("{missing} war(en) nicht mehr vorhanden"));
            }
            if !failed.is_empty() {
                notes.push(format!(
                    "{} Aufgabe(n) bleiben, weil ihre Audiodatei nicht gelöscht werden konnte (siehe Protokoll)",
                    failed.len()
                ));
            }
        }
        let updated: Vec<tracks::Track> = self
            .tasks
            .iter()
            .filter(|track| !targets.contains(&&track.id))
            .cloned()
            .collect();
        let removed = self.tasks.len() - updated.len();
        #[cfg(target_os = "windows")]
        {
            if let Err(error) = task_store::save(&updated) {
                self.track_status =
                    format!("Aufgabenliste konnte nicht gespeichert werden: {error}");
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
            if targets.iter().any(|id| self.task_outputs.contains_key(*id)) {
                let mut outputs = self.task_outputs.clone();
                outputs.retain(|id, _| !targets.contains(&id));
                let saved = self
                    .task_outputs_path
                    .as_ref()
                    .ok_or_else(|| "Aufgabenstatus ist nicht verfügbar".to_owned())
                    .and_then(|path| {
                        task_store::save_outputs(path, &outputs).map_err(|error| error.to_string())
                    });
                match saved {
                    Ok(()) => self.task_outputs = outputs,
                    Err(error) => app_log::info(
                        app_log::Area::Tasks,
                        format!("Aufgabenstatus konnte nicht gespeichert werden: {error}"),
                    ),
                }
            }
            let before = self.task_aborts.len();
            self.task_aborts.retain(|id, _| !targets.contains(&id));
            if self.task_aborts.len() != before {
                self.save_task_aborts();
            }
            let before = self.task_durations.len();
            self.task_durations.retain(|id, _| !targets.contains(&id));
            let changed = self.task_durations.len() != before;
            self.save_task_durations(changed);
        }
        let removed_ids: Vec<String> = targets.iter().map(|id| (*id).clone()).collect();
        self.tasks = updated;
        for id in &removed_ids {
            self.task_selection.remove(id);
        }
        let mut status = format!("{removed} Aufgabe(n) entfernt");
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

    /// Zeichnet eine Aufgabenzeile. Hinter dem Titel steht in Klammern die
    /// bekannte Laufzeit (`length`, Sekunden). `progress` (Abspielposition und
    /// Dauer) füllt den Zeilengrund von links grün, solange der Titel gerade
    /// aufgenommen wird; dann stehen beide Zeiten in der Klammer. Rechts steht
    /// „Aufgenommen“ (Ausgabe vorhanden), „Fehler“, der Abbruchgrund oder
    /// „Vorgemerkt“.
    fn render_task_row(
        ui: &mut egui::Ui,
        track: &tracks::Track,
        output: Option<&PathBuf>,
        length: Option<f64>,
        progress: Option<(f64, f64)>,
        error: Option<&str>,
        diagnosis: Option<(&str, String)>,
    ) -> egui::Response {
        let recording = progress.is_some();
        let times = match (progress, length) {
            (Some((position, duration)), _) => Some(format!(
                "{} ({} von {})",
                track.title,
                clock(position),
                clock(duration)
            )),
            (None, Some(length)) => Some(format!("{} ({})", track.title, clock(length))),
            (None, None) => None,
        };
        let progress = progress.map(|(position, duration)| (position / duration) as f32);
        // Der Grund wird nach dem Inhalt gesetzt, liegt aber dahinter.
        let background = ui.painter().add(egui::Shape::Noop);
        let response = egui::Frame::default()
            .corner_radius(7)
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                // Die Zeile steht in der Aufgabenliste in einer waagerechten
                // Anordnung; der Inhalt bekommt deshalb eine eigene Zeile.
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let spacing = ui.spacing().item_spacing.x;
                        // Abbruchgründe sind länger als die übrigen Zustände.
                        let wide = progress.is_none()
                            && output.is_none()
                            && (error == Some(USER_ABORT)
                                || (error.is_none() && diagnosis.is_some()));
                        let status_max = if wide { 240.0 } else { 100.0 };
                        let status_width = (ui.available_width() - spacing).clamp(0.0, status_max);
                        let title_width = (ui.available_width() - spacing - status_width).max(0.0);
                        // Während der Aufnahme gibt es keinen Hinweistext; sonst
                        // zeigt er den vollen Titel, falls er abgeschnitten ist.
                        let title = ui.add_sized(
                            [title_width, 28.0],
                            egui::Label::new(
                                egui::RichText::new(times.as_deref().unwrap_or(&track.title))
                                    .strong(),
                            )
                            .truncate(),
                        );
                        if !recording {
                            title.on_hover_text(times.as_deref().unwrap_or(&track.title));
                        }
                        let (label, hint) = match (progress, output, error) {
                            (Some(fraction), _, _) => (
                                egui::RichText::new(format!("Aufnahme {:.0} %", fraction * 100.0))
                                    .strong(),
                                None,
                            ),
                            (None, Some(path), _) => (
                                egui::RichText::new("Aufgenommen").color(TASK_DONE),
                                Some(format!("Ausgabe: {}", path.display())),
                            ),
                            (None, None, Some(USER_ABORT)) => {
                                (egui::RichText::new(USER_ABORT).color(MUTED), None)
                            }
                            (None, None, Some(reason)) => (
                                egui::RichText::new("Fehler").color(egui::Color32::LIGHT_RED),
                                Some(reason.to_owned()),
                            ),
                            (None, None, None) => match &diagnosis {
                                Some((reason, details)) => (
                                    egui::RichText::new(*reason).color(egui::Color32::LIGHT_RED),
                                    Some(details.clone()),
                                ),
                                None => (egui::RichText::new("Vorgemerkt").color(MUTED), None),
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
        let mut shapes = vec![egui::Shape::rect_filled(rect, 7, SURFACE)];
        if let Some(fraction) = progress {
            let mut filled = rect;
            filled.set_width(rect.width() * fraction.clamp(0.0, 1.0));
            shapes.push(egui::Shape::rect_filled(filled, 7, TASK_PROGRESS));
        }
        ui.painter().set(background, egui::Shape::Vec(shapes));
        response
    }

    fn render_history(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        {
            if let Some(error) = &self.history_error {
                ui.heading("Verlauf");
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                return;
            }
            if !self.history.is_empty() {
                ui.heading("Verlauf");
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Abgeschlossene Aufnahmen").color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Verlauf leeren").clicked() {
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
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for entry in &self.history {
                        let name = entry
                            .path
                            .file_name()
                            .unwrap_or(entry.path.as_os_str())
                            .to_string_lossy();
                        if !name.to_lowercase().contains(&query) {
                            continue;
                        }
                        count += 1;
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(name).strong());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.button("Entfernen").clicked() {
                                            remove = Some(entry.file.clone());
                                        }
                                    },
                                );
                            });
                            ui.label(entry.path.display().to_string());
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} Hz · {} Kanäle · {:.1} s",
                                    entry
                                        .path
                                        .extension()
                                        .and_then(|ext| ext.to_str())
                                        .unwrap_or("Audio")
                                        .to_uppercase(),
                                    entry.sample_rate,
                                    entry.channels,
                                    entry.frames as f64 / f64::from(entry.sample_rate)
                                ))
                                .color(MUTED),
                            );
                        });
                    }
                });
                if count == 0 {
                    ui.label("Keine passenden Aufnahmen.");
                }
                if let Some(file) = remove {
                    self.delete_request = Some(DeleteRequest::HistoryEntry(file));
                }
                return;
            }
        }
        Self::render_empty_state(
            ui,
            "Noch kein Verlauf",
            "Abgeschlossene Vorgänge werden hier angezeigt.",
        );
    }

    fn render_convert(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        {
            let recording = self.recording.is_some()
                || self.process_recording.is_some()
                || self.automatic_recording.is_some();
            self.convert_page
                .show(ui, self.output_folder.as_deref(), recording, MUTED);
        }
        #[cfg(not(target_os = "windows"))]
        Self::render_empty_state(
            ui,
            "Konvertierung",
            "Die Umwandlung ist nur unter Windows verfügbar.",
        );
    }

    /// Entfernt einen Verlaufseintrag (`only`) oder alle. Mit `with_audio`
    /// wird vorher die Aufnahme gelöscht; scheitert das, bleibt der Eintrag
    /// stehen, damit die Datei weiter auffindbar ist.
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
        let mut status = format!("{removed} Verlaufseintrag/-einträge entfernt");
        if with_audio {
            status.push_str(&format!(", {audio_removed} Audiodatei(en) gelöscht"));
            if audio_missing > 0 {
                status.push_str(&format!(", {audio_missing} war(en) nicht mehr vorhanden"));
            }
        } else {
            status.push_str(", Audiodateien bleiben erhalten");
        }
        status.push('.');
        if let Some(first) = errors.first() {
            status.push_str(&format!(" {} Fehler, zuerst: {first}", errors.len()));
        }
        self.history_status = status;
        app_log::info(app_log::Area::History, &self.history_status);
        for error in errors.iter().skip(1) {
            app_log::debug(app_log::Area::History, error);
        }
    }

    /// Fragt nach, was gelöscht werden soll: nur der Eintrag oder auch die
    /// Aufnahme. Ohne Entscheidung passiert nichts.
    #[cfg(target_os = "windows")]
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
                    [name] => format!("„{name}“"),
                    names => format!("{} Aufgaben", names.len()),
                };
                let audio = ids
                    .iter()
                    .filter_map(|id| self.task_outputs.get(id).cloned())
                    .collect();
                let title = if names.len() == 1 {
                    "Aufgabe entfernen"
                } else {
                    "Aufgaben entfernen"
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
                    "Verlaufseintrag entfernen",
                    format!("„{name}“"),
                    vec![entry.path.clone()],
                )
            }
            DeleteRequest::History => (
                "Verlauf leeren",
                format!("Alle {} Verlaufseinträge", self.history.len()),
                self.history
                    .iter()
                    .map(|entry| entry.path.clone())
                    .collect(),
            ),
        };
        // Nur Aufnahmen, die tatsächlich noch auf dem Datenträger liegen,
        // können mitgelöscht werden.
        let present = audio.iter().filter(|path| path.is_file()).count();
        let tasks = matches!(request, DeleteRequest::Tasks(_));
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::unique("delete_dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading(title);
            if audio.is_empty() {
                ui.label(format!("{subject} entfernen?"));
            } else {
                ui.label(format!("{subject} – was soll gelöscht werden?"));
                ui.add_space(6.0);
                let missing = audio.len() - present;
                let text = match audio.as_slice() {
                    [path] if present == 1 => path.display().to_string(),
                    [path] => format!("{} (nicht mehr vorhanden)", path.display()),
                    paths if missing > 0 => format!(
                        "{} Audiodateien, davon {missing} nicht mehr vorhanden",
                        paths.len()
                    ),
                    paths => format!("{} Audiodateien", paths.len()),
                };
                ui.label(egui::RichText::new(text).color(MUTED));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let only = match (audio.is_empty(), tasks) {
                    (true, _) => "Entfernen",
                    (false, true) => "Nur Aufgabe",
                    (false, false) => "Nur Eintrag",
                };
                let keep = ui.button(only);
                let keep = if audio.is_empty() {
                    keep
                } else {
                    keep.on_hover_text("Die Audiodatei bleibt erhalten.")
                };
                if keep.clicked() {
                    choice = Some(false);
                }
                if !audio.is_empty() {
                    let label = if present == 1 {
                        "Auch Audiodatei löschen"
                    } else {
                        "Auch Audiodateien löschen"
                    };
                    if ui
                        .add_enabled(
                            present > 0,
                            egui::Button::new(
                                egui::RichText::new(label).color(egui::Color32::LIGHT_RED),
                            ),
                        )
                        .on_hover_text("Löscht die Aufnahme endgültig vom Datenträger.")
                        .on_disabled_hover_text("Die Audiodatei ist nicht mehr vorhanden.")
                        .clicked()
                    {
                        choice = Some(true);
                    }
                }
                if ui.button("Abbrechen").clicked() {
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
            Ok(history) => {
                self.history = history;
                self.history_error = None;
            }
            Err(error) => {
                let message = format!("Verlauf konnte nicht geladen werden: {error}");
                app_log::info(app_log::Area::History, &message);
                self.history_error = Some(message);
            }
        }
    }

    fn add_tracks(&mut self, candidates: impl IntoIterator<Item = tracks::Track>) -> bool {
        #[cfg(target_os = "windows")]
        if let Some(error) = &self.tasks_load_error {
            self.track_status = format!("{error} Neue Titel wurden nicht gespeichert.");
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return false;
        }
        let mut updated = self.tasks.clone();
        let mut added = Vec::new();
        for track in candidates {
            let id = track.id.clone();
            if tracks::add_unique(&mut updated, track) {
                added.push(id);
            }
        }
        let count = added.len();
        if count == 0 {
            self.track_status = "Keine neuen Titel hinzugefügt.".into();
            app_log::debug(app_log::Area::Tasks, &self.track_status);
            return true;
        }
        #[cfg(target_os = "windows")]
        if let Err(error) = task_store::save(&updated) {
            self.track_status = format!("Aufgabenliste konnte nicht gespeichert werden: {error}");
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return false;
        }
        self.tasks = updated;
        // Laufzeiten aus der Seitenanalyse, soweit die Seite sie angezeigt hat.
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
        #[cfg(target_os = "windows")]
        if let Some(run) = &mut self.automatic_recording {
            for track in self.tasks.iter().filter(|track| added.contains(&track.id)) {
                run.add(track.clone());
            }
        }
        self.track_status = format!("{count} Titel zur Aufgabenliste hinzugefügt.");
        app_log::info(app_log::Area::Tasks, &self.track_status);
        app_log::debug(
            app_log::Area::Tasks,
            format!("Hinzugefügte Titel-IDs: {}", added.join(", ")),
        );
        true
    }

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
            "Seite wird analysiert …"
        } else {
            "Erkannte Titel"
        })
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(780.0)
        .show(ctx, |ui| {
            if self.analysis_started.is_some() {
                ui.label("music.amazon.de – aktuelle Seite");
                ui.spinner();
                ui.label("Titel werden analysiert, bitte warten …");
                if ui.button("Abbrechen").clicked() {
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
            ui.label(format!(
                "{} Titel, davon {} ausgewählt",
                self.selection.len(),
                selected
            ));
            ui.label(egui::RichText::new("Momentaufnahme der bereits geladenen Seite; weitere Titel können später nachgeladen werden.").color(MUTED));
            if self.selection.is_empty() {
                ui.label("Keine Titel auf der aktuellen Seite erkannt.");
            } else {
                let mut all = selected == self.selection.len();
                if ui.checkbox(&mut all, "Alle auswählen").changed() {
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
                    .add_enabled(selected > 0, egui::Button::new("Hinzufügen"))
                    .clicked()
                {
                    add = true;
                }
                if ui.button("Abbrechen").clicked() {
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
            if !self.add_tracks(selected) {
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
        let response = ui.button(if self.recognition_enabled {
            "Erkennung an"
        } else {
            "Erkennung aus"
        });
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
                self.recognition_needs_sync = true;
            }
            if !self.recognition_enabled {
                self.detected_tracks.clear();
            }
        }
        response
    }

    #[cfg(target_os = "windows")]
    fn poll_tracks(&mut self) {
        while let Ok(message) = self.track_receiver.try_recv() {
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
                Ok(tracks::Message::Add { track }) => {
                    app_log::debug(
                        app_log::Area::Tasks,
                        format!("Titel {} über den Webplayer vorgemerkt", track.id),
                    );
                    let id = track.id.clone();
                    if self.add_tracks(std::iter::once(track)) && self.automatic_recording.is_none()
                    {
                        self.start_automatic_recording(Some(&id));
                    }
                }
                Ok(tracks::Message::NowPlaying { title }) => {
                    let title = title.filter(|title| {
                        !title.trim().is_empty()
                            && title.len() <= 1024
                            && !title.chars().any(char::is_control)
                    });
                    if title != self.playing_title {
                        app_log::debug(
                            app_log::Area::Recognition,
                            match &title {
                                Some(title) => format!("Aktueller Titel: {title}"),
                                None => "Kein aktueller Titel".into(),
                            },
                        );
                    }
                    self.playing_title = title;
                }
                Ok(tracks::Message::CurrentTrack { track }) => {
                    let track = track.filter(tracks::Track::valid);
                    let id = track.as_ref().map(|track| track.id.as_str());
                    if id != self.current_track.as_ref().map(|track| track.id.as_str()) {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Aktuelle Titel-ID: {}", id.unwrap_or("keine")),
                        );
                    }
                    self.current_track = track;
                }
                Ok(tracks::Message::Playback { state }) => {
                    if state != self.playback_state {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Wiedergabezustand: {state:?}"),
                        );
                    }
                    if state.is_none() {
                        self.track_boundary = None;
                        self.previous_track_boundary = None;
                    }
                    self.playback_state = state;
                    if state == Some(tracks::PlaybackState::Playing) {
                        match self.automatic_recording.as_ref().map(|run| run.phase()) {
                            Some(automatic_recording::Phase::Preroll(_)) => {
                                self.abort_automatic_recording(
                                    "Während des Vorlaufs wurde eine Wiedergabe gestartet",
                                );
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
                    self.media_progress = Some((track.id.clone(), position));
                    if let (Some(observation), Some(origin)) = (&mut self.track_boundary, origin) {
                        if observation.track.id == track.id
                            && observation.track.title == track.title
                            && !observation.interrupted
                            && observation.end.is_none()
                        {
                            match &mut observation.media_origin {
                                Some(current) => current.include(origin),
                                None => {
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
                        app_log::debug(
                            app_log::Area::Recognition,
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
                    if valid {
                        let stop = match (self.automatic_recording.as_mut(), boundary) {
                            (Some(run), tracks::TrackBoundary::Start) => {
                                if !run.playback_started(
                                    &track,
                                    std::time::Instant::now(),
                                    duration,
                                ) && matches!(
                                    run.phase(),
                                    automatic_recording::Phase::WaitingForPlayback(_)
                                        | automatic_recording::Phase::Playing(_)
                                ) {
                                    self.abort_automatic_recording(
                                        "Wiedergabe gehört nicht zur aktuellen Aufgabe",
                                    );
                                }
                                false
                            }
                            (Some(run), tracks::TrackBoundary::End) => run.playback_ended(&track),
                            (Some(run), tracks::TrackBoundary::Interrupted)
                                if run.interrupted(&track) =>
                            {
                                self.abort_automatic_recording_with_media(
                                    "Wiedergabe wurde vor dem Titelende unterbrochen",
                                    Some((reason, trigger.as_ref())),
                                );
                                false
                            }
                            _ => false,
                        };
                        if stop {
                            if let Err(error) = self.pause_webplayer() {
                                self.abort_automatic_recording(&error);
                            } else {
                                self.stop_recording();
                            }
                        }
                        match boundary {
                            tracks::TrackBoundary::Start => {
                                self.remember_durations([(track.id.clone(), duration)]);
                                self.previous_track_boundary =
                                    self.track_boundary.replace(TrackBoundaryObservation {
                                        track,
                                        start: position,
                                        end: None,
                                        duration,
                                        interrupted: false,
                                        interruption_reason: None,
                                        interruption_trigger: None,
                                        capture_started: self.process_recording_started,
                                        start_received_frame: received_frame(
                                            self.process_recording_started,
                                            received_at,
                                        ),
                                        end_received_frame: None,
                                        media_origin: None,
                                    });
                            }
                            tracks::TrackBoundary::End => {
                                if let Some(observation) = &mut self.track_boundary {
                                    if observation.track.id == track.id
                                        && observation.track.title == track.title
                                        && !observation.interrupted
                                    {
                                        observation.end = Some(position);
                                        observation.duration = duration;
                                        if let Some(origin) = observation.media_origin {
                                            app_log::debug(
                                                app_log::Area::Recognition,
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
                                            == self.process_recording_started
                                        {
                                            observation.end_received_frame = received_frame(
                                                self.process_recording_started,
                                                received_at,
                                            );
                                        }
                                    }
                                }
                            }
                            tracks::TrackBoundary::Interrupted => {
                                if let Some(observation) = &mut self.track_boundary {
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
                                                self.track_status =
                                                    "Ungültige Diagnose zum Medienereignis.".into();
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
                    // Nur für das Protokoll; Titelgrenzen und Aufnahme werten
                    // diese Meldung nicht aus.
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
                    self.track_boundary = None;
                    self.previous_track_boundary = None;
                    self.media_progress = None;
                    self.recognition_needs_sync = true;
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
                }) => {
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
                        self.selection_covers.clear();
                        self.selection = unique.into_iter().map(|track| (track, true)).collect();
                        self.analysis_started = None;
                    } else {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Veraltetes Ergebnis der Seitenanalyse {id} verworfen"),
                        );
                    }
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
                        Ok(image) => self.selection_cover_images.push((track, image)),
                        Err(error) => app_log::debug(
                            app_log::Area::Recognition,
                            format!("Coverbild für Titel {track} verworfen: {error}"),
                        ),
                    }
                }
                Err(error) => {
                    if self.selection_open && self.analysis_started.is_some() {
                        self.analysis_started = None;
                        self.analysis_error = format!("Seitenanalyse: {error}");
                        app_log::info(app_log::Area::Recognition, &self.analysis_error);
                    } else {
                        self.track_status = format!("Titelerkennung: {error}");
                        app_log::info(app_log::Area::Recognition, &self.track_status);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn render_recording(&mut self, ui: &mut egui::Ui) {
        self.render_output_format(ui);
        ui.label(
            egui::RichText::new(
                "Aufnahme: gesamter Standard-Audioausgang, einschließlich anderer Programme.",
            )
            .color(MUTED),
        );
        self.render_output_folder(ui);
        match &self.playing_title {
            Some(title) => {
                ui.label(format!("Aktueller Titel: {title}"));
            }
            None => {
                ui.label(
                    egui::RichText::new(
                        "Kein aktueller Titel erkannt; die Datei erhält einen Zeitstempel.",
                    )
                    .color(MUTED),
                );
            }
        }
        ui.horizontal(|ui| {
            if self.recording.is_none() {
                if ui
                    .add_enabled(
                        self.process_recording.is_none()
                            && self.conversion.is_none()
                            && !self.convert_page.running()
                            && matches!(
                                self.output_format,
                                Some(
                                    output_folder::OutputFormat::Wav
                                        | output_folder::OutputFormat::Flac
                                )
                            ),
                        egui::Button::new("Standard-Audioausgang aufnehmen"),
                    )
                    .clicked()
                {
                    if let (Some(folder), Some(format)) = (&self.output_folder, self.output_format)
                    {
                        let path = if let Some(title) = &self.playing_title {
                            output_folder::recording_path(folder, title, format)
                                .map_err(|error| error.to_string())
                        } else {
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|time| {
                                    folder.join(format!(
                                        "Aufnahme-{}-{}.wav",
                                        time.as_nanos(),
                                        std::process::id()
                                    ))
                                })
                                .map_err(|error| error.to_string())
                        };
                        app_log::info(
                            app_log::Area::Recording,
                            format!(
                                "Aufnahme des Standard-Audioausgangs angefordert; Titel: {}; Format: {}",
                                self.playing_title.as_deref().unwrap_or("nicht erkannt"),
                                format.label()
                            ),
                        );
                        match path {
                            Ok(path) => {
                                let target = path.display().to_string();
                                match loopback::LoopbackRecording::start(path) {
                                    Ok(recording) => {
                                        self.recording = Some(recording);
                                        self.recording_format = self.output_format;
                                        self.recording_status =
                                            "Aufnahme des Standard-Audioausgangs wird gestartet …"
                                                .into();
                                        app_log::info(
                                            app_log::Area::Recording,
                                            format!("Aufnahmeziel: {target}"),
                                        );
                                    }
                                    Err(error) => {
                                        self.recording_status = format!(
                                            "Aufnahme konnte nicht gestartet werden: {error}"
                                        );
                                        app_log::info(
                                            app_log::Area::Recording,
                                            &self.recording_status,
                                        );
                                    }
                                }
                            }
                            Err(error) => {
                                self.recording_status =
                                    format!("Dateiname konnte nicht erstellt werden: {error}");
                                app_log::info(app_log::Area::Recording, &self.recording_status);
                            }
                        }
                    } else {
                        self.recording_status =
                            "Bitte zuerst einen Ausgabeordner auswählen.".into();
                        app_log::info(app_log::Area::Recording, &self.recording_status);
                    }
                }
            } else if ui
                .add_enabled(
                    !self.recording_stopping,
                    egui::Button::new("Aufnahme stoppen"),
                )
                .clicked()
            {
                self.stop_recording();
            }
        });
        ui.separator();
        ui.label(
            egui::RichText::new(
                "Manuelle Webplayer-Aufnahme: Browserprozess des Webplayers. Andere Medien im selben Profil können mit aufgenommen werden. Titelstart und -ende müssen manuell gesteuert werden.",
            )
            .color(MUTED),
        );
        ui.horizontal(|ui| {
            self.render_webplayer_recording_button(ui, false);
            if self.process_recording.is_none()
                && ui
                    .add_enabled(
                        self.webplayer_recording_can_start(),
                        egui::Button::new("Diagnoseaufnahme starten"),
                    )
                    .on_hover_text("WAV zur Diagnose behalten; keine FLAC und kein Verlauf.")
                    .clicked()
            {
                self.start_process_recording(true);
            }
        });
        if !self.recording_status.is_empty() {
            ui.label(&self.recording_status);
        }
        self.render_track_progress(ui);
    }

    /// Titel-ID, Abspielposition und Dauer (Sekunden) des Titels, der während
    /// einer laufenden Aufnahme gerade wiedergegeben wird.
    #[cfg(target_os = "windows")]
    fn recorded_track_progress(&self) -> Option<(String, f64, f64)> {
        if self.recording.is_none() && self.process_recording.is_none() {
            return None;
        }
        let observation = self.track_boundary.as_ref()?;
        let (position, duration) = track_progress(observation, self.media_progress.as_ref())?;
        Some((observation.track.id.clone(), position, duration))
    }

    /// Balken mit Wiedergabefortschritt des aktuellen Titels, solange eine
    /// Aufnahme läuft. Die Werte stammen aus den Meldungen des Webplayers
    /// und sagen nichts über den Inhalt der Aufnahme aus.
    #[cfg(target_os = "windows")]
    fn render_track_progress(&self, ui: &mut egui::Ui) {
        if self.recording.is_none() && self.process_recording.is_none() {
            return;
        }
        let progress = self.track_boundary.as_ref().and_then(|observation| {
            track_progress(observation, self.media_progress.as_ref())
                .map(|values| (observation, values))
        });
        let Some((observation, (position, duration))) = progress else {
            ui.label(egui::RichText::new("Fortschritt: noch kein Titelstart erkannt").color(MUTED));
            return;
        };
        let fraction = (position / duration) as f32;
        let running = observation.end.is_none() && !observation.interrupted;
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_width(ui.available_width())
                .fill(TASK_PROGRESS)
                .text(format!(
                    "{} – {} von {} – {:.0} %",
                    observation.track.title,
                    clock(position),
                    clock(duration),
                    fraction * 100.0
                ))
                .animate(running),
        );
        if observation.interrupted {
            ui.label(
                egui::RichText::new("Wiedergabe unterbrochen; der Fortschritt steht.").color(MUTED),
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn webplayer_recording_can_start(&self) -> bool {
        self.recording_profile.is_some()
            && self.webview.is_some()
            && self.recording.is_none()
            && self.process_recording.is_none()
            && self.conversion.is_none()
            && !self.convert_page.running()
            && matches!(
                self.output_format,
                Some(output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac)
            )
    }

    #[cfg(target_os = "windows")]
    fn pause_webplayer(&self) -> Result<(), String> {
        self.webview
            .as_ref()
            .ok_or_else(|| "Webplayer ist nicht verfügbar".to_owned())?
            .evaluate_script(
                "document.querySelectorAll('audio,video').forEach(element => element.pause());",
            )
            .map_err(|error| format!("Wiedergabe konnte nicht angehalten werden: {error}"))
    }

    #[cfg(target_os = "windows")]
    fn retry_unverified_tasks(&mut self) {
        let Some(path) = &self.task_outputs_path else {
            self.track_status = "Aufgabenausgaben sind nicht verfügbar.".into();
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
                self.track_status =
                    "Aufgenommene Titel erneut vorgemerkt; Dateien bleiben erhalten.".into();
            }
            Err(error) => {
                self.track_status =
                    format!("Aufgabenstatus konnte nicht gespeichert werden: {error}");
            }
        }
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    /// Setzt eine Aufgabe auf „Vorgemerkt“ zurück: Ausgabestatus und
    /// Fehleranzeige verfallen, vorhandene Dateien bleiben erhalten.
    #[cfg(target_os = "windows")]
    fn reset_task(&mut self, id: &str) {
        if self.automatic_recording.is_some() {
            self.track_status =
                "Aufgaben können während der automatischen Aufnahme nicht zurückgesetzt werden."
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
                self.track_status = "Aufgabenausgaben sind nicht verfügbar.".into();
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            };
            let mut outputs = self.task_outputs.clone();
            outputs.remove(id);
            if let Err(error) = task_store::save_outputs(path, &outputs) {
                self.track_status =
                    format!("Aufgabenstatus konnte nicht gespeichert werden: {error}");
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
            self.task_outputs = outputs;
        }
        self.task_errors.remove(id);
        if self.task_aborts.remove(id).is_some() {
            self.save_task_aborts();
        }
        self.track_status =
            format!("„{title}“ zurückgesetzt; vorhandene Dateien bleiben erhalten.");
        app_log::info(app_log::Area::Tasks, &self.track_status);
    }

    #[cfg(target_os = "windows")]
    fn start_automatic_recording(&mut self, preferred: Option<&str>) {
        let error = if self.automatic_recording.is_some() {
            Some("Eine automatische Aufnahme läuft bereits.")
        } else if self.convert_page.running() {
            Some("Eine Konvertierung läuft; bitte warten oder sie abbrechen.")
        } else if self.tasks_load_error.is_some() {
            Some("Die Aufgabenliste konnte nicht geladen werden.")
        } else if self.task_outputs_error.is_some() || self.task_outputs_path.is_none() {
            Some("Der Status der Aufgabenausgaben konnte nicht geladen werden.")
        } else if self.tasks.is_empty() {
            Some("Es sind keine Titel vorgemerkt.")
        } else if self
            .tasks
            .iter()
            .all(|track| self.task_outputs.contains_key(&track.id))
        {
            Some("Keine offenen Aufgaben; aufgenommene Titel können erneut vorgemerkt werden.")
        } else if !self.webplayer_recording_can_start() || self.output_folder.is_none() {
            Some("Webplayer, Ausgabeordner und WAV oder FLAC werden benötigt.")
        } else if !self.recognition_enabled {
            Some("Die Titelerkennung muss eingeschaltet sein.")
        } else if !matches!(
            self.playback_state,
            Some(
                tracks::PlaybackState::Paused
                    | tracks::PlaybackState::Ended
                    | tracks::PlaybackState::NoMedia
            )
        ) {
            Some("Wiedergabe zuerst pausieren und auf den Webplayer warten.")
        } else {
            None
        };
        if let Some(error) = error {
            self.track_status = format!("Automatische Aufnahme nicht gestartet: {error}");
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        }
        let mut pending: Vec<_> = self
            .tasks
            .iter()
            .filter(|track| !self.task_outputs.contains_key(&track.id))
            .cloned()
            .collect();
        if let Some(id) = preferred {
            if let Some(index) = pending.iter().position(|track| track.id == id) {
                let track = pending.remove(index);
                pending.insert(0, track);
            } else {
                self.track_status = "Für diesen Titel liegt bereits eine Aufnahme vor; bitte zuerst erneut vormerken.".into();
                app_log::info(app_log::Area::Tasks, &self.track_status);
                return;
            }
        }
        let Some(run) = automatic_recording::Run::new(pending) else {
            self.track_status = "Automatische Aufnahme: ungültige Aufgabenliste.".into();
            app_log::info(app_log::Area::Tasks, &self.track_status);
            return;
        };
        self.track_status = format!("Automatische Aufnahme startet: {}", run.track().title);
        app_log::info(app_log::Area::Tasks, &self.track_status);
        let run_track_id = run.track().id.clone();
        self.automatic_recording = Some(run);
        self.page = Page::Music;
        self.task_errors.remove(&run_track_id);
        self.start_process_recording(false);
        if self.process_recording.is_none() {
            self.automatic_recording = None;
            self.track_status = self.recording_status.clone();
            self.task_errors
                .insert(run_track_id, self.recording_status.clone());
        }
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
        let Some(run) = self.automatic_recording.take() else {
            return;
        };
        let id = &run.track().id;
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
        self.track_status = format!("Automatische Aufnahme abgebrochen: {reason}");
        if let Some(error) = pause_error {
            self.track_status.push_str(&format!("; {error}"));
        }
        app_log::info(app_log::Area::Tasks, &self.track_status);
        if self.process_recording.is_some() && !self.recording_stopping {
            self.process_diagnostic = true;
            self.stop_recording();
        }
        if let Some(diagnosis) = diagnosis {
            self.task_aborts.insert(id.clone(), diagnosis);
            self.save_task_aborts();
        }
    }

    /// Merkt sich Laufzeiten vorgemerkter Titel und speichert sie, wenn sich
    /// etwas geändert hat. Titel außerhalb der Aufgabenliste und ungültige
    /// Werte werden übergangen.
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
                    let message =
                        format!("Abbruchdiagnosen konnten nicht gespeichert werden: {error}");
                    app_log::info(app_log::Area::Tasks, &message);
                    message
                });
    }

    #[cfg(target_os = "windows")]
    fn drive_automatic_recording(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now();
        let paused = matches!(
            self.playback_state,
            Some(
                tracks::PlaybackState::Paused
                    | tracks::PlaybackState::Ended
                    | tracks::PlaybackState::NoMedia
            )
        );
        let Some(run) = self.automatic_recording.as_mut() else {
            return;
        };
        match run.ready_for_capture(now, paused) {
            Ok(true) => {
                self.track_status = format!("Automatische Aufnahme startet: {}", run.track().title);
                app_log::info(app_log::Area::Tasks, &self.track_status);
                self.start_process_recording(false);
                if self.process_recording.is_none() {
                    self.abort_automatic_recording("Aufnahme konnte nicht gestartet werden");
                }
                return;
            }
            Err(()) => {
                self.abort_automatic_recording("Wiedergabe wurde nicht angehalten");
                return;
            }
            Ok(false) => {}
        }
        if run.playback_timed_out(now) {
            self.abort_automatic_recording("Wiedergabestart oder Titelende wurde nicht bestätigt");
            return;
        }
        if run.start_playback(now) {
            let track = run.track().clone();
            let script = format!(
                "(() => {{ const a = document.createElement('a'); a.href = '/tracks/{}?do=play'; document.body.appendChild(a); a.click(); a.remove(); }})();",
                track.id
            );
            let result = self
                .webview
                .as_ref()
                .ok_or_else(|| "Webplayer ist nicht verfügbar".to_owned())
                .and_then(|view| {
                    view.evaluate_script(&script)
                        .map_err(|error| error.to_string())
                });
            if let Err(error) = result {
                self.abort_automatic_recording(&format!("Wiedergabestart fehlgeschlagen: {error}"));
                return;
            }
            self.track_status = format!("Wiedergabestart angefordert: {}", track.title);
            app_log::info(app_log::Area::Tasks, &self.track_status);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    #[cfg(target_os = "windows")]
    fn render_webplayer_recording_button(
        &mut self,
        ui: &mut egui::Ui,
        compact: bool,
    ) -> egui::Response {
        let recording = self.process_recording.is_some();
        let response = ui
            .add_enabled(
                if recording {
                    !self.recording_stopping
                } else {
                    self.webplayer_recording_can_start()
                },
                egui::Button::new(if compact && recording {
                    "Stopp"
                } else if compact {
                    "Aufnahme"
                } else if recording {
                    "Webplayer-Aufnahme stoppen"
                } else {
                    "Webplayer-Aufnahme starten"
                }),
            )
            .on_hover_text(
                "Aufnahme starten, Titel abspielen und selbst stoppen. Benötigt den Webplayer und einen Ausgabeordner; alle Medien dieses Profils werden mitgeschnitten.",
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

    #[cfg(target_os = "windows")]
    fn start_process_recording(&mut self, diagnostic: bool) {
        let result = (|| {
            if self.convert_page.running() {
                return Err("Eine Konvertierung läuft; bitte warten oder sie abbrechen".to_owned());
            }
            let webview = self
                .webview
                .as_ref()
                .ok_or("Webplayer ist nicht verfügbar")?;
            if self.recording_profile.is_none() {
                return Err("Webplayer-Profil ist nicht geöffnet".to_owned());
            }
            let folder = self
                .output_folder
                .as_ref()
                .ok_or("Bitte zuerst einen Ausgabeordner auswählen")?;
            let format = self
                .output_format
                .ok_or("Ausgabeformat ist nicht verfügbar")?;
            if !matches!(
                format,
                output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac
            ) {
                return Err("Für Webplayer-Aufnahmen WAV oder FLAC wählen".to_owned());
            }
            let path = if let Some(run) = &self.automatic_recording {
                output_folder::recording_path(folder, &run.track().title, format)
                    .map_err(|error| error.to_string())?
            } else {
                let time = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|error| error.to_string())?;
                folder.join(format!(
                    "Webplayer-Aufnahme-{}-{}.wav",
                    time.as_nanos(),
                    std::process::id()
                ))
            };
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
                self.playing_title.as_deref().unwrap_or("nicht erkannt")
            ),
        );
        match result {
            Ok((recording, path, format)) => {
                app_log::info(
                    app_log::Area::Recording,
                    format!("{kind}: Ziel {}; Format {}", path.display(), format.label()),
                );
                self.process_recording = Some(recording);
                self.process_recording_path = Some(path);
                self.process_diagnostic = diagnostic;
                self.recording_format = Some(format);
                self.recording_status = "Webplayer-Aufnahme wird gestartet …".into();
            }
            Err(error) => {
                self.recording_status =
                    format!("Webplayer-Aufnahme konnte nicht gestartet werden: {error}");
                app_log::info(app_log::Area::Recording, &self.recording_status);
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn render_output_format(&mut self, ui: &mut egui::Ui) {
        if let Some(format) = self.output_format {
            let mut selected = format;
            ui.add_enabled_ui(
                self.recording.is_none()
                    && self.process_recording.is_none()
                    && self.conversion.is_none(),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Ausgabeformat:");
                        egui::ComboBox::from_id_salt("output_format")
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
                        self.output_format_status =
                            format!("Ausgabeformat konnte nicht gespeichert werden: {error}");
                        app_log::info(app_log::Area::Output, &self.output_format_status);
                    }
                }
            }
            if self.output_format == Some(output_folder::OutputFormat::Mp3) {
                ui.label(
                    egui::RichText::new(
                        "MP3 ist noch nicht integriert; für eine Aufnahme WAV oder FLAC wählen.",
                    )
                    .color(MUTED),
                );
            } else if self.output_format == Some(output_folder::OutputFormat::Flac) {
                ui.label(
                    egui::RichText::new(
                        "Die WAV-Aufnahme bleibt nach der FLAC-Konvertierung erhalten.",
                    )
                    .color(MUTED),
                );
            }
        }
        if !self.output_format_status.is_empty() {
            ui.label(
                egui::RichText::new(&self.output_format_status).color(egui::Color32::LIGHT_RED),
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn render_output_folder(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Ausgabeordner:");
            let folder = self
                .output_folder
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "Nicht festgelegt".into());
            ui.label(folder);
            if ui
                .add_enabled(
                    self.recording.is_none()
                        && self.process_recording.is_none()
                        && self.conversion.is_none(),
                    egui::Button::new("Ordner auswählen …"),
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
                        }
                        Err(error) => {
                            self.output_folder_status =
                                format!("Ausgabeordner konnte nicht gespeichert werden: {error}");
                            app_log::info(app_log::Area::Output, &self.output_folder_status);
                        }
                    },
                    Ok(None) => {
                        app_log::debug(app_log::Area::Output, "Ordnerauswahl abgebrochen");
                    }
                    Err(error) => {
                        self.output_folder_status =
                            format!("Ordnerdialog konnte nicht geöffnet werden: {error}");
                        app_log::info(app_log::Area::Output, &self.output_folder_status);
                    }
                }
            }
        });
        if !self.output_folder_status.is_empty() {
            ui.label(
                egui::RichText::new(&self.output_folder_status).color(egui::Color32::LIGHT_RED),
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn stop_recording(&mut self) {
        let result = if let Some(recording) = &self.recording {
            Some(recording.request_stop())
        } else {
            self.process_recording
                .as_ref()
                .map(process_loopback::ProcessRecording::request_stop)
        };
        if let Some(result) = result {
            match result {
                Ok(()) => {
                    self.recording_stopping = true;
                    self.recording_status = "Aufnahme wird abgeschlossen …".into();
                    app_log::info(app_log::Area::Recording, "Stopp der Aufnahme angefordert");
                }
                Err(error) => {
                    self.recording_status = format!("Stop fehlgeschlagen: {error}");
                    app_log::info(app_log::Area::Recording, &self.recording_status);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn log_capture_result<E: std::fmt::Display>(
        kind: &str,
        result: &Result<loopback::RecordingSummary, E>,
    ) {
        match result {
            Ok(summary) => app_log::info(
                app_log::Area::Recording,
                format!(
                    "{kind} beendet: {} ({} Frames)",
                    summary.info.path.display(),
                    summary.frames
                ),
            ),
            Err(error) => app_log::info(
                app_log::Area::Recording,
                format!("{kind} fehlgeschlagen: {error}"),
            ),
        }
    }

    #[cfg(target_os = "windows")]
    fn finish_capture(
        &mut self,
        ctx: &egui::Context,
        result: Result<loopback::RecordingSummary, String>,
    ) {
        let format = self.recording_format.take();
        self.recording_stopping = false;
        match result {
            Ok(summary) if format == Some(output_folder::OutputFormat::Flac) => {
                let path = summary.info.path.clone();
                if let Err(error) = self.start_flac_conversion(ctx, summary, None) {
                    self.finish_recording(
                        ctx,
                        Err(format!(
                            "{error}. WAV-Aufnahme bleibt erhalten: {}",
                            path.display()
                        )),
                    );
                }
            }
            Ok(summary) if format == Some(output_folder::OutputFormat::Wav) => {
                self.finish_recording(ctx, Ok(summary));
            }
            Ok(summary) => {
                self.finish_recording(
                    ctx,
                    Err(format!(
                        "Unbekanntes Aufnahmeformat. WAV-Aufnahme bleibt erhalten: {}",
                        summary.info.path.display()
                    )),
                );
            }
            Err(error) => self.finish_recording(ctx, Err(error)),
        }
    }

    #[cfg(target_os = "windows")]
    fn finish_process_capture(
        &mut self,
        ctx: &egui::Context,
        result: Result<process_loopback::CaptureResult, String>,
    ) {
        if !std::mem::take(&mut self.process_diagnostic) {
            match result {
                Ok(result) => {
                    let mut warning = result.warning;
                    if self.automatic_recording.is_some() {
                        let boundaries = "Titelanfang und -ende sind nicht samplegenau geprüft.";
                        match &mut warning {
                            Some(existing) => {
                                existing.push(' ');
                                existing.push_str(boundaries);
                            }
                            None => warning = Some(boundaries.into()),
                        }
                    }
                    self.conversion_warning = warning;
                    self.finish_capture(ctx, Ok(result.summary));
                }
                Err(error) => self.finish_capture(ctx, Err(error)),
            }
            return;
        }
        self.recording_format = None;
        self.recording_stopping = false;
        self.close_after_recording = false;
        self.page = Page::Settings;
        self.recording_status = match result {
            Ok(result) => match result.warning {
                Some(warning) => format!("Diagnose fehlgeschlagen: {warning}"),
                None => format!(
                    "Diagnose beendet; WAV zur Prüfung: {} ({} Frames). Keine FLAC, kein Verlauf, kein Aufgabenabschluss.",
                    result.summary.info.path.display(),
                    result.summary.frames
                ),
            },
            Err(error) => format!("Diagnose fehlgeschlagen: {error}"),
        };
        app_log::info(app_log::Area::Recording, &self.recording_status);
    }

    #[cfg(target_os = "windows")]
    fn finish_recording(
        &mut self,
        ctx: &egui::Context,
        result: Result<loopback::RecordingSummary, String>,
    ) {
        let output_path = result
            .as_ref()
            .ok()
            .map(|summary| summary.info.path.clone());
        let warning = self.conversion_warning.take();
        let (success, status) = match (result, warning) {
            (Ok(summary), Some(warning)) => (
                false,
                format!(
                    "Ausgabe: {} ({} Frames). {warning} Kein Verlaufseintrag.",
                    summary.info.path.display(),
                    summary.frames
                ),
            ),
            (Err(error), Some(warning)) => (false, format!("{error}. {warning}")),
            (Ok(summary), None) => {
                let saved = format!(
                    "Gespeichert: {} ({} Frames)",
                    summary.info.path.display(),
                    summary.frames
                );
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
                        format!("{saved}; Verlauf konnte nicht gespeichert werden: {error}"),
                    ),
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
        self.recording_status = status;
        if self.automatic_recording.is_some() {
            if let Some(output) = output_path {
                let saved = self
                    .automatic_recording
                    .as_ref()
                    .zip(self.task_outputs_path.as_ref())
                    .ok_or_else(|| "Aufgabenstatus ist nicht verfügbar".to_owned())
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
                        if let Some(run) = &self.automatic_recording {
                            self.task_errors.remove(&run.track().id);
                        }
                        let advanced = self
                            .automatic_recording
                            .as_mut()
                            .is_some_and(|run| run.advance(std::time::Instant::now()));
                        if advanced {
                            self.track_status =
                                "Ausgabe gespeichert; nächster Titel wird vorbereitet.".into();
                            self.page = Page::Music;
                            if self.playback_state == Some(tracks::PlaybackState::Playing) {
                                if let Err(error) = self.pause_webplayer() {
                                    self.abort_automatic_recording(&error);
                                }
                            }
                        } else {
                            self.automatic_recording = None;
                            self.track_status = "Aufgaben bearbeitet.".into();
                        }
                        app_log::info(app_log::Area::Tasks, &self.track_status);
                    }
                    Err(error) => {
                        self.recording_status.push_str(&format!(
                            " Aufgabenstatus konnte nicht gespeichert werden: {error}"
                        ));
                        self.abort_automatic_recording(
                            "Aufgabenstatus konnte nicht gespeichert werden",
                        );
                    }
                }
            } else {
                self.abort_automatic_recording("Ausgabe konnte nicht erstellt werden");
            }
        }
        if !success && self.automatic_recording.is_none() {
            self.page = Page::Settings;
        }
        if self.close_after_recording {
            self.close_after_recording = false;
            if success {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn start_flac_conversion(
        &mut self,
        ctx: &egui::Context,
        mut summary: loopback::RecordingSummary,
        frames: Option<std::ops::Range<u32>>,
    ) -> Result<(), String> {
        let wav = summary.info.path.clone();
        let destination = if wav.extension().is_some_and(|ext| ext == "part") {
            let mut filename = wav
                .file_name()
                .ok_or("Teilaufnahme hat keinen Dateinamen")?
                .to_os_string();
            filename.push(".flac");
            wav.with_file_name(filename)
        } else {
            wav.with_extension("flac")
        };
        app_log::info(
            app_log::Area::Output,
            format!(
                "FLAC-Konvertierung: {} → {}",
                wav.display(),
                destination.display()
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
        let (sender, receiver) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("flac-conversion".into())
            .spawn(move || {
                let conversion = match &frames {
                    Some(range) => flac::convert_wav_range(&wav, &destination, range.clone()),
                    None => flac::convert_wav(&wav, &destination),
                };
                let result = conversion
                    .map_err(|error| {
                        format!(
                            "FLAC-Konvertierung fehlgeschlagen: {error}. WAV-Aufnahme bleibt erhalten: {}",
                            wav.display()
                        )
                    })
                    .map(|()| {
                        summary.info.path = destination;
                        if let Some(range) = frames {
                            summary.frames = u64::from(range.end - range.start);
                        }
                        summary
                    });
                if sender.send(result).is_ok() {
                    repaint.request_repaint();
                }
            })
            .map_err(|error| format!("FLAC-Arbeiter konnte nicht gestartet werden: {error}"))?;
        self.conversion = Some(receiver);
        self.recording_status = "FLAC-Konvertierung läuft …".into();
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn poll_recording(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;

        if let Some(recording) = &self.recording {
            loop {
                match recording.try_event() {
                    Ok(loopback::LoopbackEvent::Started(info)) => {
                        app_log::info(
                            app_log::Area::Recording,
                            format!(
                                "Aufnahme läuft: {} Hz, {} Kanäle",
                                info.sample_rate, info.channels
                            ),
                        );
                        if !self.recording_stopping {
                            self.recording_status = format!(
                                "Aufnahme des Standard-Audioausgangs läuft: {} ({} Hz, {} Kanäle)",
                                info.path.display(),
                                info.sample_rate,
                                info.channels
                            );
                        }
                    }
                    Ok(loopback::LoopbackEvent::Finished(result)) => {
                        Self::log_capture_result("Aufnahme", &result);
                        self.recording = None;
                        self.finish_capture(ctx, result.map_err(|error| format!(
                            "Aufnahme fehlgeschlagen: {error}. Eine unvollständige WAV-Datei kann verbleiben."
                        )));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.recording_status = "Aufnahmearbeiter unerwartet beendet; WAV-Datei möglicherweise unvollständig.".into();
                        app_log::info(app_log::Area::Recording, &self.recording_status);
                        self.recording = None;
                        self.recording_format = None;
                        self.recording_stopping = false;
                        self.page = Page::Settings;
                        if self.close_after_recording {
                            self.close_after_recording = false;
                        }
                        break;
                    }
                }
            }
        }
        if let Some(recording) = &self.process_recording {
            loop {
                match recording.try_event() {
                    Ok(process_loopback::Event::Started(started)) => {
                        app_log::info(app_log::Area::Recording, "Webplayer-Aufnahme läuft");
                        app_log::debug(
                            app_log::Area::Recording,
                            format!("Aufnahmebeginn QPC {started} (100 ns)"),
                        );
                        self.process_recording_started = Some(started);
                        if let Some(run) = &mut self.automatic_recording {
                            run.capture_started(std::time::Instant::now());
                        }
                        if !self.recording_stopping {
                            self.recording_status = "Webplayer-Aufnahme läuft.".into();
                        }
                    }
                    Ok(process_loopback::Event::Finished(mut result)) => {
                        match &result {
                            Ok(result) => {
                                app_log::info(
                                    app_log::Area::Recording,
                                    format!(
                                        "Webplayer-Aufnahme beendet: {} ({} Frames)",
                                        result.summary.info.path.display(),
                                        result.summary.frames
                                    ),
                                );
                                if let Some(warning) = &result.warning {
                                    app_log::info(app_log::Area::Recording, warning);
                                }
                            }
                            Err(error) => app_log::info(
                                app_log::Area::Recording,
                                format!("Webplayer-Aufnahme fehlgeschlagen: {error}"),
                            ),
                        }
                        let interrupted_automatic =
                            self.automatic_recording.as_ref().is_some_and(|run| {
                                run.phase() != automatic_recording::Phase::Stopping
                                    || result.as_ref().map_or(true, |capture| capture.incomplete)
                            });
                        self.process_recording = None;
                        if interrupted_automatic {
                            if let Ok(capture) = &mut result {
                                let message =
                                    "Automatische Aufnahme vor dem bestätigten Titelende beendet.";
                                match &mut capture.warning {
                                    Some(warning) => {
                                        warning.push(' ');
                                        warning.push_str(message);
                                    }
                                    None => capture.warning = Some(message.into()),
                                }
                            }
                            self.abort_automatic_recording("Aufnahme wurde vorzeitig beendet");
                        }
                        self.process_recording_path = None;
                        self.process_recording_started = None;
                        let result = result
                            .map_err(|error| format!("Webplayer-Aufnahme fehlgeschlagen: {error}"));
                        self.finish_process_capture(ctx, result);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.abort_automatic_recording("Aufnahmearbeiter unerwartet beendet");
                        self.process_recording = None;
                        self.process_recording_started = None;
                        self.process_diagnostic = false;
                        let path = self.process_recording_path.take();
                        self.recording_format = None;
                        self.recording_stopping = false;
                        self.close_after_recording = false;
                        self.page = Page::Settings;
                        self.recording_status = format!(
                            "Webplayer-Aufnahmearbeiter unerwartet beendet; eine unvollständige Datei kann verbleiben{}.",
                            path.map(|path| format!(": {}", path.display())).unwrap_or_default()
                        );
                        app_log::info(app_log::Area::Recording, &self.recording_status);
                        break;
                    }
                }
            }
        }
        if let Some(conversion) = &self.conversion {
            match conversion.try_recv() {
                Ok(result) => {
                    self.conversion = None;
                    self.finish_recording(ctx, result);
                }
                Err(TryRecvError::Disconnected) => {
                    self.conversion = None;
                    self.finish_recording(
                        ctx,
                        Err(
                            "FLAC-Arbeiter unerwartet beendet; die WAV-Aufnahme bleibt erhalten."
                                .into(),
                        ),
                    );
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.recording.is_some() || self.process_recording.is_some() || self.conversion.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    #[cfg(target_os = "windows")]
    fn prepare_recording_environment(&mut self, ctx: &egui::Context) -> bool {
        if self.recording_profile.is_none() {
            match output_folder::app_data_dir()
                .and_then(|base| recording_profile::RecordingProfile::acquire(&base))
            {
                Ok(profile) => {
                    self.recording_profile = Some(profile);
                    app_log::debug(app_log::Area::Webplayer, "Webplayer-Profil gesperrt");
                }
                Err(error) => {
                    let message = format!("Webplayer-Profil konnte nicht geöffnet werden: {error}");
                    app_log::info(app_log::Area::Webplayer, &message);
                    self.webview_error = Some(message);
                    return false;
                }
            }
        }
        if self.recording_environment.is_some() {
            return true;
        }
        if self.pending_recording_environment.is_none() {
            let started = std::time::Instant::now();
            let Some(profile) = &self.recording_profile else {
                let message = "Webplayer-Profil ist nicht verfügbar.".to_owned();
                app_log::info(app_log::Area::Webplayer, &message);
                self.webview_error = Some(message);
                return false;
            };
            match exclusive_webview::PendingEnvironment::start(profile.path(), ctx.clone(), started)
            {
                Ok(pending) => {
                    self.pending_recording_environment = Some((pending, started));
                    app_log::debug(
                        app_log::Area::Webplayer,
                        "Exklusive WebView2-Umgebung angefordert",
                    );
                }
                Err(error) => {
                    let message = format!("Webplayer-Profil konnte nicht geöffnet werden: {error}");
                    app_log::info(app_log::Area::Webplayer, &message);
                    self.webview_error = Some(message);
                    ctx.request_repaint();
                    return false;
                }
            }
        }
        let Some((pending, started)) = &self.pending_recording_environment else {
            return false;
        };
        match pending.poll(started.elapsed()) {
            Ok(Some(environment)) => {
                self.pending_recording_environment = None;
                self.recording_environment = Some(environment);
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
                self.pending_recording_environment = None;
                let message = format!("Webplayer-Profil konnte nicht geöffnet werden: {error}");
                app_log::info(app_log::Area::Webplayer, &message);
                self.webview_error = Some(message);
                ctx.request_repaint();
                false
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn update_webview(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use wry::WebViewBuilderExtWindows;

        let visible = self.page == Page::Music && !self.selection_open;
        if self.screenshot_path.is_some() || self.webview_error.is_some() {
            return;
        }

        let result = if visible {
            if let Some(rect) = self.webview_rect.filter(|rect| rect.is_positive()) {
                let pixels_per_point = ctx.pixels_per_point();
                let bounds = wry::Rect {
                    position: wry::dpi::PhysicalPosition::new(
                        (rect.min.x * pixels_per_point).round() as i32,
                        (rect.min.y * pixels_per_point).round() as i32,
                    )
                    .into(),
                    size: wry::dpi::PhysicalSize::new(
                        (rect.width() * pixels_per_point).round() as u32,
                        (rect.height() * pixels_per_point).round() as u32,
                    )
                    .into(),
                };
                if let Some(webview) = &self.webview {
                    webview
                        .set_bounds(bounds)
                        .and_then(|()| webview.set_visible(true))
                } else {
                    if !self.prepare_recording_environment(ctx) {
                        return;
                    }
                    if self.webview_context.is_none() {
                        let Some(profile) = &self.recording_profile else {
                            let message = "Webplayer-Profil ist nicht verfügbar.".to_owned();
                            app_log::info(app_log::Area::Webplayer, &message);
                            self.webview_error = Some(message);
                            return;
                        };
                        self.webview_context =
                            Some(wry::WebContext::new(Some(profile.path().to_path_buf())));
                    }
                    let Some(context) = self.webview_context.as_mut() else {
                        self.webview_error = Some("Webplayer-Profil ist nicht verfügbar.".into());
                        ctx.request_repaint();
                        return;
                    };
                    let sender = self.track_sender.clone();
                    let navigation_sender = self.track_sender.clone();
                    let repaint = ctx.clone();
                    let navigation_repaint = ctx.clone();
                    app_log::info(app_log::Area::Webplayer, "Webansicht wird erzeugt");
                    let Some(environment) = &self.recording_environment else {
                        let message =
                            "Exklusive Webplayer-Umgebung ist nicht verfügbar.".to_owned();
                        app_log::info(app_log::Area::Webplayer, &message);
                        self.webview_error = Some(message);
                        return;
                    };
                    wry::WebViewBuilder::new_with_web_context(context)
                        .with_environment(environment.clone())
                        .with_url("https://music.amazon.de/")
                        .with_bounds(bounds)
                        .with_navigation_handler(move |_| {
                            // Die Adresse bleibt draußen, sie kann Parameter enthalten.
                            app_log::debug(app_log::Area::Webplayer, "Seitennavigation");
                            let title_reset = navigation_sender
                                .send(Ok(tracks::Message::NowPlaying { title: None }));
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
                        .with_initialization_script(include_str!("webplayer_tracks.js"))
                        .with_ipc_handler(move |request| {
                            if request.uri().scheme_str() != Some("https")
                                || request.uri().host() != Some("music.amazon.de")
                            {
                                app_log::debug(
                                    app_log::Area::Webplayer,
                                    "Nachricht von fremder Herkunft verworfen",
                                );
                                return;
                            }
                            let mut message = if request.body().len() > 1_000_000 {
                                Err("Nachricht ist zu groß".into())
                            } else {
                                serde_json::from_str(request.body())
                                    .map_err(|error| format!("Ungültige Nachricht: {error}"))
                            };
                            match &mut message {
                                Ok(tracks::Message::TrackBoundary { received_at, .. })
                                | Ok(tracks::Message::MediaPosition { received_at, .. }) => {
                                    *received_at = Some(process_capture::clock_now());
                                }
                                _ => {}
                            }
                            if sender.send(message).is_ok() {
                                repaint.request_repaint();
                            }
                        })
                        .build_as_child(frame)
                        .map(|webview| self.webview = Some(webview))
                }
            } else {
                Ok(())
            }
        } else if let Some(webview) = &self.webview {
            webview.set_visible(false)
        } else {
            Ok(())
        };

        if let Err(error) = result {
            self.webview = None;
            let message = format!(
                "Webplayer konnte nicht gestartet werden: {error}. WebView2 Runtime prüfen."
            );
            app_log::info(app_log::Area::Webplayer, &message);
            self.webview_error = Some(message);
            ctx.request_repaint();
        }
        if self.recognition_needs_sync {
            if let Some(webview) = &self.webview {
                let script = format!(
                    "if (window.__audioLibrarySetRecognition) window.__audioLibrarySetRecognition({});",
                    self.recognition_enabled
                );
                match webview.evaluate_script(&script) {
                    Ok(()) => {
                        self.recognition_needs_sync = false;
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
                        self.recognition_needs_sync = false;
                        self.track_status =
                            format!("Erkennung konnte nicht umgeschaltet werden: {error}");
                        app_log::info(app_log::Area::Recognition, &self.track_status);
                    }
                }
            }
        }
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
                    ui.label(egui::RichText::new("▤").size(48.0).color(ACCENT));
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(title).size(20.0));
                    ui.label(egui::RichText::new(description).color(MUTED));
                });
            });
        });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        ui.vertical(|ui| {
            ui.set_max_width(640.0);
            ui.heading("Einstellungen");
            ui.separator();
            ui.add_space(12.0);
            ui.heading("Aufnahme");
            #[cfg(target_os = "windows")]
            self.render_recording(ui);
            #[cfg(not(target_os = "windows"))]
            ui.label("Die Auswahl des Ausgabeordners ist nur unter Windows verfügbar.");
            ui.add_space(12.0);
            ui.label("Die Einstellungen des Originals sind hier nicht nachgebildet.");
        });
    }

    /// Eigenes Betriebssystemfenster, damit das Protokoll neben der
    /// eingebetteten Webansicht sichtbar bleibt; ein egui-Fenster läge
    /// dahinter.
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
                .with_title("Protokoll")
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
        use egui::viewport::ResizeDirection::*;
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
                // egui-winit reicht BeginResize an Window::drag_resize_window weiter.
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
                    // Glyphen: Microsoft Learn, Segoe Fluent Icons, Abschnitt Chrome.
                    if Self::log_caption_button(ui, "\u{e8bb}", "×", "Schließen", None, true)
                        .clicked()
                    {
                        send(egui::ViewportCommand::Close);
                    }
                    let (symbol, fallback, hint) = if maximized {
                        ("\u{e923}", "❐", "Wiederherstellen")
                    } else {
                        ("\u{e922}", "□", "Maximieren")
                    };
                    if Self::log_caption_button(ui, symbol, fallback, hint, None, false).clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    }
                    if Self::log_caption_button(ui, "\u{e921}", "−", "Minimieren", None, false)
                        .clicked()
                    {
                        send(egui::ViewportCommand::Minimized(true));
                    }
                    let hint = if *pinned {
                        "Anheften lösen"
                    } else {
                        "Immer im Vordergrund"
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
                        "Protokoll",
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

    fn render_log(ui: &mut egui::Ui, book: &mut app_log::Logbook) {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut book.show_info, "INFO");
            ui.checkbox(&mut book.show_debug, "DEBUG");
            ui.add_space(8.0);
            egui::ComboBox::from_id_salt("log_area")
                .selected_text(book.area.map_or("Alle Bereiche", app_log::Area::label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut book.area, None, "Alle Bereiche");
                    for area in app_log::Area::ALL {
                        ui.selectable_value(&mut book.area, Some(area), area.label());
                    }
                });
            ui.add_space(8.0);
            ui.checkbox(&mut book.follow, "Mitlaufen");
            if ui
                .button("Kopieren")
                .on_hover_text("Kopiert die angezeigten Meldungen in die Zwischenablage.")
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
            let color = match entry.level {
                app_log::Level::Info => egui::Color32::from_gray(225),
                app_log::Level::Debug => MUTED,
            };
            if !layout.text.is_empty() {
                layout.append("\n", 0.0, egui::TextFormat::simple(font.clone(), color));
            }
            layout.append(
                &app_log::line(entry, app_log::local_clock),
                0.0,
                egui::TextFormat::simple(font.clone(), color),
            );
        }
        // Lange Meldungen brechen an der Fensterbreite um; deshalb wird nur
        // senkrecht gescrollt.
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        // Die neueste Meldung steht oben; Mitlaufen hält die Ansicht dort.
        if book.follow {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            let id = ui.make_persistent_id("log_text");
            let layout_id = id.with("layout");
            let selecting = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .is_some_and(|range| !range.is_empty());
            // Neue Meldungen stehen oben. Solange Text markiert ist, muss
            // die Auswahl auf dieselbe Textfassung zeigen.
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
            if let Some(range) = output
                .cursor_range
                .filter(|range| output.response.secondary_clicked() && !range.is_empty())
            {
                ui.ctx().copy_text(range.slice_str(text).to_owned());
                output.state.cursor.set_char_range(None);
                output.state.store(ui.ctx(), output.response.id);
                ui.ctx().request_repaint();
            }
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
            .flat_map(|pixel| pixel.to_array())
            .collect();
        let buffer = image::RgbaImage::from_raw(
            image.resolution()[0] as u32,
            image.resolution()[1] as u32,
            pixels,
        )
        .ok_or_else(|| "Screenshot-Dimensionen sind ungültig".to_owned())?;
        buffer.save(path).map_err(|error| error.to_string())
    }
}

impl eframe::App for AudioLibraryApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        #[cfg(target_os = "windows")]
        {
            self.poll_recording(ctx);
            self.poll_tracks();
            self.drive_automatic_recording(ctx);
            if (self.recording.is_some()
                || self.process_recording.is_some()
                || self.conversion.is_some())
                && ctx.input(|input| input.viewport().close_requested())
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if !self.close_after_recording {
                    app_log::info(
                        app_log::Area::App,
                        "Beenden angefordert; die App schließt nach Abschluss der Aufnahme",
                    );
                }
                self.close_after_recording = true;
                if (self.recording.is_some() || self.process_recording.is_some())
                    && !self.recording_stopping
                {
                    self.stop_recording();
                }
            }
        }
        self.render_sidebar(ui);
        self.render_top_bar(ui);
        self.render_content(ui);
        if let Some(started) = self.analysis_started {
            if started.elapsed() > std::time::Duration::from_secs(10) {
                self.analysis_started = None;
                self.analysis_error = "Die Seitenanalyse hat nicht geantwortet.".into();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        self.render_track_selection(ctx);
        #[cfg(target_os = "windows")]
        self.render_delete_dialog(ctx);
        #[cfg(target_os = "windows")]
        self.update_webview(ctx, _frame);
        // Jede neue Meldung fordert über `app_log::connect` ein Neuzeichnen
        // an, auch wenn sie aus einem anderen Thread stammt.
        self.logbook.pull();
        if self.logbook.open {
            self.render_log_window(ctx);
        }

        if self.screenshot_path.is_some() && !self.screenshot_requested {
            self.screenshot_requested = true;
            if let Some(path) = self.screenshot_path.clone() {
                let callback_ctx = ctx.clone();
                ctx.request_screenshot(move |image| {
                    if let Err(error) = Self::save_screenshot(&path, &image) {
                        eprintln!("Screenshot konnte nicht gespeichert werden: {error}");
                    }
                    callback_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }
    }
}

/// Sperre gegen eine zweite Instanz. `None`, wenn schon eine läuft;
/// `Err` mit Grund, wenn sich die Sperre nicht einrichten ließ – dann
/// startet die App trotzdem.
#[cfg(target_os = "windows")]
fn claim_single_instance() -> Option<Result<single_instance::InstanceLock, String>> {
    let folder = match output_folder::app_data_dir() {
        Ok(folder) => folder,
        Err(error) => return Some(Err(format!("Datenordner unbekannt: {error}"))),
    };
    if let Err(error) = std::fs::create_dir_all(&folder) {
        return Some(Err(format!(
            "Datenordner kann nicht angelegt werden: {error}"
        )));
    }
    match single_instance::claim(&folder.join("instance.lock")) {
        single_instance::Claim::Acquired(lock) => Some(Ok(lock)),
        single_instance::Claim::Unavailable(reason) => Some(Err(reason)),
        single_instance::Claim::Taken => None,
    }
}

fn main() -> Result<(), eframe::Error> {
    let mut args = std::env::args().skip(1);
    let screenshot_path = match args.next().as_deref() {
        Some("--screenshot") => args.next().map(PathBuf::from),
        _ => None,
    };

    let icon = image::load_from_memory(include_bytes!("../assets/app-icon.png"))
        .expect("Das eingebettete App-Icon muss ein gültiges PNG sein")
        .into_rgba8();
    let (width, height) = icon.dimensions();
    let options = eframe::NativeOptions {
        // Feste Startlage auf dem Hauptbildschirm: links neben der Mitte,
        // knapp unter dem oberen Rand. Die Position bezieht sich auf den
        // äußeren Fensterrahmen.
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 908.0])
            .with_position([201.0, 68.0])
            .with_icon(egui::IconData {
                rgba: icon.into_raw(),
                width,
                height,
            }),
        ..Default::default()
    };

    // Die Sperre gilt bis zum Ende von `main`; eine zweite Instanz meldet
    // sich und endet, bevor sie Daten oder Browserprofil anfasst.
    #[cfg(target_os = "windows")]
    let instance = match claim_single_instance() {
        Some(instance) => instance,
        None => {
            single_instance::show_already_running();
            return Ok(());
        }
    };
    #[cfg(target_os = "windows")]
    let instance_note: Result<(), String> = instance.as_ref().map(|_| ()).map_err(Clone::clone);

    let title = format!("openAudioLibrary v{}", env!("CARGO_PKG_VERSION"));
    eframe::run_native(
        &title,
        options,
        Box::new(move |creation_context| {
            AudioLibraryApp::configure_style(&creation_context.egui_ctx);
            // Vor dem Anlegen verbinden, damit Meldungen beim Laden der
            // gespeicherten Daten schon ankommen.
            let repaint = creation_context.egui_ctx.clone();
            let log = app_log::connect(move || repaint.request_repaint());
            app_log::info(
                app_log::Area::App,
                format!("openAudioLibrary v{} gestartet", env!("CARGO_PKG_VERSION")),
            );
            let mut app = AudioLibraryApp::new(screenshot_path);
            app.logbook.attach(log);
            #[cfg(target_os = "windows")]
            {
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

#[cfg(all(test, target_os = "windows"))]
mod ui_tests {
    use super::*;

    // Ohne Renderer werden die Texturänderungen eines Testbilds nie übernommen;
    // egui verlangt, dass sie dann ausdrücklich verworfen werden.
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

        app.automatic_recording = automatic_recording::Run::new(app.tasks.clone());
        app.reset_task(&track.id);
        assert!(app.task_outputs.contains_key(&track.id));
        app.automatic_recording = None;

        app.reset_task(&track.id);
        assert!(!app.task_outputs.contains_key(&track.id));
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
            assert!(app.recognition_needs_sync);
            assert!(!app.selection_open);
            app.recognition_needs_sync = false;
            if enabled {
                app.detected_tracks.push(tracks::Track {
                    id: "A1".into(),
                    title: "Testtitel".into(),
                });
            } else {
                assert!(app.detected_tracks.is_empty());
            }
        }
        app.track_sender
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
    fn music_recording_button_requires_recording_profile_and_webview() {
        let ctx = egui::Context::default();
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let mut enabled = true;
        discard_output(ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                enabled = app.render_webplayer_recording_button(ui, true).enabled();
            });
        }));
        assert!(!enabled);
        assert!(app.process_recording.is_none());
    }

    #[test]
    fn playback_observation_can_be_reset() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.track_sender
            .send(Ok(tracks::Message::CurrentTrack {
                track: Some(tracks::Track {
                    id: "B123".into(),
                    title: "Testtitel".into(),
                }),
            }))
            .unwrap();
        app.track_sender
            .send(Ok(tracks::Message::Playback {
                state: Some(tracks::PlaybackState::Paused),
            }))
            .unwrap();
        app.poll_tracks();
        assert_eq!(app.playback_state, Some(tracks::PlaybackState::Paused));
        assert_eq!(
            app.current_track.as_ref().map(|track| &*track.id),
            Some("B123")
        );
        app.track_sender
            .send(Ok(tracks::Message::Playback { state: None }))
            .unwrap();
        app.track_sender
            .send(Ok(tracks::Message::CurrentTrack { track: None }))
            .unwrap();
        app.poll_tracks();
        assert_eq!(app.playback_state, None);
        assert!(app.current_track.is_none());
    }

    #[test]
    fn next_track_preserves_previous_boundary_observation() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.process_recording_started = Some(10_000_000);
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
            app.track_sender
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
            app.track_sender
                .send(Ok(tracks::Message::CurrentTrack { track: None }))
                .unwrap();
        }
        app.poll_tracks();
        let previous = app.previous_track_boundary.as_ref().unwrap();
        assert_eq!(previous.track.id, "A1");
        assert_eq!(previous.end, Some(10.0));
        assert_eq!(previous.start_received_frame, Some(48_000));
        assert_eq!(previous.end_received_frame, Some(528_000));
        let current = app.track_boundary.as_ref().unwrap();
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
            app.track_sender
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
        let observation = app.track_boundary.as_ref().unwrap();
        assert_eq!(observation.duration, 262.1);
        assert_eq!(observation.end, None);

        app.track_sender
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
        let observation = app.track_boundary.as_ref().unwrap();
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
        app.track_sender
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
        // QPC and positions from timeupdate events measured in the web player on 04.12.2026.
        for (position, received_at) in [(0.043, 935_309_250), (0.304, 937_919_930)] {
            app.track_sender
                .send(Ok(tracks::Message::MediaPosition {
                    track: track.clone(),
                    position,
                    received_at: Some(received_at),
                }))
                .unwrap();
        }
        app.track_sender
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
            app.track_boundary.as_ref().unwrap().media_origin,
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

        // Der Webplayer-Beobachter meldet „paused“ beziehungsweise
        // „clock_mismatch“ unabhängig vom auslösenden Ereignis.
        for (reason, event, duration, expected) in [
            ("paused", "pause", "10.0", "Medienelement pausiert"),
            (
                "clock_mismatch",
                "timeupdate",
                "null",
                "Medienfortschritt und Beobachtungszeit weichen ab",
            ),
        ] {
            let now = std::time::Instant::now();
            let mut run = automatic_recording::Run::new(vec![track.clone()]).unwrap();
            run.capture_started(now);
            assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
            assert!(run.playback_started(&track, now, 10.0));
            app.automatic_recording = Some(run);
            let json = format!(
                r#"{{"type":"track_boundary","boundary":"interrupted","track":{{"id":"A1","title":"Testtitel"}},"position":5.0,"duration":10.0,"reason":"{reason}","trigger":{{"event":"{event}","position":5.125,"duration":{duration}}}}}"#
            );
            app.track_sender
                .send(Ok(serde_json::from_str(&json).unwrap()))
                .unwrap();
            app.poll_tracks();
            assert!(app.automatic_recording.is_none());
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
                assert!(!details.contains("pausiert"));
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
            app.track_sender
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
        let observation = app.track_boundary.as_ref().unwrap();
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

        app.track_sender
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
        app.process_recording_started = Some(10_000_000);
        app.track_sender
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
        app.process_recording_started = Some(30_000_000);
        app.track_sender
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
        let observation = app.track_boundary.as_ref().unwrap();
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
        app.process_recording =
            Some(process_loopback::ProcessRecording::start(0, path.clone()).unwrap());
        app.process_recording_path = Some(path.clone());
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.process_recording.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.process_recording.is_none(),
            "Aufnahmearbeiter antwortete nicht: {}",
            app.recording_status
        );
        assert!(app.recording_status.contains("fehlgeschlagen"));
        assert!(app.conversion.is_none());
        assert_eq!(app.tasks.len(), 1);
        assert!(!path.exists());
        assert!(!path.with_extension("flac").exists());
    }

    #[test]
    fn diagnostic_capture_never_starts_conversion_or_completes_a_task() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.wav");
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![tracks::Track {
            id: "B123".into(),
            title: "Testtitel".into(),
        }];
        let history_count = app.history.len();
        app.process_diagnostic = true;
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        app.recording_stopping = true;
        app.finish_process_capture(
            &egui::Context::default(),
            Ok(process_loopback::CaptureResult {
                summary: loopback::RecordingSummary {
                    info: loopback::RecordingInfo {
                        path: path.clone(),
                        sample_rate: 48_000,
                        channels: 2,
                    },
                    frames: 480,
                },
                warning: None,
                incomplete: false,
            }),
        );
        assert!(app.recording_status.contains("Keine FLAC, kein Verlauf"));
        assert!(!app.process_diagnostic);
        assert!(!app.recording_stopping);
        assert!(app.conversion.is_none());
        assert!(app.recording_format.is_none());
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.history.len(), history_count);
        assert!(!path.with_extension("flac").exists());
        app.process_diagnostic = true;
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        app.finish_process_capture(&egui::Context::default(), Err("Lücke".into()));
        assert!(app
            .recording_status
            .contains("Diagnose fehlgeschlagen: Lücke"));
        assert!(app.recording_format.is_none());
        assert!(app.conversion.is_none());
        assert_eq!(app.tasks.len(), 1);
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
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        let ctx = egui::Context::default();
        let captured = process_loopback::checked_summary(
            process_capture::Summary {
                frames: 480,
                reason: process_capture::EndReason::Stopped,
                timeline: process_capture::Report {
                    gaps: 1,
                    gap_frames: 120,
                    gap_span: Some((120, 240)),
                    ..process_capture::Report::default()
                },
                timing: process_capture::CaptureTiming::default(),
            },
            path.clone(),
        )
        .unwrap();
        app.finish_process_capture(&ctx, Ok(captured));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.conversion.is_none(), "Konvertierung antwortete nicht");
        assert!(path.exists());
        assert!(path.with_extension("flac").exists());
        assert!(app.recording_status.contains("Ausgabe:"));
        assert!(app.recording_status.contains("1 Lücken mit 120"));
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
        app.automatic_recording = Some(run);
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        let history_count = app.history.len();
        let result = process_loopback::checked_summary(
            process_capture::Summary {
                frames: 2,
                reason: process_capture::EndReason::Stopped,
                timeline: process_capture::Report::default(),
                timing: process_capture::CaptureTiming::default(),
            },
            path.clone(),
        );
        let ctx = egui::Context::default();
        app.finish_process_capture(&ctx, result);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.conversion.is_none(), "Konvertierung antwortete nicht");
        assert!(path.with_extension("flac").exists());
        assert!(app.recording_status.contains("nicht samplegenau geprüft"));
        assert_eq!(app.history.len(), history_count);
        assert_eq!(app.tasks.len(), 2);
        assert_eq!(
            task_store::load_outputs(app.task_outputs_path.as_ref().unwrap())
                .unwrap()
                .get(&first.id),
            Some(&path.with_extension("flac"))
        );
        let run = app.automatic_recording.as_ref().unwrap();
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
        app.automatic_recording = Some(run);
        app.conversion_warning = Some("Nicht geprüft".into());
        let output = dir.path().join("output.wav");
        std::fs::write(&output, b"saved output").unwrap();
        app.finish_recording(
            &egui::Context::default(),
            Ok(loopback::RecordingSummary {
                info: loopback::RecordingInfo {
                    path: output.clone(),
                    sample_rate: 48_000,
                    channels: 2,
                },
                frames: 2,
            }),
        );
        assert!(app.automatic_recording.is_none());
        assert!(app.task_outputs.is_empty());
        assert!(app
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
        app.automatic_recording = Some(run);
        app.task_outputs.clear();
        app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
        app.playback_state = Some(tracks::PlaybackState::Playing);
        app.conversion_warning = Some("Nicht geprüft".into());
        app.finish_recording(
            &egui::Context::default(),
            Ok(loopback::RecordingSummary {
                info: loopback::RecordingInfo {
                    path: dir.path().join("A.flac"),
                    sample_rate: 48_000,
                    channels: 2,
                },
                frames: 480,
            }),
        );
        assert!(app.automatic_recording.is_none());
        assert!(app.track_status.contains("Webplayer ist nicht verfügbar"));
        assert!(app.task_outputs.contains_key("A"));
    }

    #[test]
    fn full_writer_queue_converts_partial_without_completing_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("Ungeprueft-Aufnahme.wav.123-0.part");
        let mut writer = hound::WavWriter::create(
            &partial,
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
        let error = process_capture::Error::Interrupted {
            cause: Box::new(process_capture::Error::WriterQueueFull { timing: None }),
            partial: partial.clone(),
        };
        let result = process_loopback::checked_recording(Err(error), dir.path().join("unused.wav"));
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.tasks = vec![tracks::Track {
            id: "B123".into(),
            title: "Testtitel".into(),
        }];
        let history_count = app.history.len();
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        let ctx = egui::Context::default();
        app.finish_process_capture(&ctx, result);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.conversion.is_none(), "Konvertierung antwortete nicht");
        assert!(partial.exists());
        assert!(dir
            .path()
            .join("Ungeprueft-Aufnahme.wav.123-0.part.flac")
            .exists());
        assert!(app.recording_status.contains("Unvollständige Teilaufnahme"));
        assert!(app.recording_status.contains("Kein Verlaufseintrag"));
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.history.len(), history_count);
    }

    #[test]
    #[ignore = "Manueller Test mit einer vorhandenen WAV-Teildatei"]
    fn convert_existing_partial_recording() {
        let source = std::env::var_os("OPEN_AUDIO_PARTIAL_WAV")
            .map(PathBuf::from)
            .expect("OPEN_AUDIO_PARTIAL_WAV muss eine WAV-Teildatei angeben");
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("Ungeprueft-Aufnahme.wav.part");
        std::fs::copy(source, &partial).unwrap();
        let error = process_capture::Error::Interrupted {
            cause: Box::new(process_capture::Error::WriterQueueFull { timing: None }),
            partial: partial.clone(),
        };
        let result = process_loopback::checked_recording(Err(error), dir.path().join("unused.wav"));
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let history_count = app.history.len();
        app.recording_format = Some(output_folder::OutputFormat::Flac);
        let ctx = egui::Context::default();
        app.finish_process_capture(&ctx, result);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while app.conversion.is_some() && std::time::Instant::now() < deadline {
            app.poll_recording(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.conversion.is_none(), "Konvertierung antwortete nicht");
        assert!(
            dir.path()
                .join("Ungeprueft-Aufnahme.wav.part.flac")
                .exists(),
            "{}",
            app.recording_status
        );
        assert!(app.recording_status.contains("Unvollständige Teilaufnahme"));
        assert!(app.recording_status.contains("Kein Verlaufseintrag"));
        assert_eq!(app.history.len(), history_count);
        println!("{}", app.recording_status);
    }

    #[test]
    fn interrupted_wav_is_not_added_to_history() {
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let history_count = app.history.len();
        app.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(
            &egui::Context::default(),
            Ok(process_loopback::CaptureResult {
                summary: loopback::RecordingSummary {
                    info: loopback::RecordingInfo {
                        path: PathBuf::from("Ungeprueft-Webplayer-Aufnahme.wav"),
                        sample_rate: 48_000,
                        channels: 2,
                    },
                    frames: 480,
                },
                warning: Some("Eine Lücke".into()),
                incomplete: false,
            }),
        );
        assert!(app.recording_status.contains("Ausgabe:"));
        assert!(app.recording_status.contains("Eine Lücke"));
        assert_eq!(app.history.len(), history_count);
        assert!(app.conversion_warning.is_none());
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
        // Die zuletzt angefügte Meldung steht oben.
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
        // Auch der Pfad ohne Leerzeichen bricht um; nichts ragt über den Rand.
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
        let copy = render(&mut book, click(egui::PointerButton::Secondary));
        assert!(copy
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText(expected)));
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
        // Ohne Renderer für weitere Fenster bettet egui das Protokoll als
        // Fenster ein; ein neues Fenster bleibt im ersten Bild unsichtbar,
        // solange egui seine Größe misst.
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
                        Some(300.0),
                        None,
                        None,
                        None,
                    )
                    .rect;
                    let second = AudioLibraryApp::render_task_row(
                        ui,
                        &track,
                        None,
                        None,
                        Some((83.0, 475.88)),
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
                duration: Some("5:00".into()),
            },
        );
        let track = |id: &str| tracks::Track {
            id: id.into(),
            title: format!("Titel {id}"),
        };
        // Die Aufgabenliste selbst wird hier nicht gespeichert.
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
        // Wie in der Aufgabenliste: Häkchen und Knöpfe stehen links in einer
        // waagerechten Zeile, die Aufgabenzeile füllt den Rest. Der
        // Abbruchgrund steht rechts in derselben Zeile.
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
                        Some(300.0),
                        None,
                        None,
                        Some(("Vom Benutzer abgebrochen", "Einzelheiten".into())),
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
                        Some(300.0),
                        Some((14.0, 300.0)),
                        None,
                        None,
                    )
                    .rect;
                    assert!(row.right() <= right + 1.0, "{row:?} rechts von {right}");
                });
            });
        }));
    }

    #[test]
    fn flac_worker_keeps_wav_and_reports_destination_conflicts() {
        let directory = tempfile::tempdir().unwrap();
        let wav = directory.path().join("test.wav");
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        writer.write_sample(1234_i16).unwrap();
        writer.finalize().unwrap();
        let original = std::fs::read(&wav).unwrap();
        let summary = || loopback::RecordingSummary {
            info: loopback::RecordingInfo {
                path: wav.clone(),
                sample_rate: 48_000,
                channels: 1,
            },
            frames: 1,
        };
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let ctx = egui::Context::default();
        app.start_flac_conversion(&ctx, summary(), None).unwrap();
        let output = app
            .conversion
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap();
        assert_eq!(output.info.path, wav.with_extension("flac"));
        assert!(history_store::Entry::from_summary(&output).is_ok());
        assert_eq!(std::fs::read(&wav).unwrap(), original);
        let flac = std::fs::read(&output.info.path).unwrap();

        app.start_flac_conversion(&ctx, summary(), None).unwrap();
        let error = app
            .conversion
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap_err();
        assert!(error.contains("WAV-Aufnahme bleibt erhalten"));
        assert_eq!(std::fs::read(&wav).unwrap(), original);
        assert_eq!(std::fs::read(&output.info.path).unwrap(), flac);
    }

    #[test]
    fn flac_worker_publishes_only_requested_frames() {
        let directory = tempfile::tempdir().unwrap();
        let wav = directory.path().join("range.wav");
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for sample in [11_i16, 22, 33, 44, 55] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        let original = std::fs::read(&wav).unwrap();
        let summary = || loopback::RecordingSummary {
            info: loopback::RecordingInfo {
                path: wav.clone(),
                sample_rate: 48_000,
                channels: 1,
            },
            frames: 5,
        };
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let ctx = egui::Context::default();
        app.start_flac_conversion(&ctx, summary(), Some(4..6))
            .unwrap();
        let error = app
            .conversion
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap_err();
        assert!(error.contains("FLAC-Konvertierung fehlgeschlagen"));
        assert!(!wav.with_extension("flac").exists());
        assert_eq!(std::fs::read(&wav).unwrap(), original);

        app.start_flac_conversion(&ctx, summary(), Some(1..4))
            .unwrap();
        let output = app
            .conversion
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
            .unwrap();
        assert_eq!(output.frames, 3);
        let mut reader = claxon::FlacReader::open(&output.info.path).unwrap();
        let samples: Vec<_> = reader.samples().map(Result::unwrap).collect();
        assert_eq!(samples, [22, 33, 44]);
        assert_eq!(std::fs::read(&wav).unwrap(), original);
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
            for label in ["Musik", "Aufgaben", "Verlauf", "Einstellungen"] {
                assert!(texts.iter().any(|text| text == label), "{label} fehlt");
            }
            let rect = app.webview_rect.expect("Webplayer area");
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
