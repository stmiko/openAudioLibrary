//! Music page: web player view, page analysis, track selection and adding tracks.

#![forbid(unsafe_code)]

use crate::{
    app_log, automatic_recording, browse_view, decode_cover, level_view, received_frame,
    selection_header, selection_row, task_store, tr, tracks, trf, AudioLibraryApp, MediaOrigin,
    NoticeKind, TrackBoundaryObservation, MUTED, RECOGNITION_OFF, RECOGNITION_ON, SIDEBAR,
};
use eframe::egui;

impl AudioLibraryApp {
    /// Music page: navigation bar and the area in which the web player view is placed.
    pub(crate) fn render_music(&mut self, ui: &mut egui::Ui) {
        egui::Frame::default()
            .fill(SIDEBAR)
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let recording = self.any_slot_recording();
                    let browsing = self.browse.is_some();
                    let ready = browsing || (self.slot.webview.is_some() && !recording);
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
                                "mouse"
                            } else {
                                "keyboard or accessibility aid"
                            };
                            app_log::debug(
                                app_log::Area::Webplayer,
                                format!("Button \"{action}\" triggered by {source}"),
                            );
                            self.browser_action(action);
                        }
                    }
                    if browsing {
                        self.render_browse_hint(ui);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.render_recognition_toggle(ui);
                    });
                });
            });
        if !self.slot.recording_status.is_empty() {
            ui.label(&self.slot.recording_status);
        }
        if !self.track_status.is_empty() {
            ui.label(&self.track_status);
        }
        let rect = ui.available_rect_before_wrap();
        {
            self.slot.webview_rect = Some(rect);
        }
        ui.painter()
            .rect_filled(rect, 4.0, egui::Color32::from_rgb(20, 20, 20));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.centered_and_justified(|ui| {
                let message = self.webview_placeholder();
                // Not selectable: the label fills the whole area under the web player. On
                // macOS egui still sees the pointer there and would show its text cursor
                // over the page instead of the cursor WebKit sets (hand on links).
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(message)
                            .size(22.0)
                            .color(egui::Color32::from_gray(190)),
                    )
                    .selectable(false),
                );
            });
        });
    }

    /// Text shown in place of the web player while it is not visible.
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

    /// Note next to the navigation buttons, as long as the view is visible for browsing
    /// instead of the web player.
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

    /// Closes the view for browsing during a run, if one is open.
    pub(crate) fn close_browse_view(&mut self) {
        if self.browse.take().is_some() {
            app_log::info(app_log::Area::Webplayer, "Browsing view closed");
        }
    }

    fn browser_action(&mut self, action: &str) {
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
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Webplayer,
                    "Webplayer-Navigation fehlgeschlagen: {error}",
                    "Web player navigation failed: {error}"
                );
            }
        }
    }

    fn start_analysis(&mut self) {
        self.analysis_id = self.analysis_id.wrapping_add(1);
        self.selection.clear();
        self.analysis_error.clear();
        self.selection_open = true;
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
                            format!("Page analysis {} started", self.analysis_id),
                        );
                    }
                    Err(error) => {
                        self.analysis_started = None;
                        self.analysis_error = crate::logged!(
                            info,
                            app_log::Area::Recognition,
                            "Analyse konnte nicht gestartet werden: {error}",
                            "Analysis could not be started: {error}"
                        );
                    }
                }
            } else {
                self.analysis_started = None;
                self.analysis_error = crate::logged!(
                    info,
                    app_log::Area::Recognition,
                    "Webplayer ist nicht verfügbar.",
                    "Web player is not available."
                );
            }
        }
    }

    /// Adds the candidates that are not yet queued to the task list and saves it.
    /// Returns `false` if the task list was not loaded or could not be saved; `true` also
    /// when nothing new was added.
    pub(crate) fn add_tracks(
        &mut self,
        candidates: impl IntoIterator<Item = tracks::Track>,
    ) -> bool {
        if let Some(error) = &self.tasks_load_error {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "{error} Neue Titel wurden nicht gespeichert.",
                "{error} New tracks were not saved."
            );
            self.show_notice(
                tr!(
                    "Nicht hinzugefügt: Aufgabenliste nicht geladen",
                    "Not added: task list not loaded"
                ),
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
            self.track_status = crate::logged!(
                debug,
                app_log::Area::Tasks,
                "Keine neuen Titel hinzugefügt.",
                "No new tracks added."
            );
            self.show_notice(
                tr!("Schon in der Aufgabenliste", "Already in the task list"),
                NoticeKind::Unchanged,
            );
            return true;
        }
        if let Err(error) = task_store::save(&updated) {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Aufgabenliste konnte nicht gespeichert werden: {error}",
                "Task list could not be saved: {error}"
            );
            self.show_notice(
                tr!(
                    "Nicht hinzugefügt: Aufgabenliste nicht gespeichert",
                    "Not added: task list not saved"
                ),
                NoticeKind::Failure,
            );
            return false;
        }
        self.tasks = updated;
        // durations from the page analysis, as far as the page has displayed them.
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
        self.track_status = crate::logged!(
            info,
            app_log::Area::Tasks,
            "{count} Titel zur Aufgabenliste hinzugefügt.",
            "{count} track(s) added to the task list."
        );
        let notice = match (count, first_title) {
            (1, Some(title)) => trf!("Hinzugefügt: {title}", "Added: {title}"),
            _ => trf!("{count} Titel hinzugefügt", "{count} track(s) added"),
        };
        self.show_notice(&notice, NoticeKind::Success);
        app_log::debug(
            app_log::Area::Tasks,
            format!("Added track IDs: {}", added.join(", ")),
        );
        true
    }

    /// Window with the tracks found by the page analysis, from which the user picks the
    /// tracks to queue.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub(crate) fn render_track_selection(&mut self, ctx: &egui::Context) {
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

    /// Button that switches track recognition on and off.
    pub(crate) fn render_recognition_toggle(&mut self, ui: &mut egui::Ui) -> egui::Response {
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
                    "Track recognition switched on"
                } else {
                    "Track recognition switched off"
                },
            );
            {
                self.slot.recognition_needs_sync = true;
            }
            if !self.recognition_enabled {
                self.detected_tracks.clear();
            }
        }
        response
    }

    /// Reads the pending messages of the track recognition script (detected tracks,
    /// playback state, metadata) and updates tasks and recording accordingly.
    #[expect(
        clippy::too_many_lines,
        reason = "One sequence in fixed order; splitting by line count would separate state changes that belong together"
    )]
    pub(crate) fn poll_tracks(&mut self) {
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
                            format!("{} tracks recognised on the page", unique.len()),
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
                            "Track {} queued through the web player, length on the page: {}",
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
                                "Length of {id}: {seconds:.3} s ({})",
                                if length == played { "playback" } else { "page" }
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
                                "Media metadata: artist {}, album {}, image {}",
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
                                Some(title) => format!("Current track: {title}"),
                                None => "No current track".into(),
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
                            format!("Current track ID: {}", id.unwrap_or("none")),
                        );
                    }
                    self.slot.current_track = track;
                }
                Ok(tracks::Message::Playback { state }) => {
                    if state != self.slot.playback_state {
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!("Playback state: {state:?}"),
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
                            "Invalid media time observation discarded",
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
                                        "Media time back-calculation for track {} started",
                                        track.id
                                    ),
                                );
                            }
                        } else {
                            app_log::debug(
                                app_log::Area::Recognition,
                                "Media time observation does not match the active track",
                            );
                        }
                    } else {
                        app_log::debug(
                            app_log::Area::Recognition,
                            "Media time observation without an active track",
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
                                "Track boundary {boundary:?}: track {}, position {position:.3} s, duration {duration:.3} s{}{}",
                                track.id,
                                reason
                                    .map(|reason| format!(", reason {reason:?}"))
                                    .unwrap_or_default(),
                                trigger
                                    .as_ref()
                                    .map(|trigger| format!(
                                        ", event {:.32} at position {:?} s, duration {:?} s, paused {:?}, same track {:?}",
                                        trigger.event,
                                        trigger.position,
                                        trigger.duration,
                                        trigger.paused,
                                        trigger.same_track
                                    ))
                                    .unwrap_or_default(),
                            ),
                        );
                    } else {
                        app_log::info(
                            app_log::Area::Recognition,
                            format!("Track boundary {boundary:?} with invalid values discarded"),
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
                            app_log::info(
                                app_log::Area::Webplayer,
                                crate::i18n::in_english(|| {
                                    self.shortened_playback(&track.id, duration)
                                })
                                .unwrap_or_else(|| reason.clone()),
                            );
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
                                                    "Media time back-calculation for track {}: {} values, QPC {}–{} (100 ns)",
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
                                                self.track_status = crate::logged!(
                                                    info,
                                                    app_log::Area::Recognition,
                                                    "Ungültige Diagnose zum Medienereignis.",
                                                    "Invalid diagnosis for the media event."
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
                        || "no track".to_owned(),
                        |track| format!("track “{}”", track.title),
                    );
                    app_log::debug(
                        app_log::Area::Webplayer,
                        format!(
                            "Media event {}: position {}, duration {}, {}, {track}",
                            event.name(),
                            seconds(position),
                            seconds(duration),
                            if paused { "paused" } else { "running" },
                        ),
                    );
                }
                Ok(tracks::Message::MediaElements { elements }) => {
                    let elements: Vec<String> = elements
                        .iter()
                        .take(8)
                        .map(|element| element.chars().take(300).collect())
                        .collect();
                    app_log::debug(
                        app_log::Area::Webplayer,
                        format!(
                            "{} media elements on the page: {}",
                            elements.len(),
                            elements.join(" | ")
                        ),
                    );
                }
                Ok(tracks::Message::MediaBuffered { ranges, position }) => {
                    // Only for the log: where the player has loaded the track, to compare
                    // with short silences in a recording.
                    let ranges: Vec<String> = ranges
                        .iter()
                        .take(16)
                        .filter(|[start, end]| start.is_finite() && end.is_finite())
                        .map(|[start, end]| format!("{start:.3}–{end:.3}"))
                        .collect();
                    let position = position
                        .filter(|value| value.is_finite() && *value >= 0.0)
                        .map_or_else(|| "–".to_owned(), |value| format!("{value:.3} s"));
                    app_log::debug(
                        app_log::Area::Webplayer,
                        format!(
                            "Buffered: {} at position {position}",
                            if ranges.is_empty() {
                                "nothing".to_owned()
                            } else {
                                format!("{} s", ranges.join(", "))
                            }
                        ),
                    );
                }
                Ok(tracks::Message::RecognitionReady) => {
                    app_log::debug(
                        app_log::Area::Recognition,
                        "Track recognition of the page ready",
                    );
                    self.slot.track_boundary = None;
                    self.slot.previous_track_boundary = None;
                    self.slot.media_progress = None;
                    self.slot.recognition_needs_sync = true;
                    self.side_views_need_language = true;
                    self.slot.page_lock_sent = None;
                }
                Ok(tracks::Message::OpenAnalysis) => {
                    app_log::debug(
                        app_log::Area::Recognition,
                        "Page analysis requested through the web player",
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
                            format!("Page structure at page analysis {id}: {text}"),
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
                            format!("Page analysis {id}: {} tracks found", unique.len()),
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
                            format!("Outdated result of page analysis {id} discarded"),
                        );
                    }
                }
                Ok(tracks::Message::NowPlayingCover { title, bytes }) => {
                    match decode_cover(&bytes) {
                        Ok(_) => self.slot.playing_cover = Some((title, bytes)),
                        Err(error) => app_log::debug(
                            app_log::Area::Recognition,
                            format!("Cover image from the media metadata discarded: {error}"),
                        ),
                    }
                }
                Ok(tracks::Message::TrackCover { track, bytes }) => {
                    if self.tasks.iter().any(|task| task.id == track) {
                        match decode_cover(&bytes) {
                            Ok(_) => self.remember_cover(&track, &bytes, "page"),
                            Err(error) => app_log::debug(
                                app_log::Area::Tasks,
                                format!("Cover image for track {track} discarded: {error}"),
                            ),
                        }
                    }
                }
                Ok(tracks::Message::TrackDetails { details }) => {
                    self.take_page_details(details);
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
                            format!("Cover image for track {track} discarded: {error}"),
                        ),
                    }
                }
                Err(error) => {
                    if self.selection_open && self.analysis_started.is_some() {
                        self.analysis_started = None;
                        self.analysis_error = crate::logged!(
                            info,
                            app_log::Area::Recognition,
                            "Seitenanalyse: {error}",
                            "Page analysis: {error}"
                        );
                    } else {
                        self.track_status = crate::logged!(
                            info,
                            app_log::Area::Recognition,
                            "Titelerkennung: {error}",
                            "Track recognition: {error}"
                        );
                    }
                }
            }
        }
        // Only after all messages: Track ID, Metadata and Trackstart arrive separately.
        self.fill_tags_from_player();
    }
}
