#![forbid(unsafe_code)]

use eframe::egui;
use std::path::PathBuf;

#[derive(Default)]
pub struct OpenAudioLibraryApp {
    screenshot_path: Option<PathBuf>,
    progress: f32,
    step: String,
    version: String,
    app_name: String,
    showing_main: bool,
}

impl OpenAudioLibraryApp {
    pub fn new() -> Self {
        Self {
            screenshot_path: None,
            progress: 0.0,
            step: "Loading".into(),
            version: "3.4.5".into(),
            app_name: "openAudioLibrary".into(),
            showing_main: false,
        }
    }

    pub fn set_screenshot_path(&mut self, path: PathBuf) {
        self.screenshot_path = Some(path);
    }

    fn show_loader_ui(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading(&self.app_name);
            ui.add_space(10.0);
            ui.label(format!("Version {}", self.version));
            ui.add_space(20.0);
            ui.add(
                egui::ProgressBar::new(self.progress).show_percentage(),
            );
            ui.add_space(10.0);
            ui.label(&self.step);
            ui.add_space(20.0);
            if ui.button("Cancel").clicked() {
                self.showing_main = true;
            }
            ui.add_space(10.0);
            if ui.button("Install").clicked() {
                self.showing_main = true;
            }
        });
    }

    fn show_main_ui(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.heading("openAudioLibrary");
            ui.label(format!("Version {}", self.version));
            ui.label("Desktop-App in Rust/egui");
            ui.add_space(20.0);
            ui.label("Progress:");
            ui.add(
                egui::ProgressBar::new(self.progress).show_percentage(),
            );
            ui.add_space(10.0);
            if ui.button("Exit").clicked() {
                // close handled by context in update
            }
        });
    }
}

impl eframe::App for OpenAudioLibraryApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.showing_main {
                self.show_main_ui(ui);
            } else {
                self.show_loader_ui(ui);
            }
        });
    }
}