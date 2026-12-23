//! Dialogs for closing, cancelling, deleting and the action after a run.

#![forbid(unsafe_code)]

use crate::{
    app_log, keep_awake, power_action, tr, trf, AudioLibraryApp, CloseChoice, DeleteRequest,
    NoticeKind, RunningWork, MUTED,
};
use eframe::egui;
use std::path::PathBuf;

impl AudioLibraryApp {
    /// Ask what you want to delete: only the entry or the recording. Without a decision,
    /// nothing happens. What is still going on at the end.
    #[must_use]
    fn running_work(&self) -> RunningWork {
        RunningWork {
            recording: self.automatic_active() || self.any_slot_recording(),
            converting: self.slot.conversion.is_some() || self.convert_page.running(),
        }
    }

    /// Stop closing while something is going on and ask. If the user has selected “End as
    /// soon as finished”, the app closes as soon as nothing runs anymore.
    pub(crate) fn guard_close(&mut self, ctx: &egui::Context) {
        let running = self.running_work();
        let requested = ctx.input(|input| input.viewport().close_requested());
        if requested && running.any() && !self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.close_prompt {
                self.close_prompt = true;
                app_log::info(
                    app_log::Area::App,
                    format!(
                        "Closing requested while {} is running; question shown",
                        crate::i18n::in_english(|| running.describe())
                    ),
                );
            }
        }
        if self.close_after_recording && !running.any() {
            self.close_after_recording = false;
            self.close_now = true;
            app_log::info(
                app_log::Area::App,
                "Recordings and conversions finished; the app closes",
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Ask when quitting during a recording or conversion.
    pub(crate) fn render_close_dialog(&mut self, ctx: &egui::Context) {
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
            app_log::debug(app_log::Area::App, "Closing question dismissed");
        }
    }

    /// Carries out the choice from the closing dialog: keep running, quit once finished, or
    /// quit now.
    pub(crate) fn apply_close_choice(&mut self, ctx: &egui::Context, choice: CloseChoice) {
        self.close_prompt = false;
        match choice {
            CloseChoice::KeepRunning => {
                self.close_after_recording = false;
                app_log::info(
                    app_log::Area::App,
                    "Closing cancelled; everything keeps running",
                );
            }
            CloseChoice::AfterFinish => {
                self.close_after_recording = true;
                app_log::info(
                    app_log::Area::App,
                    "Close when finished chosen; recordings are stopped, conversions run to the end",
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
                app_log::info(app_log::Area::App, "Close now chosen");
                self.convert_page.cancel();
                if let Some(muted) = self.output_mute.take() {
                    if let Err(error) = muted.release() {
                        // The safe state is restored at the next start.
                        app_log::info(
                            app_log::Area::Recording,
                            format!("Muting not lifted when closing: {error}"),
                        );
                    }
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Security query before the running track is canceled.
    pub(crate) fn render_cancel_dialog(&mut self, ctx: &egui::Context) {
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

    /// Asks whether only the selected tasks or history entries are removed or their audio
    /// files as well. Without a decision nothing is removed.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub(crate) fn render_delete_dialog(&mut self, ctx: &egui::Context) {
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

    /// Waiting before sleep or shutdown; this is how long the action can be canceled.
    const POWER_DELAY: std::time::Duration = std::time::Duration::from_secs(60);

    /// After the completed list, starts the countdown of the selected action. The choice is
    /// valid once and is then back to “do nothing”.
    pub(crate) fn start_power_countdown(&mut self) {
        let action = std::mem::take(&mut self.after_run);
        if action == power_action::AfterRun::Nothing {
            return;
        }
        self.power_countdown = Some((action, std::time::Instant::now() + Self::POWER_DELAY));
        app_log::info(
            app_log::Area::App,
            format!(
                "List worked through; {} in {} s, cancellable until then",
                action.label(),
                Self::POWER_DELAY.as_secs()
            ),
        );
    }

    /// Cancels a pending sleep or shutdown.
    pub(crate) fn cancel_power_countdown(&mut self) {
        if let Some((action, _)) = self.power_countdown.take() {
            app_log::info(
                app_log::Area::App,
                format!("{} cancelled", crate::i18n::in_english(|| action.label())),
            );
        }
    }

    /// Carries out the pending sleep or shutdown; a failure is shown as a notice.
    pub(crate) fn run_power_action(&mut self) {
        let Some((action, _)) = self.power_countdown.take() else {
            return;
        };
        app_log::info(
            app_log::Area::App,
            format!(
                "{} is carried out",
                crate::i18n::in_english(|| action.label())
            ),
        );
        if let Err(error) = power_action::perform(action) {
            app_log::info(app_log::Area::App, &error);
            self.show_notice(&error, NoticeKind::Failure);
        }
    }

    /// Countdown before sleep or shutdown with "Cancel" and "Now".
    pub(crate) fn render_power_dialog(&mut self, ctx: &egui::Context) {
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

    /// Keeps the PC and screen awake as long as the option is on and a recording or
    /// automatic recording is running. Runs in the thread of the interface to which Windows
    /// binds the request.
    pub(crate) fn update_keep_awake(&mut self) {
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
                        "PC and screen are kept awake during the recording"
                    } else {
                        "PC and screen may switch off again according to the power settings"
                    },
                );
            }
            Err(error) => {
                // Do not try again with every picture: remember as done and show the error.
                self.keep_awake_active = wanted;
                let message = crate::logged!(
                    info,
                    app_log::Area::App,
                    "Wach halten nicht möglich: {error}",
                    "Keeping awake not possible: {error}"
                );
                self.show_notice(&message, NoticeKind::Failure);
            }
        }
    }

    /// Check boxes “Keep awake” in the bar of tasks.
    pub(crate) fn render_keep_awake_choice(&mut self, ui: &mut egui::Ui) {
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
                    format!("Keep awake: {}", if wanted { "on" } else { "off" }),
                );
            }
            Err(error) => {
                let message = crate::logged!(
                    info,
                    app_log::Area::App,
                    "Einstellung „wach halten“ nicht gespeichert: {error}",
                    "Setting “keep awake” not saved: {error}"
                );
                self.show_notice(&message, NoticeKind::Failure);
            }
        }
    }

    /// Select what to do after the last track.
    pub(crate) fn render_after_run_choice(&mut self, ui: &mut egui::Ui) {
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
}
