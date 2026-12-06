//! Grenzmessung fuer WAV-Dateien: Dateien per Drag & Drop ins Fenster ziehen,
//! Pegelverlauf ansehen, Schwelle einstellen, Beginn und Ende ablesen.
//!
//! Die Dateien werden nur gelesen. Jede Datei wird einmal vollstaendig in
//! 10-ms-Fenstern gemessen; Aenderungen an den Reglern lesen danach nur noch
//! die zwei betroffenen Fenster nach.

#![windows_subsystem = "windows"]
// Pixelkoordinaten (f32) und Frame-Zahlen (u64) werden fuer die Darstellung
// ineinander umgerechnet; Rundung und Genauigkeitsverlust betreffen dabei
// hoechstens einen Bildpunkt.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

mod chrome;
mod plot;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};

use chrome::{card, Chrome, ACCENT, CRITICAL, MUTED, SIDEBAR, TEXT};
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2};
use wav_bounds::bounds::{self, Bounds, Scan, Settings};
use wav_bounds::text::{clock, level};
use wav_bounds::wav::{self, WavInfo};

const WINDOW_MS: u32 = 10;
const ROW_HEIGHT: f32 = 36.0;
const ROW_HOVER: Color32 = Color32::from_rgb(45, 45, 45);
const ROW_SELECTED: Color32 = Color32::from_rgb(50, 50, 50);

struct Loaded {
    info: WavInfo,
    scan: Scan,
}

enum Entry {
    Loading {
        progress: Arc<AtomicU32>,
        receiver: mpsc::Receiver<Result<Loaded, String>>,
    },
    Ready(Loaded),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Whole,
    Start,
    End,
}

/// Zuletzt berechnete Grenzen; gilt fuer genau diese Datei und Einstellungen.
struct Located {
    path: PathBuf,
    settings: Settings,
    bounds: Result<Option<Bounds>, String>,
}

struct App {
    chrome: Chrome,
    title: String,
    files: Vec<PathBuf>,
    entries: HashMap<PathBuf, Entry>,
    selected: Option<PathBuf>,
    settings: Settings,
    view: View,
    zoom_seconds: f64,
    located: Option<Located>,
}

fn default_settings() -> Settings {
    Settings {
        window_ms: WINDOW_MS,
        ..Settings::default()
    }
}

fn load(path: &Path, progress: &AtomicU32) -> Result<Loaded, String> {
    let file = File::open(path).map_err(|error| format!("Cannot open file: {error}"))?;
    let mut reader = BufReader::new(file);
    let info = wav::read_header(&mut reader)
        .map_err(|error| format!("Not a readable WAV file: {error}"))?;
    reader
        .seek(SeekFrom::Start(info.data_offset))
        .map_err(|error| format!("Read error: {error}"))?;
    let scan = bounds::scan(&mut reader, &info, WINDOW_MS, |share| {
        progress.store((share * 1000.0) as u32, Ordering::Relaxed);
    })
    .map_err(|error| format!("Read error: {error}"))?;
    Ok(Loaded { info, scan })
}

fn locate(path: &Path, loaded: &Loaded, settings: &Settings) -> Result<Option<Bounds>, String> {
    let file = File::open(path).map_err(|error| format!("Cannot open file: {error}"))?;
    let mut reader = BufReader::new(file);
    bounds::locate(&mut reader, &loaded.info, &loaded.scan, settings)
        .map_err(|error| format!("Read error: {error}"))
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn muted(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).color(MUTED)
}

impl App {
    fn new(chrome: Chrome) -> Self {
        Self {
            chrome,
            title: format!("WAV Bounds  v{}", env!("CARGO_PKG_VERSION")),
            files: Vec::new(),
            entries: HashMap::new(),
            selected: None,
            settings: default_settings(),
            view: View::Whole,
            zoom_seconds: 20.0,
            located: None,
        }
    }

    fn add(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !self.files.contains(&path) {
            let progress = Arc::new(AtomicU32::new(0));
            let (sender, receiver) = mpsc::channel();
            let worker_progress = Arc::clone(&progress);
            let worker_path = path.clone();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let result = load(&worker_path, &worker_progress);
                // Ist das Fenster schon zu, gibt es keinen Empfaenger mehr.
                let _ = sender.send(result);
                repaint.request_repaint();
            });
            self.entries
                .insert(path.clone(), Entry::Loading { progress, receiver });
            self.files.push(path.clone());
        }
        self.selected = Some(path);
    }

    fn poll(&mut self) {
        for entry in self.entries.values_mut() {
            if let Entry::Loading { receiver, .. } = entry {
                match receiver.try_recv() {
                    Ok(Ok(loaded)) => *entry = Entry::Ready(loaded),
                    Ok(Err(message)) => *entry = Entry::Failed(message),
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        *entry = Entry::Failed("Measurement ended unexpectedly".into());
                    }
                }
            }
        }
    }

    fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        for path in dropped {
            self.add(ctx, path);
        }
    }

    /// Rechnet die Grenzen neu, wenn sich Datei oder Einstellungen geaendert haben.
    fn current_bounds(&mut self) -> Option<&Result<Option<Bounds>, String>> {
        let path = self.selected.clone()?;
        let Some(Entry::Ready(loaded)) = self.entries.get(&path) else {
            return None;
        };
        let stale = self
            .located
            .as_ref()
            .is_none_or(|located| located.path != path || located.settings != self.settings);
        if stale {
            let bounds = locate(&path, loaded, &self.settings);
            self.located = Some(Located {
                path,
                settings: self.settings,
                bounds,
            });
        }
        self.located.as_ref().map(|located| &located.bounds)
    }

    fn file_status(&self, path: &Path) -> (String, Color32) {
        match self.entries.get(path) {
            Some(Entry::Loading { progress, .. }) => (
                format!("{} %", progress.load(Ordering::Relaxed) / 10),
                MUTED,
            ),
            Some(Entry::Failed(_)) => ("Error".into(), CRITICAL),
            Some(Entry::Ready(loaded)) => (clock(loaded.scan.frames, loaded.info.rate), MUTED),
            None => (String::new(), MUTED),
        }
    }

    /// Eine Zeile der Dateiliste im Stil des Navigationsbereichs von Windows 11.
    fn file_row(&self, ui: &mut egui::Ui, path: &Path) -> egui::Response {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
        let selected = self.selected.as_deref() == Some(path);
        let painter = ui.painter_at(rect);
        if selected || response.hovered() {
            let fill = if selected { ROW_SELECTED } else { ROW_HOVER };
            painter.rect_filled(rect, 4.0, fill);
        }
        if selected {
            let pill = Rect::from_center_size(
                Pos2::new(rect.left() + 2.5, rect.center().y),
                Vec2::new(3.0, 16.0),
            );
            painter.rect_filled(pill, 1.5, ACCENT);
        }
        let (status, status_color) = self.file_status(path);
        let status_galley =
            painter.layout_no_wrap(status, egui::FontId::proportional(12.0), status_color);
        let status_pos = Pos2::new(
            rect.right() - 10.0 - status_galley.size().x,
            rect.center().y - status_galley.size().y / 2.0,
        );
        let name_room = (status_pos.x - rect.left() - 24.0).max(0.0);
        let name = egui::WidgetText::from(file_name(path)).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            name_room,
            egui::TextStyle::Body,
        );
        painter.galley(
            Pos2::new(rect.left() + 14.0, rect.center().y - name.size().y / 2.0),
            name,
            TEXT,
        );
        painter.galley(status_pos, status_galley, status_color);
        response.on_hover_text(path.display().to_string())
    }

    fn render_files(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.heading("Files");
        ui.add_space(6.0);
        if self.files.is_empty() {
            ui.label(muted("No files yet.\nDrag WAV files into the window."));
        }
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 48.0)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for path in &self.files {
                    if self.file_row(ui, path).clicked() {
                        clicked = Some(path.clone());
                    }
                }
            });
        if let Some(path) = clicked {
            self.selected = Some(path);
        }
        if !self.files.is_empty() {
            ui.add_space(8.0);
            if ui.button("Clear list").clicked() {
                self.files.clear();
                self.entries.clear();
                self.selected = None;
                self.located = None;
            }
        }
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        card(ui, "Settings", |ui| {
            egui::Grid::new("settings")
                .num_columns(4)
                .spacing([20.0, 10.0])
                .show(ui, |ui| {
                    ui.label("Threshold");
                    chrome::slider(ui, &mut self.settings.threshold_db, -96.0..=-10.0, " dBFS");
                    ui.label("Minimum duration");
                    chrome::slider(ui, &mut self.settings.min_ms, 0..=2000, " ms");
                    ui.end_row();
                    ui.label("Lead-in");
                    chrome::slider(ui, &mut self.settings.pre_ms, 0..=1000, " ms");
                    ui.label("Tail");
                    chrome::slider(ui, &mut self.settings.post_ms, 0..=1000, " ms");
                    ui.end_row();
                });
            ui.add_space(4.0);
            if ui.button("Defaults").clicked() {
                self.settings = default_settings();
            }
        });
    }

    fn render_selected(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.selected.clone() else {
            drop_area(ui);
            return;
        };
        ui.heading(file_name(&path));
        ui.label(muted(path.display().to_string()));
        ui.add_space(10.0);

        match self.entries.get(&path) {
            Some(Entry::Loading { progress, .. }) => {
                let share = progress.load(Ordering::Relaxed) as f32 / 1000.0;
                card(ui, "Measuring", |ui| {
                    ui.add(egui::ProgressBar::new(share).text("Measuring levels ..."));
                });
                return;
            }
            Some(Entry::Failed(message)) => {
                let message = message.clone();
                card(ui, "Error", |ui| {
                    ui.colored_label(CRITICAL, message);
                });
                return;
            }
            Some(Entry::Ready(_)) => {}
            None => return,
        }

        self.render_settings(ui);
        ui.add_space(10.0);
        let bounds = match self.current_bounds() {
            Some(Ok(bounds)) => *bounds,
            Some(Err(message)) => {
                let message = message.clone();
                ui.colored_label(CRITICAL, message);
                None
            }
            None => None,
        };
        let Some(Entry::Ready(loaded)) = self.entries.get(&path) else {
            return;
        };
        card(ui, "Result", |ui| render_result(ui, loaded, bounds));
        ui.add_space(10.0);

        let threshold_db = self.settings.threshold_db;
        let (view, zoom) = (&mut self.view, &mut self.zoom_seconds);
        card(ui, "Level", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(view, View::Whole, "Whole file");
                ui.selectable_value(view, View::Start, "Start");
                ui.selectable_value(view, View::End, "End");
                if *view != View::Whole {
                    ui.add_space(12.0);
                    chrome::slider(ui, zoom, 1.0..=60.0, " s window");
                }
            });
            ui.add_space(6.0);
            let range = view_range(loaded, bounds, *view, *zoom);
            plot::render(
                ui,
                &loaded.scan,
                loaded.info.rate,
                bounds,
                threshold_db,
                range,
            );
            ui.add_space(4.0);
            ui.label(
                muted(
                    "Measured with a level threshold, not a cut instruction. Quiet intros, \
                     fade-ins and fade-outs below the threshold count as silence; without a \
                     reference, a bound can only be judged from the level chart and by \
                     listening.",
                )
                .size(12.0),
            );
        });
    }
}

fn drop_area(ui: &mut egui::Ui) {
    let size = ui.available_size();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let area = rect.shrink(8.0);
    painter.rect_filled(area, 8.0, SIDEBAR);
    painter.rect_stroke(
        area,
        8.0,
        Stroke::new(1.5, Color32::from_gray(70)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        area.center() - Vec2::new(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        "Drag WAV files here",
        egui::FontId::new(22.0, egui::FontFamily::Name(chrome::SEMIBOLD.into())),
        TEXT,
    );
    painter.text(
        area.center() + Vec2::new(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        "Several files at once are possible. Files are only read, never changed.",
        egui::FontId::proportional(14.0),
        MUTED,
    );
}

fn render_result(ui: &mut egui::Ui, loaded: &Loaded, bounds: Option<Bounds>) {
    let info = &loaded.info;
    let rate = info.rate;
    let value = |text: String| egui::RichText::new(text).color(TEXT);
    egui::Grid::new("result")
        .num_columns(4)
        .spacing([28.0, 8.0])
        .show(ui, |ui| {
            ui.label(muted("Format"));
            ui.label(format!(
                "{} Hz, {} channels, {:?}",
                rate, info.channels, info.format
            ));
            ui.label(muted("Duration"));
            ui.label(value(format!(
                "{}  ({} Frames)",
                clock(loaded.scan.frames, rate),
                loaded.scan.frames
            )));
            ui.end_row();
            ui.label(muted("Peak level"));
            ui.label(value(level(loaded.scan.peak)));
            ui.label(muted("First window"));
            ui.label(value(
                loaded
                    .scan
                    .windows
                    .first()
                    .map_or_else(|| "-".into(), |window| level(window.rms)),
            ));
            ui.end_row();
            if let Some(found) = bounds {
                ui.label(muted("Start"));
                ui.label(
                    value(format!(
                        "{}  (Frame {})",
                        clock(found.start, rate),
                        found.start
                    ))
                    .color(ACCENT)
                    .strong(),
                );
                ui.label(muted("End"));
                ui.label(
                    value(format!("{}  (Frame {})", clock(found.end, rate), found.end))
                        .color(ACCENT)
                        .strong(),
                )
                .on_hover_text("First frame after the signal (exclusive)");
                ui.end_row();
                ui.label(muted("Leading silence"));
                ui.label(value(clock(found.start, rate)));
                ui.label(muted("Trailing silence"));
                ui.label(value(clock(loaded.scan.frames - found.end, rate)));
                ui.end_row();
            } else {
                ui.label(muted("Result"));
                ui.colored_label(CRITICAL, "no signal above the threshold");
                ui.end_row();
            }
            if let Some(declared) = info.declared_len {
                ui.label(muted("Note"));
                ui.label(format!(
                    "Header declares {declared} bytes of data, but the file ends earlier."
                ));
                ui.end_row();
            }
        });
}

/// Sichtbarer Bereich in Frames (Beginn einschliesslich, Ende ausschliesslich).
fn view_range(
    loaded: &Loaded,
    bounds: Option<Bounds>,
    view: View,
    zoom_seconds: f64,
) -> (u64, u64) {
    let frames = loaded.scan.frames;
    let span = ((zoom_seconds * f64::from(loaded.info.rate)) as u64).clamp(1, frames.max(1));
    let around = |center: u64| {
        let from = center
            .saturating_sub(span / 2)
            .min(frames.saturating_sub(span));
        (from, from + span)
    };
    match (view, bounds) {
        (View::Whole, _) => (0, frames.max(1)),
        (View::Start, Some(found)) => around(found.start),
        (View::Start, None) => (0, span),
        (View::End, Some(found)) => around(found.end),
        (View::End, None) => (frames.saturating_sub(span), frames.max(1)),
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll();
        self.take_dropped_files(&ctx);
        if self
            .entries
            .values()
            .any(|entry| matches!(entry, Entry::Loading { .. }))
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let hovering = ctx.input(|input| !input.raw.hovered_files.is_empty());

        self.chrome.title_bar(ui, &self.title);
        egui::Panel::left("files")
            .default_size(300.0)
            .frame(
                egui::Frame::default()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(12, 0)),
            )
            .show(ui, |ui| self.render_files(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(chrome::BACKGROUND)
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.render_selected(ui));
                if hovering {
                    let rect = ui.max_rect();
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(8),
                        Color32::from_rgba_premultiplied(0, 30, 40, 200),
                    );
                    ui.painter().rect_stroke(
                        rect,
                        8.0,
                        Stroke::new(2.0, ACCENT),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drop to measure",
                        egui::FontId::new(24.0, egui::FontFamily::Name(chrome::SEMIBOLD.into())),
                        ACCENT,
                    );
                }
            });
        chrome::resize_border(ui);
    }
}

fn main() -> Result<(), eframe::Error> {
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let title = format!("WAV Bounds v{}", env!("CARGO_PKG_VERSION"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(&title)
            .with_inner_size([1280.0, 940.0])
            .with_position([100.0, 40.0])
            .with_min_inner_size([900.0, 600.0])
            .with_decorations(false)
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        options,
        Box::new(move |creation| {
            let chrome = chrome::configure(&creation.egui_ctx);
            let mut app = App::new(chrome);
            for path in paths {
                app.add(&creation.egui_ctx, path);
            }
            Ok(Box::new(app))
        }),
    )
}
