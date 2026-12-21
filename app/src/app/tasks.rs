//! Tasks page: queued tracks, groups, removing and pausing tasks, listening.

#![forbid(unsafe_code)]

use crate::{
    app_log, automatic_recording, clock, fold_heading, gap_label, history_store, i18n,
    live_gap_text, no_audio_output, numeric, paint_cover, task_store, tr, track_about, tracks, trf,
    AudioLibraryApp, DeleteRequest, TaskAction, DURATION_COLUMN, GAP_COLOR, MUTED, PAUSED,
    RECOGNITION_ON, RECORDING_DOT, SURFACE, TASK_COVER, TASK_DONE, USER_ABORT,
};
use eframe::egui;
use std::path::PathBuf;

impl AudioLibraryApp {
    /// Name of the playlist or album under which `id` was queued.
    pub(crate) fn task_group(&self, id: &str) -> Option<&str> {
        self.task_playlists.get(id).map(String::as_str)
    }

    /// Tasks page: recording card, queued tracks by group and the actions for a run.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub(crate) fn render_tasks(&mut self, ui: &mut egui::Ui) {
        self.history_covers.poll(ui.ctx());
        if let Some(error) = &self.tasks_load_error {
            ui.heading(tr!("Aufnahmen", "Recordings"));
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            Self::render_recording_card(ui, &self.recording_card());
            return;
        }
        if self.tasks.is_empty() {
            // After the last track, the list is empty; its signal levels remain.
            Self::render_recording_card(ui, &self.recording_card());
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
            self.render_gap_diagnostics(ui);
            self.render_player_diagnostics(ui);
        }
        {
            ui.add_space(6.0);
            Self::render_recording_card(ui, &self.recording_card());
        }
        ui.separator();
        let mut start = None;
        let mut reset: Option<String> = None;
        let mut restart: Option<String> = None;
        let mut remove: Option<Vec<String>> = None;
        let mut cancel: Option<String> = None;
        // Without ongoing recording, all tracks can be edited, while one recording all but
        // the current one.
        let idle = !self.automatic_active();
        let can_record = idle && !self.audio_output_blocks();
        let mut pause: Option<String> = None;
        let mut pause_selection: Option<(Vec<String>, bool)> = None;
        // Track that is currently being recorded.
        let running: Vec<String> = self
            .slot
            .automatic_recording
            .iter()
            .map(|run| run.track().id.clone())
            .collect();
        let editable: Vec<String> = self
            .tasks
            .iter()
            .filter(|track| !running.contains(&track.id))
            .map(|track| track.id.clone())
            .collect();
        let tasks = &self.tasks;
        self.task_selection
            .retain(|id| tasks.iter().any(|track| &track.id == id) && !running.contains(id));
        self.task_errors
            .retain(|id, _| tasks.iter().any(|track| &track.id == id));
        let selected = self.task_selection.len();
        // Progress of the line whose track is currently being recorded.
        let recorded: Vec<(String, f64, f64)> =
            self.slot.recorded_track_progress().into_iter().collect();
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
                let output = self.task_outputs.get(&track.id).map(|path| {
                    (
                        path,
                        self.task_output_notes.get(&track.id).map(String::as_str),
                    )
                });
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
                    let cancellable = !removable && self.slot.conversion.is_none();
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
                        if cancellable {
                            cancel = Some(track.id.clone());
                        }
                    }
                    let progress = recorded
                        .iter()
                        .find(|(id, _, _)| *id == track.id)
                        .map(|(_, position, duration)| (*position, *duration));
                    let error = self.task_errors.get(&track.id).map(String::as_str);
                    let diagnosis = self.task_aborts.get(&track.id).filter(|_| {
                        output.is_none() && error.is_none() && !running.contains(&track.id)
                    });
                    let diagnosis =
                        diagnosis.map(|abort| (abort.summary(), abort.details(&track.id)));
                    let diagnosis = diagnosis
                        .as_ref()
                        .map(|(summary, details)| (*summary, details.as_str()));
                    let length = self.task_durations.get(&track.id).copied();
                    // Pauses are displayed like a state as long as nothing more important
                    // (recording, output, error) is pending.
                    let error = error.or_else(|| {
                        (self.task_paused.contains(&track.id) && output.is_none()).then_some(PAUSED)
                    });
                    let live_gap = self
                        .slot
                        .live_gaps
                        .as_ref()
                        .filter(|_| running.contains(&track.id))
                        .map(|live| live_gap_text(live, self.gap_retries.contains_key(&track.id)));
                    let progress = progress
                        .map(|(position, duration)| (position, duration, live_gap.as_deref()));
                    let details = track_about(self.task_tags.get(&track.id));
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
        if let Some(group) = start_group {
            self.start_group_recording(group);
        }
        if let Some(key) = toggle_group {
            if !self.collapsed_task_groups.remove(&key) {
                self.collapsed_task_groups.insert(key);
            }
        }
        if let Some(id) = start {
            self.start_automatic_recording(Some(&id));
        }
        if let Some(id) = reset {
            self.reset_task(&id);
        }
        if let Some(id) = restart {
            self.restart_running_task(&id);
        }
        if let Some(id) = pause {
            self.toggle_pause(&id);
        }
        if let Some((ids, pausing)) = pause_selection {
            self.set_paused(&ids, pausing);
        }
        if let Some(id) = cancel {
            self.cancel_request = Some(id);
        }
        if let Some(ids) = remove {
            // Multiple tasks or one with an existing output go through the dialog; a single
            // queued task is removed directly.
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
    pub(crate) fn remove_tasks(&mut self, ids: &[String], with_audio: bool) {
        {
            if let Some(error) = &self.tasks_load_error {
                let text = || {
                    trf!(
                        "{error} Es wurde nichts entfernt.",
                        "{error} Nothing was removed."
                    )
                };
                app_log::info(app_log::Area::Tasks, i18n::in_english(text));
                self.track_status = text();
                return;
            }
        }
        let running = self.running_task_id().map(str::to_owned);
        let mut targets: Vec<&String> = ids
            .iter()
            .filter(|id| self.tasks.iter().any(|track| &track.id == *id))
            .filter(|id| running.as_ref() != Some(*id))
            .collect();
        // The running track remains; all others can be removed.
        let kept_running = running.as_ref().is_some_and(|id| ids.contains(id));
        if targets.is_empty() {
            if kept_running {
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Der gerade aufgenommene Titel kann nicht entfernt werden.",
                    "The track being recorded cannot be removed."
                );
            }
            return;
        }
        let audio = with_audio.then(|| self.delete_task_audio(&mut targets));
        let targets: Vec<String> = targets.into_iter().cloned().collect();
        let removed = match self.drop_tasks(&targets) {
            Ok(removed) => removed,
            // `drop_tasks` has logged the reason.
            Err(error) => {
                self.track_status = error;
                return;
            }
        };
        let status = || {
            let mut notes: Vec<String> = Vec::new();
            if kept_running {
                notes.push(tr!("der laufende Titel bleibt", "the running track stays").into());
            }
            if let Some((deleted, missing, failed)) = audio {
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
                if failed > 0 {
                    notes.push(trf!(
                        "{failed} Aufgabe(n) bleiben, weil ihre Audiodatei nicht gelöscht werden konnte (siehe Protokoll)",
                        "{failed} task(s) remain because their audio file could not be deleted (see log)"
                    ));
                }
            }
            let mut status = trf!("{removed} Aufgabe(n) entfernt", "{removed} task(s) removed");
            for note in notes {
                status.push_str(", ");
                status.push_str(&note);
            }
            status.push('.');
            status
        };
        app_log::info(app_log::Area::Tasks, i18n::in_english(status));
        self.track_status = status();
        app_log::debug(
            app_log::Area::Tasks,
            format!("Removed track IDs: {}", targets.join(", ")),
        );
    }

    /// Deletes the output files of `targets` and keeps in `targets` only the tasks whose
    /// file is gone. Gives the deleted, missing and failed files.
    fn delete_task_audio(&self, targets: &mut Vec<&String>) -> (usize, usize, usize) {
        let mut deleted = 0;
        let mut missing = 0;
        let mut failed = Vec::new();
        for id in targets.iter() {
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
                            "Audio file {} could not be deleted: {error}",
                            output.display()
                        ),
                    );
                }
            }
        }
        targets.retain(|id| !failed.contains(id));
        (deleted, missing, failed.len())
    }

    /// Takes `targets` with all related information (output, runtime, playlist, tags, cover,
    /// break) from the task list and saves it. Provides the number of removed tasks or the
    /// reason why the list could not be saved; then everything remains unchanged.
    pub(crate) fn drop_tasks(&mut self, targets: &[String]) -> Result<usize, String> {
        let updated: Vec<tracks::Track> = self
            .tasks
            .iter()
            .filter(|track| !targets.contains(&track.id))
            .cloned()
            .collect();
        let removed = self.tasks.len() - updated.len();
        {
            if let Err(error) = task_store::save(&updated) {
                return Err(crate::logged!(
                    info,
                    app_log::Area::Tasks,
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
                        format!("Task status could not be saved: {error}"),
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
                            format!("Paused tasks could not be saved: {error}"),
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
                            format!("Cover image for {id} not deleted: {error}"),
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
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub(crate) fn render_task_row(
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
                                    "Ausgabe: {}\nNicht in den Verlauf übernommen; den Grund nennt das Protokoll unter „Output not finished“.", "Output: {}\nNot added to the history; the log gives the reason under “Output not finished”.",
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

    /// Resets a task to “Remarked”: Output status, note and error display expire, existing
    /// files are retained. This is also possible during an automatic recording, but not for
    /// the track that is currently being recorded.
    pub(crate) fn reset_task(&mut self, id: &str) {
        if self
            .slot
            .automatic_recording
            .as_ref()
            .is_some_and(|run| run.track().id == id)
        {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Der Titel wird gerade aufgenommen und kann nicht zurückgesetzt werden.",
                "The track is being recorded and cannot be reset."
            );
            return;
        }
        let title = self
            .tasks
            .iter()
            .find(|track| track.id == id)
            .map_or_else(|| id.to_owned(), |track| track.title.clone());
        if self.task_outputs.contains_key(id) {
            let Some(path) = &self.task_outputs_path else {
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Aufgabenausgaben sind nicht verfügbar.",
                    "Task outputs are not available."
                );
                return;
            };
            let mut outputs = self.task_outputs.clone();
            outputs.remove(id);
            if let Err(error) = task_store::save_outputs(path, &outputs) {
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Aufgabenstatus konnte nicht gespeichert werden: {error}",
                    "Task status could not be saved: {error}"
                );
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
        self.track_status = crate::logged!(
            info,
            app_log::Area::Tasks,
            "„{title}“ zurückgesetzt; vorhandene Dateien bleiben erhalten.",
            "“{title}” reset; existing files are kept."
        );
    }

    /// Loudspeaker button for listening, also between the tracks and without running; then
    /// it applies from the next recording. Striked out, as long as silent recording is
    /// carried out, with sound waves while listening. The process recording taps the sound
    /// before the device is silenced (measurement in `output_mute.rs`); listening does not
    /// change the recording.
    pub(crate) fn render_listen_button(&mut self, ui: &mut egui::Ui) {
        let title = self.slot.automatic_recording.as_ref().map_or_else(
            || "applies from the next recording".to_owned(),
            |run| format!("running track “{}”", run.track().title),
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
            format!("Monitoring switched on ({title}); stays active until switched off")
        } else {
            format!("Monitoring switched off ({title}); recordings run muted again")
        };
        app_log::info(app_log::Area::Recording, message);
    }

    /// Enable monitoring only while the run starts or plays its own track. Stay muted
    /// between tracks and after the run. The player can start another track automatically
    /// (observed after 67 ms), and each run waits for silence before starting.
    pub(crate) fn listening_now(&self) -> bool {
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

    /// Pause an open track or continue it.
    pub(crate) fn toggle_pause(&mut self, id: &str) {
        let pausing = !self.task_paused.contains(id);
        self.set_paused(&[id.to_owned()], pausing);
    }

    /// Track from `ids` in the order of the list, the state of which changes when paused or
    /// continued. The running track and already recorded tracks cannot be paused.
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
    pub(crate) fn set_paused(&mut self, ids: &[String], pausing: bool) {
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
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Pause konnte nicht gespeichert werden: {error}",
                    "Pause could not be saved: {error}"
                );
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
        let title = self
            .tasks
            .iter()
            .find(|track| &track.id == first)
            .map_or("", |track| track.title.as_str());
        let what = || {
            if ids.len() == 1 {
                trf!("„{title}“", "“{title}”")
            } else {
                trf!("{} Titel", "{} tracks", ids.len())
            }
        };
        // When pausing, the status names all paused tracks of the list, not only those of
        // this click, so that pausing one by one still shows how many are waiting.
        let paused_in_list = self
            .tasks
            .iter()
            .filter(|track| self.task_paused.contains(&track.id))
            .count();
        let automatic = self.automatic_active();
        let status = || {
            if pausing && paused_in_list > 1 {
                trf!(
                    "{paused_in_list} Titel pausiert; die automatische Aufnahme überspringt sie.",
                    "{paused_in_list} tracks paused; automatic recording skips them."
                )
            } else if pausing {
                trf!(
                    "{} pausiert; die automatische Aufnahme überspringt ihn.",
                    "{} paused; automatic recording skips it.",
                    what()
                )
            } else if automatic {
                trf!("{} wieder vorgemerkt.", "{} queued again.", what())
            } else {
                trf!(
                    "{} wieder vorgemerkt. Es läuft keine Aufnahme; „Liste abarbeiten“ startet sie.",
                    "{} queued again. No recording is running; “Work through list” starts it.",
                    what()
                )
            }
        };
        app_log::info(app_log::Area::Tasks, i18n::in_english(status));
        self.track_status = status();
    }
}
