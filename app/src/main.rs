#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

use eframe::egui;
use std::path::PathBuf;

mod app_log;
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
const ACCENT: egui::Color32 = egui::Color32::from_rgb(80, 211, 176);
/// Merker in `egui::Context::data`, ob das offene Protokollfenster seine
/// dunkle Titelleiste schon angefordert hat.
const LOG_DARK_TITLE: &str = "protokoll_dunkle_titelleiste";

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
    Tools,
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

struct AudioLibraryApp {
    page: Page,
    logbook: app_log::Logbook,
    search: String,
    screenshot_path: Option<PathBuf>,
    screenshot_requested: bool,
    detected_tracks: Vec<tracks::Track>,
    tasks: Vec<tracks::Track>,
    #[cfg(target_os = "windows")]
    tasks_load_error: Option<String>,
    #[cfg(target_os = "windows")]
    history: Vec<history_store::Entry>,
    #[cfg(target_os = "windows")]
    history_error: Option<String>,
    selection: Vec<(tracks::Track, bool)>,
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
    playing_title: Option<String>,
    #[cfg(target_os = "windows")]
    current_track: Option<tracks::Track>,
    #[cfg(target_os = "windows")]
    playback_state: Option<tracks::PlaybackState>,
    #[cfg(target_os = "windows")]
    track_boundary: Option<TrackBoundaryObservation>,
    #[cfg(target_os = "windows")]
    previous_track_boundary: Option<TrackBoundaryObservation>,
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
            #[cfg(target_os = "windows")]
            tasks_load_error,
            #[cfg(target_os = "windows")]
            history,
            #[cfg(target_os = "windows")]
            history_error,
            selection: Vec::new(),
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
                    (Page::Tools, "Werkzeuge"),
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
                            Page::Tools => "Werkzeuge",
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
                        } else if self.conversion.is_some() {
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
                Page::Tools => Self::render_tools(ui),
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
                        #[cfg(target_os = "windows")]
                        if ui
                            .add_enabled(
                                self.recording.is_none()
                                    && self.process_recording.is_none()
                                    && self.conversion.is_none(),
                                egui::Button::new(if self.recording_profile.is_some() {
                                    "Normalprofil"
                                } else {
                                    "Aufnahmeprofil"
                                }),
                            )
                            .on_hover_text("Wechselt das Webplayer-Profil und beendet die aktuelle Wiedergabe. Im Aufnahmeprofil kann eine Anmeldung nötig sein.")
                            .clicked()
                        {
                            self.switch_recording_profile();
                        }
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

    #[cfg(target_os = "windows")]
    fn switch_recording_profile(&mut self) {
        let profile = if self.recording_profile.is_none() {
            match output_folder::app_data_dir()
                .and_then(|base| recording_profile::RecordingProfile::acquire(&base))
            {
                Ok(profile) => Some(profile),
                Err(error) => {
                    self.track_status =
                        format!("Aufnahmeprofil konnte nicht geöffnet werden: {error}");
                    app_log::info(app_log::Area::Webplayer, &self.track_status);
                    return;
                }
            }
        } else {
            None
        };
        self.webview = None;
        self.webview_context = None;
        self.pending_recording_environment = None;
        self.recording_environment = None;
        (self.track_sender, self.track_receiver) = std::sync::mpsc::channel();
        self.recording_profile = profile;
        self.webview_error = None;
        self.playing_title = None;
        self.current_track = None;
        self.playback_state = None;
        self.track_boundary = None;
        self.previous_track_boundary = None;
        self.detected_tracks.clear();
        self.analysis_started = None;
        self.selection.clear();
        self.selection_open = false;
        self.analysis_error.clear();
        self.recognition_needs_sync = true;
        self.track_status = if self.recording_profile.is_some() {
            "Separates Aufnahmeprofil ausgewählt. Webplayer wird geöffnet; die automatische Aufnahme ist noch nicht verfügbar.".into()
        } else {
            "Normaler Webplayer geöffnet.".into()
        };
        app_log::info(
            app_log::Area::Webplayer,
            if self.recording_profile.is_some() {
                "Profilwechsel: separates Aufnahmeprofil"
            } else {
                "Profilwechsel: normaler Webplayer"
            },
        );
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

    fn render_tasks(&self, ui: &mut egui::Ui) {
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
        ui.label(
            egui::RichText::new(
                "Automatische Aufnahme blockiert: Webplayer-Audioisolation und vollständige Titelgrenzen sind noch nicht nachgewiesen.",
            )
            .color(MUTED),
        );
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
        egui::ScrollArea::vertical().show(ui, |ui| {
            for track in &self.tasks {
                Self::render_task_row(ui, track);
            }
        });
    }

    fn render_task_row(ui: &mut egui::Ui, track: &tracks::Track) -> egui::Response {
        egui::Frame::default()
            .fill(SURFACE)
            .corner_radius(7)
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    let status_width = (ui.available_width() - spacing).clamp(0.0, 100.0);
                    let title_width = (ui.available_width() - spacing - status_width).max(0.0);
                    ui.add_sized(
                        [title_width, 28.0],
                        egui::Label::new(egui::RichText::new(&track.title).strong()).truncate(),
                    )
                    .on_hover_text(&track.title);
                    ui.add_sized(
                        [status_width, 28.0],
                        egui::Label::new(egui::RichText::new("Vorgemerkt").color(MUTED))
                            .truncate()
                            .halign(egui::Align::RIGHT),
                    );
                });
            })
            .response
    }

    fn render_history(&self, ui: &mut egui::Ui) {
        #[cfg(target_os = "windows")]
        {
            if let Some(error) = &self.history_error {
                ui.heading("Verlauf");
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                return;
            }
            if !self.history.is_empty() {
                ui.heading("Verlauf");
                ui.label(egui::RichText::new("Abgeschlossene Aufnahmen").color(MUTED));
                ui.separator();
                let query = self.search.trim().to_lowercase();
                let mut count = 0;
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
                            ui.label(egui::RichText::new(name).strong());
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
                return;
            }
        }
        Self::render_empty_state(
            ui,
            "Noch kein Verlauf",
            "Abgeschlossene Vorgänge werden hier angezeigt.",
        );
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
        self.track_status = format!(
            "{count} Titel zur Aufgabenliste hinzugefügt. Automatische Aufnahme ist noch nicht verfügbar."
        );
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
        .default_width(700.0)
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
                ui.horizontal(|ui| {
                    ui.label("TITEL");
                    ui.label(
                        egui::RichText::new("KÜNSTLER / ALBUM / DAUER: nicht verfügbar")
                            .color(MUTED),
                    );
                });
                egui::ScrollArea::vertical()
                    .max_height(380.0)
                    .show(ui, |ui| {
                        for (track, selected) in &mut self.selection {
                            ui.checkbox(selected, &track.title);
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
                    self.add_tracks(std::iter::once(track));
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
                        match boundary {
                            tracks::TrackBoundary::Start => {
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
                    self.recognition_needs_sync = true;
                }
                Ok(tracks::Message::OpenAnalysis) => {
                    app_log::debug(
                        app_log::Area::Recognition,
                        "Seitenanalyse über den Webplayer angefordert",
                    );
                    self.start_analysis();
                }
                Ok(tracks::Message::AnalysisResult { id, tracks }) => {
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
                        self.selection = unique.into_iter().map(|track| (track, true)).collect();
                        self.analysis_started = None;
                    } else {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Veraltetes Ergebnis der Seitenanalyse {id} verworfen"),
                        );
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
                "Manuelle Webplayer-Aufnahme: Browserprozess des separaten Aufnahmeprofils. Andere Medien im selben Profil können mit aufgenommen werden. Titelstart und -ende müssen manuell gesteuert werden.",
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
    }

    #[cfg(target_os = "windows")]
    fn webplayer_recording_can_start(&self) -> bool {
        self.recording_profile.is_some()
            && self.webview.is_some()
            && self.recording.is_none()
            && self.process_recording.is_none()
            && self.conversion.is_none()
            && matches!(
                self.output_format,
                Some(output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac)
            )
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
                "Aufnahme starten, Titel abspielen und selbst stoppen. Benötigt das separate Aufnahmeprofil und einen Ausgabeordner; alle Medien dieses Profils werden mitgeschnitten.",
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
            let webview = self
                .webview
                .as_ref()
                .ok_or("Webplayer ist nicht verfügbar")?;
            if self.recording_profile.is_none() {
                return Err("Separates Aufnahmeprofil ist nicht geöffnet".to_owned());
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
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| error.to_string())?;
            let path = folder.join(format!(
                "Webplayer-Aufnahme-{}-{}.wav",
                time.as_nanos(),
                std::process::id()
            ));
            let pid = process_loopback::browser_process_id(webview)?;
            app_log::debug(
                app_log::Area::Recording,
                format!("Browserprozess des Aufnahmeprofils: PID {pid}"),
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
        result: Result<loopback::RecordingSummary, String>,
    ) {
        if !std::mem::take(&mut self.process_diagnostic) {
            self.finish_capture(ctx, result);
            return;
        }
        self.recording_format = None;
        self.recording_stopping = false;
        self.close_after_recording = false;
        self.page = Page::Settings;
        self.recording_status = match result {
            Ok(summary) => format!(
                "Diagnose beendet; WAV zur Prüfung: {} ({} Frames). Keine FLAC, kein Verlauf, kein Aufgabenabschluss.",
                summary.info.path.display(),
                summary.frames
            ),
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
        let (success, status) = match result {
            Ok(summary) => {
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
            Err(error) => (false, error),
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
        if !success {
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
        let destination = wav.with_extension("flac");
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
                        if !self.recording_stopping {
                            self.recording_status = "Webplayer-Aufnahme läuft.".into();
                        }
                    }
                    Ok(process_loopback::Event::Finished(result)) => {
                        Self::log_capture_result("Webplayer-Aufnahme", &result);
                        self.process_recording = None;
                        self.process_recording_path = None;
                        self.process_recording_started = None;
                        let result = result
                            .map_err(|error| format!("Webplayer-Aufnahme fehlgeschlagen: {error}"));
                        self.finish_process_capture(ctx, result);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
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
        let Some(profile) = &self.recording_profile else {
            return true;
        };
        if self.recording_environment.is_some() {
            return true;
        }
        if self.pending_recording_environment.is_none() {
            let started = std::time::Instant::now();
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
                    let message = format!("Aufnahmeprofil konnte nicht geöffnet werden: {error}");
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
                let message = format!("Aufnahmeprofil konnte nicht geöffnet werden: {error}");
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
                        let context = output_folder::app_data_dir().and_then(|base| {
                            let profile = self
                                .recording_profile
                                .as_ref()
                                .map(|profile| profile.path().to_path_buf())
                                .unwrap_or_else(|| base.join("WebView2"));
                            std::fs::create_dir_all(&profile)?;
                            Ok(wry::WebContext::new(Some(profile)))
                        });
                        match context {
                            Ok(context) => self.webview_context = Some(context),
                            Err(error) => {
                                let message = format!(
                                    "Webplayer-Profil konnte nicht geöffnet werden: {error}"
                                );
                                app_log::info(app_log::Area::Webplayer, &message);
                                self.webview_error = Some(message);
                                ctx.request_repaint();
                                return;
                            }
                        }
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
                    app_log::info(
                        app_log::Area::Webplayer,
                        if self.recording_profile.is_some() {
                            "Webansicht wird mit dem separaten Aufnahmeprofil erzeugt"
                        } else {
                            "Webansicht wird mit dem normalen Profil erzeugt"
                        },
                    );
                    let builder = wry::WebViewBuilder::new_with_web_context(context);
                    let builder = if let Some(environment) = &self.recording_environment {
                        builder.with_environment(environment.clone())
                    } else {
                        builder
                    };
                    builder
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

    fn render_tools(ui: &mut egui::Ui) {
        ui.add_space(20.0);
        ui.horizontal_wrapped(|ui| {
            for name in [
                "Audio konvertieren",
                "CD erstellen",
                "Audio bearbeiten",
                "Tags bearbeiten",
            ] {
                ui.group(|ui| {
                    ui.set_min_size(egui::vec2(235.0, 150.0));
                    ui.vertical_centered(|ui| {
                        ui.add_space(22.0);
                        ui.label(egui::RichText::new("◉").size(32.0).color(ACCENT));
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new(name).size(17.0));
                    });
                });
            }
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
        // Merkt sich, ob das gerade offene Fenster schon die dunkle
        // Titelleiste erhalten hat; beim Schließen wird es zurückgesetzt.
        let dark_title = egui::Id::unique(LOG_DARK_TITLE);
        let close = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("protokoll"),
            egui::ViewportBuilder::default()
                .with_title("Protokoll")
                .with_inner_size([980.0, 560.0])
                .with_visible(false),
            |ui, _class| {
                // Das Hauptfenster färbt seine Titelleiste beim Start über
                // DWM; dieses Fenster entsteht später und bekommt den
                // dunklen Modus einmalig über egui. Es wird unsichtbar
                // angelegt und erst nach dem Umschalten eingeblendet, sonst
                // ist die helle Standardleiste kurz zu sehen. Die Befehle
                // werden in dieser Reihenfolge ausgeführt.
                let themed = ui.ctx().data(|data| data.get_temp::<bool>(dark_title));
                if themed != Some(true) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::SetTheme(
                        egui::SystemTheme::Dark,
                    ));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ui.ctx().data_mut(|data| data.insert_temp(dark_title, true));
                    app_log::debug(
                        app_log::Area::App,
                        "Protokollfenster: dunkle Titelleiste angefordert",
                    );
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::default()
                            .fill(BACKGROUND)
                            .inner_margin(egui::Margin::same(12)),
                    )
                    .show(ui, |ui| Self::render_log(ui, book));
                ui.ctx().input(|input| input.viewport().close_requested())
            },
        );
        if close {
            self.logbook.open = false;
            ctx.data_mut(|data| data.remove_temp::<bool>(dark_title));
            app_log::debug(app_log::Area::App, "Protokollfenster geschlossen");
        }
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
        let entries: Vec<&app_log::Entry> = book.visible().collect();
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
        let mut scroll = egui::ScrollArea::both().auto_shrink([false, false]);
        // Die neueste Meldung steht oben; Mitlaufen hält die Ansicht dort.
        if book.follow {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, row_height, entries.len(), |ui, rows| {
            for entry in entries.get(rows).unwrap_or_default() {
                let color = match entry.level {
                    app_log::Level::Info => egui::Color32::from_gray(225),
                    app_log::Level::Debug => MUTED,
                };
                ui.label(
                    egui::RichText::new(app_log::line(entry, app_log::local_clock))
                        .monospace()
                        .color(color),
                );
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
        self.update_webview(ctx, _frame);
        // Jede neue Meldung fordert über `app_log::connect` ein Neuzeichnen
        // an, auch wenn sie aus einem anderen Thread stammt.
        self.logbook.pull();
        if self.logbook.open {
            self.render_log_window(ctx);
        } else {
            // Gleich auf welchem Weg das Fenster geschlossen wurde: Beim
            // nächsten Öffnen entsteht ein neues Fenster, das die dunkle
            // Titelleiste erneut braucht.
            ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::unique(LOG_DARK_TITLE)));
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
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 980.0])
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
    fn profile_switch_discards_old_webview_messages() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        app.recording_profile =
            Some(recording_profile::RecordingProfile::acquire(dir.path()).unwrap());
        let old_sender = app.track_sender.clone();
        old_sender
            .send(Ok(tracks::Message::Playback {
                state: Some(tracks::PlaybackState::Paused),
            }))
            .unwrap();

        app.switch_recording_profile();
        assert!(old_sender
            .send(Ok(tracks::Message::Playback {
                state: Some(tracks::PlaybackState::Paused),
            }))
            .is_err());
        app.poll_tracks();
        assert_eq!(app.playback_state, None);

        app.track_sender
            .send(Ok(tracks::Message::Playback {
                state: Some(tracks::PlaybackState::Paused),
            }))
            .unwrap();
        app.poll_tracks();
        assert_eq!(app.playback_state, Some(tracks::PlaybackState::Paused));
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
            Ok(loopback::RecordingSummary {
                info: loopback::RecordingInfo {
                    path: path.clone(),
                    sample_rate: 48_000,
                    channels: 2,
                },
                frames: 480,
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
            let row = |needle: &str| texts.iter().position(|text| text.contains(needle));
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
                    let first = AudioLibraryApp::render_task_row(ui, &track).rect;
                    let second = AudioLibraryApp::render_task_row(ui, &track).rect;
                    assert!((first.width() - available).abs() < 1.0, "{first:?}");
                    assert!((second.width() - available).abs() < 1.0, "{second:?}");
                    assert!(first.height() < 50.0, "{first:?}");
                    assert!(second.top() >= first.bottom(), "{first:?} {second:?}");
                });
            }));
        }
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
            discard_output(ctx.run_ui(input, |ui| {
                app.render_sidebar(ui);
                app.render_top_bar(ui);
                app.render_content(ui);
            }));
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
