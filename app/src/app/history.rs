//! History page and moving tasks between the task list and the history.

#![forbid(unsafe_code)]

use crate::{
    about_text, app_log, fold_heading, history_day_heading, history_store, numeric, output_folder,
    paint_cover, play_file, recording_report, task_store, tr, tracks, trf, AudioLibraryApp,
    DeleteRequest, TaskAction, HISTORY_COVER, HISTORY_FILE_CHECK, MUTED,
};
use eframe::egui;
use std::path::PathBuf;

/// Note that earlier versions wrote into every history entry; it is removed on loading.
const LEGACY_SAMPLE_NOTE: &str = "Titelanfang und -ende sind nicht samplegenau geprüft.";

impl AudioLibraryApp {
    /// History page with search, day groups and the actions per entry.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub(crate) fn render_history(&mut self, ui: &mut egui::Ui) {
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
                            format!("Opened in the default player: {}", path.display()),
                        ),
                        Err(error) => {
                            self.history_status = crate::logged!(
                                info,
                                app_log::Area::History,
                                "„{}“ ließ sich nicht abspielen: {error}",
                                "“{}” could not be played: {error}",
                                path.display()
                            );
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

    /// Removes a history entry (`only`) or all. With `with_audio`, the recording is deleted
    /// beforehand; if this fails, the entry remains standing so that the file can still be
    /// found.
    pub(crate) fn remove_history(&mut self, only: Option<&std::path::Path>, with_audio: bool) {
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
        let status = || {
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
                status.push_str(tr!(
                    ", Audiodateien bleiben erhalten",
                    ", audio files are kept"
                ));
            }
            status.push('.');
            if let Some(first) = errors.first() {
                status = trf!(
                    "{status} {} Fehler, zuerst: {first}",
                    "{status} {} error(s), first: {first}",
                    errors.len()
                );
            }
            status
        };
        app_log::info(app_log::Area::History, crate::i18n::in_english(status));
        self.history_status = status();
        for error in errors.iter().skip(1) {
            app_log::debug(app_log::Area::History, error);
        }
    }

    /// Loads the history again from disk; older entries without a track ID get it from the
    /// recording log of the same file.
    pub(crate) fn refresh_history(&mut self) {
        match history_store::load() {
            Ok(mut history) => {
                // Entries from before version 0.2.0 do not have a track ID; the recording
                // log of the same file names them.
                if let Ok(folder) = output_folder::app_data_dir() {
                    let reports = [recording_report::FOLDER, recording_report::LEGACY_FOLDER]
                        .map(|name| folder.join(name));
                    for entry in &mut history {
                        // Older versions wrote this note in each entry; it no longer
                        // applies.
                        if entry.note.as_deref() == Some(LEGACY_SAMPLE_NOTE) {
                            entry.note = None;
                        }
                    }
                    for entry in history.iter_mut().filter(|entry| entry.track_id.is_none()) {
                        if let Some((id, title)) = reports.iter().find_map(|reports| {
                            recording_report::track_for_output(reports, &entry.path)
                        }) {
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
                let message = crate::logged!(
                    info,
                    app_log::Area::History,
                    "Verlauf konnte nicht geladen werden: {error}",
                    "History could not be loaded: {error}"
                );
                self.history_error = Some(message);
            }
        }
    }

    /// Creates the history entry of a finished task and removes it from the task list. If
    /// the entry fails, the task remains in the list as “Recorded”.
    pub(crate) fn archive_finished_task(
        &mut self,
        id: &str,
        entry: std::io::Result<history_store::Entry>,
    ) {
        let saved = entry.and_then(|entry| history_store::save(&entry).map(|()| entry));
        let entry = match saved {
            Ok(entry) => entry,
            Err(error) => {
                app_log::info(
                    app_log::Area::Tasks,
                    format!("History entry not created, the task stays in the list: {error}"),
                );
                return;
            }
        };
        self.refresh_history();
        let title = entry.title.unwrap_or_default();
        match self.drop_tasks(&[id.to_owned()]) {
            Ok(_) => app_log::info(
                app_log::Area::Tasks,
                format!("\"{title}\" is finished and now in the history."),
            ),
            Err(error) => app_log::info(
                app_log::Area::Tasks,
                format!("\"{title}\" is in the history but stays in the task list: {error}"),
            ),
        }
    }

    /// Note the track of a history entry again as a task, with artist and album, and take
    /// the entry from the history. The audio file is retained.
    pub(crate) fn restore_from_history(&mut self, file: &std::path::Path) {
        let Some(entry) = self
            .history
            .iter()
            .find(|entry| entry.file == file)
            .cloned()
        else {
            return;
        };
        let (Some(id), Some(title)) = (entry.track_id.clone(), entry.title.clone()) else {
            self.history_status = crate::logged!(
                info,
                app_log::Area::History,
                "Dieser Eintrag hat keine Titel-ID und lässt sich nicht zurücksetzen.",
                "This entry has no track ID and cannot be reset."
            );
            return;
        };
        if self.tasks.iter().any(|track| track.id == id) {
            self.history_status = crate::logged!(
                info,
                app_log::Area::History,
                "„{title}“ steht schon in der Aufgabenliste.",
                "“{title}” is already in the task list."
            );
            return;
        }
        let before = self.tasks.len();
        self.add_tracks([tracks::Track {
            id: id.clone(),
            title: title.clone(),
        }]);
        if self.tasks.len() == before {
            self.history_status = crate::logged!(
                info,
                app_log::Area::History,
                "„{title}“ konnte nicht wieder vorgemerkt werden; siehe Protokoll.",
                "“{title}” could not be queued again; see log."
            );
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
        if let Some(playlist) = &entry.playlist {
            self.task_playlists.insert(id.clone(), playlist.clone());
            self.save_task_playlists(true);
        }
        if let Err(error) = history_store::remove(&entry) {
            app_log::info(
                app_log::Area::History,
                format!("History entry for \"{title}\" not removed: {error}"),
            );
        }
        self.refresh_history();
        self.history_status = crate::logged!(
            info,
            app_log::Area::History,
            "„{title}“ ist wieder vorgemerkt; die Audiodatei bleibt erhalten.",
            "“{title}” is queued again; the audio file is kept."
        );
    }
}
