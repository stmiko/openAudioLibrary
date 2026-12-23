//! Automatic run through the task list: starting, driving and ending recordings per track.

#![forbid(unsafe_code)]

use crate::{
    app_log, automatic_recording, browse_view, clock, clock_text, gap_log, no_audio_output,
    numeric, output_folder, playback_not_paused, process_capture, slot_busy, take, task_store, tr,
    tracks, trf, AudioLibraryApp, LiveGaps, PendingStart, TrackBoundaryObservation,
    PAUSE_BEFORE_START,
};
use eframe::egui;

#[cfg(test)]
use crate::PAUSE_REQUESTS;

impl AudioLibraryApp {
    /// Finish the running track and stop the web player. The file is discarded at the end of
    /// the recording, even if the stop was already requested. Delivers the error if the web
    /// player did not stop.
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
    pub(crate) fn restart_running_task(&mut self, id: &str) {
        let refused = || {
            if self.running_task_id() != Some(id) {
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
            }
        };
        if let Some(reason) = refused() {
            app_log::info(
                app_log::Area::Tasks,
                crate::i18n::in_english(refused).unwrap_or(reason),
            );
            self.track_status = reason.into();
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
        let status = || {
            let text = trf!(
                "„{title}“ wird von vorne aufgenommen; die angefangene Aufnahme wird gelöscht.",
                "“{title}” is recorded from the start; the started recording is deleted."
            );
            match &pause_error {
                Some(error) => format!("{text} {error}"),
                None => text,
            }
        };
        app_log::info(app_log::Area::Tasks, crate::i18n::in_english(status));
        self.track_status = status();
    }

    /// Break off the running track at the user's request: the started recording is
    /// discarded, the task is removed, and the automatic recording continues to the next
    /// open track.
    pub(crate) fn cancel_running_task(&mut self, id: &str) {
        if self.running_task_id() != Some(id) {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Der Titel wird nicht mehr aufgenommen; es wurde nichts abgebrochen.",
                "The track is no longer being recorded; nothing was cancelled."
            );
            return;
        }
        if self.slot.conversion.is_some() {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Die Aufnahme wird gerade gespeichert und lässt sich nicht mehr abbrechen.",
                "The recording is being saved and can no longer be cancelled."
            );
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
        let dropped = self.drop_tasks(&[id.to_owned()]);
        let status = || {
            let text = match &dropped {
                Ok(_) => trf!(
                    "„{title}“ abgebrochen und entfernt; die angefangene Aufnahme wird gelöscht. Es geht mit dem nächsten Titel weiter.", "“{title}” cancelled and removed; the started recording is deleted. Continuing with the next track."
                ),
                Err(error) => trf!("„{title}“ abgebrochen; {error}", "“{title}” cancelled; {error}"),
            };
            match &pause_error {
                Some(error) => format!("{text} {error}"),
                None => text,
            }
        };
        app_log::info(app_log::Area::Tasks, crate::i18n::in_english(status));
        self.track_status = status();
    }

    /// Whether a web player recording can start now: audio output usable, profile and web
    /// player present, no capture, output or conversion running, and WAV or FLAC chosen.
    pub(crate) fn webplayer_recording_can_start(&self) -> bool {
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

    /// Pauses every audio and video element of the web player page.
    ///
    /// # Errors
    ///
    /// Returns the message to show when there is no web player or the script fails.
    pub(crate) fn pause_webplayer(&self) -> Result<(), String> {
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

    /// Queues the tracks again that are still in the task list but already have an output;
    /// the files stay on disk. Errors and abort diagnoses of those tracks are cleared.
    pub(crate) fn retry_unverified_tasks(&mut self) {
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
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Aufgenommene Titel erneut vorgemerkt; Dateien bleiben erhalten.",
                    "Recorded tracks queued again; files are kept."
                );
            }
            Err(error) => {
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Aufgabenstatus konnte nicht gespeichert werden: {error}",
                    "Task status could not be saved: {error}"
                );
            }
        }
    }

    /// Takes over the track text of the web player for a task whose list had shown a
    /// different text. Decisive is the ID; file name, tags and history follow the web
    /// player.
    pub(crate) fn apply_player_title(&mut self, id: &str, old: &str, title: &str) {
        self.slot.retitled = true;
        let mut updated = self.tasks.clone();
        if let Some(task) = updated.iter_mut().find(|task| task.id == id) {
            title.clone_into(&mut task.title);
        }
        match task_store::save(&updated) {
            Ok(()) => self.tasks = updated,
            Err(error) => app_log::info(
                app_log::Area::Tasks,
                format!("Task list with the new title not saved: {error}"),
            ),
        }
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Title according to the web player \"{title}\" instead of \"{old}\" (ID {id}); file, tags and history use the title of the web player"
            ),
        );
    }

    /// Assigns a gap reported during the recording. In the music it lies when it begins
    /// between the received start and the received end of the running track; in front of it
    /// lies the lead, which is later cut off.
    pub(crate) fn note_live_gap(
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
                        "Gap in the running recording of \"{title}\": {ms} ms at about {} in the track",
                        clock(at)
                    ),
                );
            }
            None => app_log::debug(
                app_log::Area::Recording,
                format!(
                    "Gap of {ms} ms at WAV frame {} outside the running track",
                    gap.start
                ),
            ),
        }
    }

    /// The automatic recording is running or waiting for the next track.
    pub(crate) fn automatic_active(&self) -> bool {
        self.automatic_session || self.slot.automatic_recording.is_some()
    }

    /// Next open track, which is not running straight and has not been canceled in this
    /// session.
    pub(crate) fn next_unclaimed_task(&self) -> Option<tracks::Track> {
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
    pub(crate) fn start_group_recording(&mut self, group: Option<String>) {
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Record group: {}",
                group.as_deref().unwrap_or("Without album or playlist")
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
    pub(crate) fn drive_pending_start(&mut self, ctx: &egui::Context) {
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
            self.track_status = crate::logged!(info, app_log::Area::Tasks, "Automatische Aufnahme nicht gestartet: Der Webplayer hat nicht innerhalb von {} s angehalten.", "Automatic recording not started: the web player did not pause within {} s.",
                PAUSE_BEFORE_START.as_secs());
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Reason why no track can start right now.
    #[must_use]
    pub(crate) fn slot_not_ready(&self) -> Option<&'static str> {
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
    pub(crate) fn start_automatic_recording(&mut self, preferred: Option<&str>) {
        let error = self.automatic_start_blocker();
        if let Some(error) = error {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Automatische Aufnahme nicht gestartet: {error}",
                "Automatic recording not started: {error}"
            );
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
                    self.track_status = crate::logged!(info, app_log::Area::Tasks, "Für diesen Titel liegt bereits eine Aufnahme vor; bitte zuerst erneut vormerken.", "This track has already been recorded; please queue it again first.");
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
                        self.track_status = crate::logged!(
                            info,
                            app_log::Area::Tasks,
                            "Webplayer wird angehalten; die automatische Aufnahme beginnt danach.",
                            "Pausing the web player; automatic recording starts afterwards."
                        );
                    }
                    Err(error) => {
                        self.track_status = crate::logged!(
                            info,
                            app_log::Area::Tasks,
                            "Automatische Aufnahme nicht gestartet: {error}",
                            "Automatic recording not started: {error}"
                        );
                    }
                }
                return;
            }
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Automatische Aufnahme nicht gestartet: {reason}",
                "Automatic recording not started: {reason}"
            );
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
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Automatische Aufnahme nicht gestartet: Alle offenen Titel sind pausiert.",
                "Automatic recording not started: all open tracks are paused."
            );
            return;
        };
        if self.start_slot_run(track) {
            self.automatic_session = true;
        }
    }

    /// Starts the automatic run for `track` on `self.slot`. `false` if the recording could
    /// not begin.
    pub(crate) fn start_slot_run(&mut self, track: tracks::Track) -> bool {
        let Some(run) = automatic_recording::Run::new(vec![track]) else {
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Automatische Aufnahme: ungültige Aufgabenliste.",
                "Automatic recording: invalid task list."
            );
            return false;
        };
        self.track_status = crate::logged!(
            info,
            app_log::Area::Tasks,
            "Automatische Aufnahme startet: {}",
            "Automatic recording starting: {}",
            run.track().title
        );
        let run_track_id = run.track().id.clone();
        self.restart_next = None;
        self.slot.automatic_recording = Some(run);
        self.slot.run_started_unix_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|elapsed| elapsed.as_secs());
        // What went wrong last time belongs to the earlier attempt; a new recording of the
        // track starts without it.
        self.task_errors.remove(&run_track_id);
        if self.task_aborts.remove(&run_track_id).is_some() {
            self.save_task_aborts();
        }
        self.start_process_recording(false);
        if self.slot.process_recording.is_none() {
            self.slot.automatic_recording = None;
            self.track_status = self.slot.recording_status.clone();
            self.task_errors.insert(
                run_track_id,
                task_store::TaskError::now(self.slot.recording_status.clone()),
            );
            return false;
        }
        true
    }

    /// During automatic recording, starts the next open track as soon as the web player is
    /// free, and ends the session when there is nothing more to do.
    pub(crate) fn distribute_tasks(&mut self) {
        if !self.automatic_session {
            return;
        }
        let idle = self.slot.process_recording.is_none() && self.slot.conversion.is_none();
        if idle && self.slot_not_ready().is_none() {
            if let Some(track) = self.next_unclaimed_task() {
                if !self.start_slot_run(track) {
                    self.end_automatic_session("recording could not begin");
                    return;
                }
            }
        }
        if self.slot.automatic_recording.is_none() && self.next_unclaimed_task().is_none() {
            let finished = self.automatic_session;
            self.end_automatic_session("no open tracks left");
            if finished {
                self.start_power_countdown();
            }
        }
    }

    /// Ends the automatic session without touching a running recording; `reason` goes to
    /// the log. Does nothing if no session is active.
    pub(crate) fn end_automatic_session(&mut self, reason: &str) {
        if !self.automatic_session {
            return;
        }
        self.automatic_session = false;
        self.session_group = None;
        self.restart_next = None;
        app_log::info(
            app_log::Area::Tasks,
            format!("Automatic recording ended: {reason}"),
        );
    }

    /// Break off the automatic recording and end the session.
    pub(crate) fn abort_all_automatic(&mut self, reason: &str) {
        self.automatic_session = false;
        self.session_group = None;
        self.abort_automatic_recording(reason);
    }

    /// Breaks off the running automatic recording of the current track; the session
    /// continues with the next open track.
    pub(crate) fn abort_automatic_recording(&mut self, reason: &str) {
        self.abort_automatic_recording_with_media(reason, None);
    }

    /// Breaks off the running automatic recording. `media` carries the interruption reason
    /// and trigger reported by the web player, if the abort came from a media event; after
    /// `ClockMismatch` the track is recorded once more in the same session.
    pub(crate) fn abort_automatic_recording_with_media(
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
            let utc_ms = task_store::now_utc_ms();
            let (media_reason, trigger) = media.unwrap_or_default();
            self.task_errors.remove(id);
            Some(task_store::Abort::new(
                utc_ms,
                media_reason,
                media.is_none().then_some(reason),
                trigger,
            ))
        } else {
            self.task_errors
                .insert(id.clone(), task_store::TaskError::now(reason));
            None
        };
        let pause_error = self.pause_webplayer().err();
        let again = || {
            if retry {
                tr!(
                    "; der Titel wird einmal neu aufgenommen",
                    "; the track is recorded once more"
                )
            } else {
                ""
            }
        };
        let status = || {
            let text = trf!(
                "Automatische Aufnahme abgebrochen: {reason}{}",
                "Automatic recording cancelled: {reason}{}",
                again()
            );
            match &pause_error {
                Some(error) => format!("{text}; {error}"),
                None => text,
            }
        };
        app_log::info(app_log::Area::Tasks, crate::i18n::in_english(status));
        self.track_status = status();
        self.warn_recording(&trf!(
            "Aufnahme abgebrochen: {reason}{}",
            "Recording cancelled: {reason}{}",
            again()
        ));
        if self.slot.process_recording.is_some() && !self.slot.recording_stopping {
            self.slot.process_aborted = true;
            self.slot.keep_cancelled = media
                .and_then(|(_, trigger)| trigger)
                .is_some_and(|trigger| near_end(trigger, crate::KEEP_CANCELLED_NEAR_END));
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
    pub(crate) fn played_duration(&self, id: &str) -> Option<f64> {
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
    pub(crate) fn shortened_playback(&self, id: &str, duration: f64) -> Option<String> {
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

    /// Track ID of the ongoing automatic recording.
    pub(crate) fn running_task_id(&self) -> Option<&str> {
        self.slot
            .automatic_recording
            .as_ref()
            .map(|run| run.track().id.as_str())
    }

    /// Advances the automatic recording of the current track by one step, from the start of
    /// the capture to the end of playback.
    pub(crate) fn drive_automatic_recording(&mut self, ctx: &egui::Context) {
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
                self.track_status = crate::logged!(
                    info,
                    app_log::Area::Tasks,
                    "Automatische Aufnahme startet: {}",
                    "Automatic recording starting: {}",
                    run.track().title
                );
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
                    "Start of playback waits until the web player is loaded",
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
            self.track_status = crate::logged!(
                info,
                app_log::Area::Tasks,
                "Wiedergabestart angefordert: {}",
                "Playback start requested: {}",
                track.title
            );
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// `true` as long as a recording is running.
    #[must_use]
    pub(crate) fn any_slot_recording(&self) -> bool {
        self.slot.process_recording.is_some()
    }
}

/// Whether the web player broke off within `window` seconds of the end it reported. Without a
/// window, or without position and length, it never does.
fn near_end(trigger: &tracks::InterruptionTrigger, window: Option<f64>) -> bool {
    match (window, trigger.position, trigger.duration) {
        (Some(window), Some(position), Some(duration)) => {
            position.is_finite() && duration.is_finite() && (duration - position).abs() <= window
        }
        _ => false,
    }
}

#[cfg(test)]
mod near_end_tests {
    use super::near_end;
    use crate::tracks::InterruptionTrigger;

    fn trigger(position: Option<f64>, duration: Option<f64>) -> InterruptionTrigger {
        InterruptionTrigger {
            event: "timeupdate".to_owned(),
            position,
            duration,
            paused: Some(false),
            same_track: Some(true),
        }
    }

    #[test]
    fn only_the_last_second_counts_and_only_with_a_window() {
        let at_end = trigger(Some(257.167), Some(257.167));
        assert!(near_end(&at_end, Some(1.0)));
        assert!(!near_end(&at_end, None));
        assert!(near_end(&trigger(Some(256.2), Some(257.167)), Some(1.0)));
        assert!(!near_end(&trigger(Some(250.0), Some(257.167)), Some(1.0)));
        assert!(!near_end(&trigger(None, Some(257.167)), Some(1.0)));
        assert!(!near_end(
            &trigger(Some(f64::NAN), Some(257.167)),
            Some(1.0)
        ));
    }
}
