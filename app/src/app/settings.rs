//! Settings page: language, output format, subfolders, output and log folders.

#![forbid(unsafe_code)]

use crate::{
    app_log, i18n, output_folder, path_field, settings_card, settings_error, settings_hint,
    settings_row, tr, AudioLibraryApp, SETTINGS_WIDTH,
};
use eframe::egui;

impl AudioLibraryApp {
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
                                format!("Output format: {}", selected.label()),
                            );
                        }
                        Err(error) => {
                            self.output_format_status = crate::logged!(
                                info,
                                app_log::Area::Output,
                                "Ausgabeformat konnte nicht gespeichert werden: {error}",
                                "Output format could not be saved: {error}"
                            );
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
                            "Subfolders: per day {}, per playlist/album {}",
                            if wanted.by_day { "on" } else { "off" },
                            if wanted.by_playlist { "on" } else { "off" }
                        ),
                    );
                }
                Err(error) => {
                    self.output_subfolders_status = crate::logged!(
                        info,
                        app_log::Area::Output,
                        "Unterordner-Einstellung konnte nicht gespeichert werden: {error}",
                        "Subfolder setting could not be saved: {error}"
                    );
                }
            }
        }
        settings_error(ui, &self.output_subfolders_status);
    }

    /// Log folder selection. The default is `<output folder>\log`.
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
                                    format!("Log folder: {}", folder.display()),
                                );
                                self.log_folder = Some(folder);
                                self.log_folder_status.clear();
                                self.apply_log_dir();
                            }
                            Err(error) => {
                                self.log_folder_status = crate::logged!(
                                    info,
                                    app_log::Area::App,
                                    "Log-Ordner konnte nicht gespeichert werden: {error}",
                                    "Log folder could not be saved: {error}"
                                );
                            }
                        },
                        Ok(None) => {
                            app_log::debug(app_log::Area::App, "Choosing the log folder cancelled");
                        }
                        Err(error) => {
                            self.log_folder_status = crate::logged!(
                                info,
                                app_log::Area::App,
                                "Ordnerdialog konnte nicht geöffnet werden: {error}",
                                "Folder dialog could not be opened: {error}"
                            );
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
                            app_log::info(app_log::Area::App, "Log folder: default");
                            self.log_folder = None;
                            self.log_folder_status.clear();
                            self.apply_log_dir();
                        }
                        Err(error) => {
                            self.log_folder_status = crate::logged!(
                                info,
                                app_log::Area::App,
                                "Log-Ordner konnte nicht zurückgesetzt werden: {error}",
                                "Log folder could not be reset: {error}"
                            );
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
    pub(crate) fn apply_log_dir(&mut self) {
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
                self.log_folder_status = crate::logged!(
                    info,
                    app_log::Area::App,
                    "Protokolldatei in {} konnte nicht angelegt werden: {error}",
                    "Log file in {} could not be created: {error}",
                    dir.display()
                );
            }
        }
    }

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
                                format!("Output folder: {}", folder.display()),
                            );
                            self.output_folder = Some(folder);
                            self.output_folder_status.clear();
                            self.apply_log_dir();
                        }
                        Err(error) => {
                            self.output_folder_status = crate::logged!(
                                info,
                                app_log::Area::Output,
                                "Ausgabeordner konnte nicht gespeichert werden: {error}",
                                "Output folder could not be saved: {error}"
                            );
                        }
                    },
                    Ok(None) => {
                        app_log::debug(app_log::Area::Output, "Choosing the folder cancelled");
                    }
                    Err(error) => {
                        self.output_folder_status = crate::logged!(
                            info,
                            app_log::Area::Output,
                            "Ordnerdialog konnte nicht geöffnet werden: {error}",
                            "Folder dialog could not be opened: {error}"
                        );
                    }
                }
            }
            settings_error(ui, &self.output_folder_status);
        });
    }

    /// Settings page.
    pub(crate) fn render_settings(&mut self, ui: &mut egui::Ui) {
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
                // Relabels the controls the web player script shows, in all views.
                self.slot.recognition_needs_sync = true;
                self.side_views_need_language = true;
                self.language_error = i18n::set(selected).err().map(|error| {
                    let message = crate::logged!(
                        info,
                        app_log::Area::App,
                        "Sprache gilt nur bis zum Beenden; Einstellung nicht gespeichert: {error}",
                        "Language applies until the app is closed; setting not saved: {error}"
                    );
                    message
                });
            }
            if let Some(error) = &self.language_error {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
        });
    }
}
