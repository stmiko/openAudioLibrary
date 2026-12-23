//! Process capture: starting, stopping, finishing and writing a recording.

#![forbid(unsafe_code)]

use crate::{
    app_log, audio_tags, automatic_recording, dropouts, exclusive_webview, finish_flac, finish_wav,
    gap_log, gap_note, gap_repair, gaps_in_output, history_store, in_music, no_audio_output,
    output_folder, process_capture, process_loopback, received_frame, recording_profile,
    recording_report, repair_and_output, silence_warning, take, task_store, tr, tracks, trf,
    wav_trim, AudioLibraryApp, FirstTake, OutputDone,
};
use eframe::egui;
use std::path::PathBuf;

impl AudioLibraryApp {
    /// Where a web player recording in `format` is written: the task's folder and name
    /// during the automatic recording, otherwise a unique name in `folder`.
    fn recording_target(
        &self,
        folder: &std::path::Path,
        format: output_folder::OutputFormat,
    ) -> Result<PathBuf, String> {
        let path = if let Some(run) = &self.slot.automatic_recording {
            let day = output_folder::local_day().map_err(|error| error.to_string())?;
            let playlist = self.task_playlists.get(&run.track().id).map(String::as_str);
            let target =
                output_folder::recording_folder(folder, self.output_subfolders, &day, playlist)
                    .map_err(|error| {
                        trf!(
                            "Unterordner nicht angelegt: {error}",
                            "Subfolder not created: {error}"
                        )
                    })?;
            output_folder::recording_path(&target, &run.track().title, format)
                .map_err(|error| error.to_string())?
        } else {
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| error.to_string())?;
            folder.join(trf!(
                "Webplayer-Aufnahme-{}-{}.wav",
                "Web-player-recording-{}-{}.wav",
                time.as_nanos(),
                std::process::id()
            ))
        };
        Ok(path)
    }

    /// The chosen output format if web player recordings can be saved in it (WAV or FLAC).
    fn web_recording_format(&self) -> Result<output_folder::OutputFormat, String> {
        let format = self.output_format.ok_or(tr!(
            "Ausgabeformat ist nicht verfügbar",
            "Output format is not available"
        ))?;
        if matches!(
            format,
            output_folder::OutputFormat::Wav | output_folder::OutputFormat::Flac
        ) {
            Ok(format)
        } else {
            Err(tr!(
                "Für Webplayer-Aufnahmen WAV oder FLAC wählen",
                "Choose WAV or FLAC for web player recordings"
            )
            .to_owned())
        }
    }

    /// Starts capturing the web player's process tree; `diagnostic` marks a recording
    /// started for diagnosis, which is saved as WAV. Failures are shown in the recording
    /// status.
    pub(crate) fn start_process_recording(&mut self, diagnostic: bool) {
        let result = (|| {
            if let Some(error) = &self.audio_output_error {
                if !self.record_without_output {
                    return Err(format!("{} ({error})", no_audio_output()));
                }
                app_log::info(
                    app_log::Area::Recording,
                    format!("Diagnosis: recording without output device, no muting ({error})"),
                );
            }
            if self.convert_page.running() {
                return Err(tr!(
                    "Eine Konvertierung läuft; bitte warten oder sie abbrechen",
                    "A conversion is running; please wait or cancel it"
                )
                .to_owned());
            }
            let webview = self.slot.webview.as_ref().ok_or(tr!(
                "Webplayer ist nicht verfügbar",
                "Web player is not available"
            ))?;
            if self.slot.recording_profile.is_none() {
                return Err(tr!(
                    "Webplayer-Profil ist nicht geöffnet",
                    "Web player profile is not open"
                )
                .to_owned());
            }
            let folder = self.output_folder.as_ref().ok_or(tr!(
                "Bitte zuerst einen Ausgabeordner auswählen",
                "Please choose an output folder first"
            ))?;
            let format = self.web_recording_format()?;
            let path = self.recording_target(folder, format)?;
            let pid = process_loopback::browser_process_id(webview)?;
            app_log::debug(
                app_log::Area::Recording,
                format!("Browser process of the web player: PID {pid}"),
            );
            let recording = process_loopback::ProcessRecording::start(pid, path.clone())
                .map_err(|error| error.to_string())?;
            Ok((recording, path, format))
        })();
        let kind = if diagnostic {
            "Diagnostic recording"
        } else {
            "Web player recording"
        };
        app_log::info(
            app_log::Area::Recording,
            format!(
                "{kind} requested; track: {}",
                self.slot
                    .playing_title
                    .as_deref()
                    .unwrap_or("not recognised")
            ),
        );
        match result {
            Ok((recording, path, format)) => {
                app_log::info(
                    app_log::Area::Recording,
                    format!(
                        "{kind}: target {}; format {}",
                        path.display(),
                        format.label()
                    ),
                );
                self.slot.process_recording = Some(recording);
                self.slot.output_target = Some(path);
                self.slot.retitled = false;
                self.slot.process_diagnostic = diagnostic;
                self.slot.recording_format = Some(format);
                self.slot.recording_status = tr!(
                    "Webplayer-Aufnahme wird gestartet …",
                    "Starting web player recording …"
                )
                .into();
            }
            Err(error) => {
                self.slot.recording_status = crate::logged!(
                    info,
                    app_log::Area::Recording,
                    "Webplayer-Aufnahme konnte nicht gestartet werden: {error}",
                    "Web player recording could not be started: {error}"
                );
            }
        }
    }

    /// Asks the running capture to stop; the file is finished when the capture reports its
    /// result.
    pub(crate) fn stop_recording(&mut self) {
        let result = self
            .slot
            .process_recording
            .as_ref()
            .map(process_loopback::ProcessRecording::request_stop);
        if let Some(result) = result {
            match result {
                Ok(()) => {
                    self.slot.recording_stopping = true;
                    self.slot.recording_status =
                        tr!("Aufnahme wird abgeschlossen …", "Finishing recording …").into();
                    app_log::info(app_log::Area::Recording, "Stop of the recording requested");
                }
                Err(error) => {
                    self.slot.recording_status = crate::logged!(
                        info,
                        app_log::Area::Recording,
                        "Stop fehlgeschlagen: {error}",
                        "Stop failed: {error}"
                    );
                }
            }
        }
    }

    /// Outputs a tested recording. `trim`: Frames to be removed before the first signal. The
    /// file is under its temporary name until publication; if the output fails, it is
    /// removed.
    pub(crate) fn finish_capture(
        &mut self,
        ctx: &egui::Context,
        result: Result<
            (
                process_loopback::RecordingSummary,
                process_capture::SealedWav,
            ),
            String,
        >,
        trim: Option<u64>,
        repair: Option<gap_repair::Plan>,
    ) {
        let format = self.slot.recording_format.take();
        self.slot.recording_stopping = false;
        let tags = self.recording_tags();
        // If the web player has reported another track text, the file gets the name;
        // existing files remain unaffected.
        let result = result.map(|(summary, mut wav)| {
            if std::mem::take(&mut self.slot.retitled) {
                self.retarget_output(&mut wav, format);
                self.slot.output_target = Some(wav.destination().to_path_buf());
            }
            (summary, wav)
        });
        match result {
            Ok((summary, wav)) if format == Some(output_folder::OutputFormat::Flac) => {
                let range = trim.and_then(|skip| {
                    Some(u32::try_from(skip).ok()?..u32::try_from(summary.frames).ok()?)
                });
                if trim.is_some() && range.is_none() {
                    self.add_conversion_warning(
                        || tr!("Stille am Anfang nicht entfernt: Die Aufnahme ist für den Framebereich zu lang.", "Silence at the start not removed: the recording is too long for the frame range."),
                    );
                }
                if let Err(error) = self.start_flac_conversion(ctx, summary, wav, range, repair) {
                    self.finish_recording(&Err(error));
                }
            }
            Ok((summary, wav)) if format == Some(output_folder::OutputFormat::Wav) => {
                if trim.is_some() || repair.is_some() {
                    if let Err(error) = self.start_wav_output(ctx, summary, wav, trim, repair) {
                        self.finish_recording(&Err(error));
                    }
                } else {
                    let result = finish_wav(wav, summary, None, &tags).map(|done| done.summary);
                    self.finish_recording(&result);
                }
            }
            Ok((_, wav)) => {
                let message = process_loopback::rejected(
                    || tr!("Unbekanntes Aufnahmeformat", "Unknown recording format"),
                    wav,
                );
                self.finish_recording(&Err(message));
            }
            Err(error) => self.finish_recording(&Err(error)),
        }
    }

    /// Re-forms the target name from the current track of the run, in the same folder. If
    /// this fails, the previous name remains.
    fn retarget_output(
        &self,
        wav: &mut process_capture::SealedWav,
        format: Option<output_folder::OutputFormat>,
    ) {
        let (Some(run), Some(folder)) = (
            self.slot.automatic_recording.as_ref(),
            wav.destination().parent(),
        ) else {
            return;
        };
        let format = format.unwrap_or(output_folder::OutputFormat::Wav);
        match output_folder::recording_path(folder, &run.track().title, format) {
            Ok(path) => {
                app_log::info(
                    app_log::Area::Output,
                    format!(
                        "Target name after the title of the web player: {}",
                        path.display()
                    ),
                );
                wav.retarget(path);
            }
            Err(error) => app_log::info(
                app_log::Area::Output,
                format!("Target name not adapted, the previous name stays: {error}"),
            ),
        }
    }

    /// Tags of the track that is currently being recorded automatically; otherwise empty.
    fn recording_tags(&self) -> audio_tags::Tags {
        self.slot
            .automatic_recording
            .as_ref()
            .map(|run| self.tags_for(run.track()))
            .unwrap_or_default()
    }

    /// Handles the result of a finished capture: checks it, trims and tags the audio, writes
    /// the output and updates task list, history and status. `started` is the capture start
    /// in QPC units of 100 ns, if it was reported.
    #[expect(
        clippy::too_many_lines,
        reason = "One sequence in fixed order; splitting by line count would separate state changes that belong together"
    )]
    pub(crate) fn finish_process_capture(
        &mut self,
        ctx: &egui::Context,
        result: Result<process_loopback::CaptureResult, String>,
        started: Option<u64>,
    ) {
        if std::mem::take(&mut self.slot.process_aborted) {
            let keep = std::mem::take(&mut self.slot.keep_cancelled);
            self.slot.process_diagnostic = false;
            self.slot.recording_format = None;
            self.slot.recording_stopping = false;
            self.leave_for_settings_after_failure();
            self.slot.recording_status = match result {
                Ok(capture) if keep => keep_cancelled(capture.wav),
                Ok(capture) => process_loopback::rejected(
                    || tr!("Aufnahme abgebrochen", "Recording cancelled"),
                    capture.wav,
                ),
                Err(error) => crate::logged!(
                    info,
                    app_log::Area::Recording,
                    "Aufnahme abgebrochen: {error}",
                    "Recording cancelled: {error}"
                ),
            };
            if started.is_some() {
                if self.slot.take.end == take::End::Recording {
                    self.slot.take.end = take::End::Cancelled;
                }
                self.log_lost_gaps(if self.restart_next.is_some() {
                    tr!(
                        "Die Aufnahme wurde verworfen, der Titel von vorne begonnen",
                        "The recording was discarded, the track started over"
                    )
                } else {
                    tr!(
                        "Die Aufnahme wurde abgebrochen und verworfen",
                        "The recording was cancelled and discarded"
                    )
                });
            }
            return;
        }
        // Without a reported start, the signal level indicator still shows the previous
        // recording; its result remains unchanged.
        if started.is_some() {
            match &result {
                Ok(_) if self.slot.take.end == take::End::Recording => {
                    self.slot.take.end = take::End::Saving;
                }
                Ok(_) => {}
                Err(error) => {
                    self.slot.take.break_off(error);
                    self.log_lost_gaps(tr!(
                        "Die Aufnahme ist gescheitert, es gibt keine Datei",
                        "The recording failed, there is no file"
                    ));
                }
            }
        }
        if !std::mem::take(&mut self.slot.process_diagnostic) {
            let mut report = self.capture_report(started);
            match result {
                Ok(result) => {
                    report.frames = Some(result.summary.frames);
                    // Only a fully recorded track is cut; aborted runs are already finished
                    // here.
                    let trim = if self.slot.automatic_recording.is_some() {
                        Self::leading_silence(&result.summary.info.path, &mut report)
                    } else {
                        None
                    };
                    // If all the gaps are in the silence that is cut off before the track,
                    // the output does not contain any of them. The diagnosis is then only in
                    // the recording log and as a DEBUG message, not in the surface or in the
                    // history.
                    let only_cut_off = result
                        .gaps_end
                        .is_some_and(|end| trim.is_some_and(|skip| end <= skip));
                    let mut warning = result.warning;
                    if only_cut_off {
                        if let Some(problem) = warning.take() {
                            let problem = format!("Only in the cut-off lead-in: {problem}");
                            app_log::debug(app_log::Area::Recording, &problem);
                            report.warning = Some(problem);
                        }
                    }
                    let (mut gaps, mut gap_frames, mut gaps_end) =
                        (result.gaps, result.gap_frames, result.gaps_end);
                    let (silences, belongs) = if self.slot.automatic_recording.is_some() {
                        self.unexpected_silences(result.silences, trim, &report)
                    } else {
                        (Vec::new(), false)
                    };
                    self.slot.silence_belongs = belongs;
                    if let Some(last) = silences.last() {
                        let problem = silence_warning(&silences, trim);
                        let end = last.start + last.frames;
                        if let Some(reported) = &mut warning {
                            reported.push(' ');
                            reported.push_str(&problem);
                            // After a discontinuity, the situation remains unknown.
                            gaps_end = gaps_end.map(|known| known.max(end));
                        } else {
                            // Reported gaps were only in advance.
                            (gaps, gap_frames, gaps_end) = (0, 0, Some(end));
                            warning = Some(problem);
                        }
                        gaps += u32::try_from(silences.len()).unwrap_or(u32::MAX);
                        gap_frames += silences.iter().map(|gap| gap.frames).sum::<u64>();
                        for silence in &silences {
                            self.slot.take.levels.add_gap(*silence);
                        }
                    }
                    let gap_list = result.gap_list.map(|mut list| {
                        list.extend(&silences);
                        list.sort_unstable_by_key(|gap| gap.start);
                        list
                    });
                    self.slot.output_note = warning.as_ref().map(|_| {
                        gap_note(
                            gaps,
                            gap_frames,
                            gaps_end,
                            trim,
                            result.summary.info.sample_rate,
                        )
                    });
                    self.slot.pending_report = Some(report);
                    self.slot.capture_problem = warning.is_some();
                    // If the repetition also has a gap, the filling from the first recording
                    // decides whether a warning remains.
                    let repair = warning
                        .as_ref()
                        .and(self.slot.automatic_recording.as_ref())
                        .and_then(|run| self.gap_retries.get(&run.track().id))
                        .map(|first| gap_repair::Plan {
                            donor: first.path.clone(),
                            donor_gaps: first.gaps.clone(),
                            gaps: gap_list.as_deref().map(|gaps| in_music(gaps, trim)),
                        });
                    if let (Some(problem), None) = (&warning, &repair) {
                        self.warn_recording(problem);
                    }
                    if warning.is_some() {
                        self.open_gap_report(gap_list.as_deref(), &silences, trim);
                    }
                    self.slot.capture_gaps = gap_list;
                    self.slot.capture_silences = silences;
                    self.slot.conversion_warning = warning;
                    self.finish_capture(ctx, Ok((result.summary, result.wav)), trim, repair);
                }
                Err(error) => {
                    self.slot.pending_report = Some(report);
                    self.warn_recording(&error);
                    self.finish_capture(ctx, Err(error), None, None);
                }
            }
            return;
        }
        self.slot.recording_format = None;
        self.slot.recording_stopping = false;
        self.leave_for_settings_after_failure();
        // The user himself has started and finished a diagnosis recording; it is output as
        // WAV, even with interruption.
        self.slot.recording_status = match result {
            Ok(result) => {
                let frames = result.summary.frames;
                if result.warning.is_some() {
                    self.open_gap_report(result.gap_list.as_deref(), &[], None);
                    self.gap_log.settle(gap_log::Outcome::Unrepaired(
                        tr!(
                            "Eine Diagnoseaufnahme wird nicht wiederholt",
                            "A diagnostic recording is not repeated"
                        )
                        .into(),
                    ));
                    self.gap_log.close(0);
                }
                let published = result.wav.publish();
                self.slot.take.end = match &published {
                    Ok(_) => take::End::Saved,
                    Err(error) => take::End::Failed(error.to_string()),
                };
                let warning = result.warning;
                let text = || {
                    match &published {
                    Ok(path) => match &warning {
                        Some(warning) => trf!(
                            "Diagnose fehlgeschlagen: {warning}; WAV zur Prüfung: {}", "Diagnosis failed: {warning}; WAV for checking: {}",
                            path.display()
                        ),
                        None => trf!(
                            "Diagnose beendet; WAV zur Prüfung: {} ({frames} Frames). Keine FLAC, kein Verlauf, kein Aufgabenabschluss.", "Diagnosis finished; WAV for checking: {} ({frames} frames). No FLAC, no history, no task completion.",
                            path.display()
                        ),
                    },
                    Err(error) => {
                        trf!("Diagnose-WAV konnte nicht gespeichert werden: {error}", "Diagnostic WAV could not be saved: {error}")
                    }
                }
                };
                app_log::info(app_log::Area::Recording, crate::i18n::in_english(text));
                text()
            }
            Err(error) => crate::logged!(
                info,
                app_log::Area::Recording,
                "Diagnose fehlgeschlagen: {error}",
                "Diagnosis failed: {error}"
            ),
        };
    }

    /// Includes a published edition or error. The tags already have the output at this time.
    #[expect(
        clippy::too_many_lines,
        reason = "One sequence in fixed order; splitting by line count would separate state changes that belong together"
    )]
    pub(crate) fn finish_recording(
        &mut self,
        result: &Result<process_loopback::RecordingSummary, String>,
    ) {
        self.slot.output_target = None;
        let output_path = result
            .as_ref()
            .ok()
            .map(|summary| summary.info.path.clone());
        if self.slot.take.end == take::End::Saving {
            self.slot.take.end = match result {
                Ok(_) => take::End::Saved,
                Err(error) => take::End::Failed(error.clone()),
            };
        }
        let warning = self.slot.conversion_warning.take();
        let report_warning = warning.clone();
        let failed = result.as_ref().err().cloned();
        // A finished task wanders with track and hint into the history once its output is
        // noted (see below).
        let clean = !std::mem::take(&mut self.slot.capture_problem);
        let mut task_entry = match (&result, &self.slot.automatic_recording) {
            (Ok(summary), Some(run)) if clean => Some(
                history_store::Entry::from_summary(summary).map(|mut entry| {
                    let known = self.task_tags.get(&run.track().id);
                    entry.title = Some(run.track().title.clone());
                    entry.track_id = Some(run.track().id.clone());
                    entry.started_unix_seconds = self.slot.run_started_unix_seconds;
                    entry.artist = known.and_then(|tags| tags.artist.clone());
                    entry.album = known.and_then(|tags| tags.album.clone());
                    entry.year = known.and_then(|tags| tags.year.clone());
                    entry.playlist = self.task_playlists.get(&run.track().id).cloned();
                    entry.note.clone_from(&warning);
                    entry
                }),
            ),
            _ => None,
        };
        let archived = task_entry.is_some();
        // The history entry is written first; the texts are built afterwards, once in English
        // for the log.
        let history = match (&result, &warning) {
            (Ok(summary), None) if !archived => Some(
                history_store::Entry::from_summary(summary)
                    .and_then(|entry| history_store::save(&entry)),
            ),
            _ => None,
        };
        if matches!(history, Some(Ok(()))) {
            self.refresh_history();
        }
        let history_error = self.history_error.clone();
        let outcome = || match (&result, &warning) {
            (Ok(summary), Some(warning)) => (
                false,
                trf!(
                    "Ausgabe: {} ({} Frames). {warning}{}",
                    "Output: {} ({} frames). {warning}{}",
                    summary.info.path.display(),
                    summary.frames,
                    if archived {
                        ""
                    } else {
                        tr!(" Kein Verlaufseintrag.", " No history entry.")
                    }
                ),
            ),
            (Err(error), Some(warning)) => (false, format!("{error}. {warning}")),
            (Ok(summary), None) => {
                let saved = trf!(
                    "Gespeichert: {} ({} Frames)",
                    "Saved: {} ({} frames)",
                    summary.info.path.display(),
                    summary.frames
                );
                match &history {
                    None => (true, saved),
                    Some(Ok(())) => match &history_error {
                        Some(error) => (false, format!("{saved}; {error}")),
                        None => (true, saved),
                    },
                    Some(Err(error)) => (
                        false,
                        trf!(
                            "{saved}; Verlauf konnte nicht gespeichert werden: {error}",
                            "{saved}; history could not be saved: {error}"
                        ),
                    ),
                }
            }
            (Err(error), None) => (false, error.clone()),
        };
        let (success, logged) = crate::i18n::in_english(outcome);
        let (_, status) = outcome();
        app_log::info(
            app_log::Area::Output,
            if success {
                format!("Output finished. {logged}")
            } else {
                format!("Output not finished: {logged}")
            },
        );
        let capture_gaps = self.slot.capture_gaps.take();
        let capture_silences = std::mem::take(&mut self.slot.capture_silences);
        let trimmed = self
            .slot
            .pending_report
            .as_ref()
            .and_then(|report| report.trimmed_frames)
            .unwrap_or(0);
        let silence_belongs = std::mem::take(&mut self.slot.silence_belongs);
        if let Some(mut report) = self.slot.pending_report.take() {
            // The report is written in English like the log.
            report.outcome.clone_from(&logged);
            report.output.clone_from(&output_path);
            // An already entered preliminary diagnosis remains.
            if report_warning.is_some() {
                report.warning = report_warning;
            }
            Self::save_report(report);
        }
        if let Some(error) = failed.as_deref() {
            let outcome = gap_log::Outcome::Unrepaired(trf!(
                "Datei nicht gespeichert: {error}",
                "File not saved: {error}"
            ));
            self.gap_log.settle(outcome.clone());
            if let Some(run) = &self.slot.automatic_recording {
                if self.gap_retries.contains_key(&run.track().id) {
                    self.gap_log.settle_first(&run.track().id, outcome);
                }
            }
        }
        self.slot.recording_status = status;
        if self.slot.automatic_recording.is_some() {
            if let Some(output) = output_path {
                let saved = self
                    .slot
                    .automatic_recording
                    .as_ref()
                    .zip(self.task_outputs_path.as_ref())
                    .ok_or_else(|| {
                        tr!(
                            "Aufgabenstatus ist nicht verfügbar",
                            "Task status is not available"
                        )
                        .to_owned()
                    })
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
                        let mut note = self.slot.output_note.take();
                        let mut repeat = false;
                        if let Some(run) = &self.slot.automatic_recording {
                            let id = run.track().id.clone();
                            // A gap in the music gets another attempt, on macOS up to two.
                            // The file of the first one remains; each new one gets its own
                            // name.
                            let mut first = self.gap_retries.remove(&id);
                            if let Some(earlier) = first.take_if(|earlier| {
                                note.is_some() && earlier.takes + 1 < crate::GAP_TAKES
                            }) {
                                self.gap_retries.insert(
                                    id.clone(),
                                    FirstTake {
                                        takes: earlier.takes + 1,
                                        ..earlier
                                    },
                                );
                                repeat = true;
                                self.gap_log.settle(gap_log::Outcome::Repeating);
                            }
                            if first.is_some() {
                                self.gap_log.settle_first(
                                    &id,
                                    match &note {
                                        Some(_) => gap_log::Outcome::Unrepaired(
                                            tr!(
                                                "Auch die Wiederholung hat eine Lücke",
                                                "The repeat has a gap too"
                                            )
                                            .into(),
                                        ),
                                        None if silence_belongs => gap_log::Outcome::PartOfTitle,
                                        None => gap_log::Outcome::Repeated,
                                    },
                                );
                            }
                            match first {
                                Some(first) => match &mut note {
                                    Some(text) => {
                                        *text = trf!(
                                            "{text} Auch die automatische Wiederholung hatte eine Lücke; die erste Aufnahme liegt unter {}.", "{text} The automatic repeat had a gap too; the first recording is at {}.",
                                            first.path.display()
                                        );
                                    }
                                    None => app_log::info(
                                        app_log::Area::Tasks,
                                        format!(
                                            "Output of the repeat without a gap; the first recording with the gap stays at {}.",
                                            first.path.display()
                                        ),
                                    ),
                                },
                                None if note.is_some() && !repeat => {
                                    if let Some(first) = self.task_outputs.get(&id) {
                                        self.gap_retries.insert(
                                            id.clone(),
                                            FirstTake {
                                                path: first.clone(),
                                                takes: 1,
                                                gaps: gaps_in_output(
                                                    capture_gaps.as_deref(),
                                                    trimmed,
                                                ),
                                                silences: gaps_in_output(
                                                    Some(&capture_silences),
                                                    trimmed,
                                                )
                                                .unwrap_or_default(),
                                            },
                                        );
                                        repeat = true;
                                        self.gap_log.settle(gap_log::Outcome::Repeating);
                                    }
                                }
                                None => {}
                            }
                            match note {
                                Some(note) => self.task_output_notes.insert(id, note),
                                None => self.task_output_notes.remove(&id),
                            };
                            self.save_task_output_notes();
                        }
                        if let Some(run) = &self.slot.automatic_recording {
                            let id = run.track().id.clone();
                            self.task_errors.remove(&id);
                            if let Some(entry) = task_entry.take() {
                                self.archive_finished_task(&id, entry);
                            }
                        }
                        if repeat {
                            if let Some(run) = self.slot.automatic_recording.as_mut() {
                                run.repeat_current();
                            }
                        }
                        // The next track will only be determined now, so that tracks that
                        // were recorded during the run can also be added.
                        let next = if self.automatic_session {
                            self.next_unclaimed_task()
                        } else {
                            None
                        };
                        if let (Some(run), Some(track)) =
                            (self.slot.automatic_recording.as_mut(), next)
                        {
                            run.add(track);
                        }
                        let advanced = self
                            .slot
                            .automatic_recording
                            .as_mut()
                            .is_some_and(|run| run.advance(std::time::Instant::now()));
                        if advanced {
                            let status = || {
                                if repeat {
                                    tr!("Lücke in der Aufnahme; der Titel wird einmal neu aufgenommen, die erste Datei bleibt erhalten.", "Gap in the recording; the track is recorded once more, the first file is kept.")
                                } else {
                                    tr!(
                                        "Ausgabe gespeichert; nächster Titel wird vorbereitet.",
                                        "Output saved; preparing next track."
                                    )
                                }
                            };
                            app_log::info(app_log::Area::Tasks, crate::i18n::in_english(status));
                            self.track_status = status().into();
                            if self.slot.playback_state == Some(tracks::PlaybackState::Playing) {
                                if let Err(error) = self.pause_webplayer() {
                                    self.abort_automatic_recording(&error);
                                }
                            }
                        } else {
                            self.slot.automatic_recording = None;
                            // After the last track, the web player plays on his own from the
                            // next of his list (measured on 07-12-2026: “Insomnia (Radio
                            // Edit)” started 67 ms after the end and ran audibly after the
                            // silence switch). Therefore, it is always stopped here; a
                            // paused element remains unchanged.
                            let paused = self.pause_webplayer();
                            let status = || match &paused {
                                Ok(()) => tr!("Aufgaben bearbeitet.", "Tasks done.").to_owned(),
                                Err(error) => {
                                    trf!("Aufgaben bearbeitet. {error}", "Tasks done. {error}")
                                }
                            };
                            app_log::info(app_log::Area::Tasks, crate::i18n::in_english(status));
                            self.track_status = status();
                        }
                    }
                    Err(error) => {
                        self.slot.recording_status = trf!(
                            "{} Aufgabenstatus konnte nicht gespeichert werden: {error}",
                            "{} Task status could not be saved: {error}",
                            self.slot.recording_status
                        );
                        self.abort_automatic_recording(tr!(
                            "Aufgabenstatus konnte nicht gespeichert werden",
                            "Task status could not be saved"
                        ));
                    }
                }
            } else {
                self.abort_automatic_recording(tr!(
                    "Ausgabe konnte nicht erstellt werden",
                    "Output could not be created"
                ));
            }
        }
        if let Some(error) = failed {
            self.warn_recording(&error);
        }
        // If the automatic recording continues, the page remains standing.
        if !success && !self.automatic_active() {
            self.leave_for_settings_after_failure();
        }
        self.gap_log.close(trimmed);
    }

    /// Encode the verified recording as FLAC on a worker thread. Discard the WAV if
    /// verification succeeds, otherwise save it. `frames` limits FLAC output to a half-open
    /// frame range.
    pub(crate) fn start_flac_conversion(
        &mut self,
        ctx: &egui::Context,
        summary: process_loopback::RecordingSummary,
        wav: process_capture::SealedWav,
        frames: Option<std::ops::Range<u32>>,
        repair: Option<gap_repair::Plan>,
    ) -> Result<(), String> {
        app_log::info(
            app_log::Area::Output,
            format!(
                "FLAC conversion: {} → {}",
                wav.temp_path().display(),
                wav.destination().with_extension("flac").display()
            ),
        );
        if let Some(range) = &frames {
            app_log::debug(
                app_log::Area::Output,
                format!(
                    "FLAC frame range: {} to {} (end exclusive)",
                    range.start, range.end
                ),
            );
        }
        let tags = self.recording_tags();
        self.spawn_output(ctx, "flac-conversion", wav, move |wav| {
            repair_and_output(wav, repair.as_ref(), |wav| {
                finish_flac(wav, summary, frames, &tags)
            })
        })?;
        self.slot.recording_status =
            tr!("FLAC-Konvertierung läuft …", "FLAC conversion running …").into();
        Ok(())
    }

    /// On a worker thread, fill gaps according to `repair`, trim the first `skip` frames of
    /// the verified recording and publish it. If trimming fails, publish the original
    /// recording.
    fn start_wav_output(
        &mut self,
        ctx: &egui::Context,
        summary: process_loopback::RecordingSummary,
        wav: process_capture::SealedWav,
        skip: Option<u64>,
        repair: Option<gap_repair::Plan>,
    ) -> Result<(), String> {
        if let Some(skip) = skip {
            app_log::info(
                app_log::Area::Output,
                format!(
                    "Leading silence is removed: {skip} frames from {}",
                    wav.temp_path().display()
                ),
            );
        }
        let tags = self.recording_tags();
        self.spawn_output(ctx, "wav-trim", wav, move |wav| {
            repair_and_output(wav, repair.as_ref(), |wav| {
                finish_wav(wav, summary, skip, &tags)
            })
        })?;
        self.slot.recording_status =
            tr!("Aufnahme wird gespeichert …", "Saving recording …").into();
        Ok(())
    }

    /// Start `job` on a worker thread and return the result through `slot.conversion`.
    /// Transfer the recording only after the thread starts so a failed start can still
    /// publish the untrimmed WAV.
    fn spawn_output(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        wav: process_capture::SealedWav,
        job: impl FnOnce(process_capture::SealedWav) -> Result<OutputDone, String> + Send + 'static,
    ) -> Result<(), String> {
        let (wav_sender, wav_receiver) = std::sync::mpsc::channel();
        let (sender, receiver) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let result = match wav_receiver.recv() {
                    Ok(wav) => job(wav),
                    Err(_) => Err(tr!(
                        "Ausgabe-Arbeiter hat keine Aufnahme erhalten",
                        "Output worker received no recording"
                    )
                    .to_owned()),
                };
                if sender.send(result).is_ok() {
                    repaint.request_repaint();
                }
            });
        let failure = match spawned {
            Ok(_) => match wav_sender.send(wav) {
                Ok(()) => {
                    self.slot.conversion = Some(receiver);
                    return Ok(());
                }
                Err(std::sync::mpsc::SendError(wav)) => (
                    crate::logged!(
                        info,
                        app_log::Area::Output,
                        "Ausgabe-Arbeiter ist beendet",
                        "Output worker has ended"
                    ),
                    wav,
                ),
            },
            Err(error) => (
                crate::logged!(
                    info,
                    app_log::Area::Output,
                    "Ausgabe-Arbeiter konnte nicht gestartet werden: {error}",
                    "Output worker could not be started: {error}"
                ),
                wav,
            ),
        };
        let (error, wav) = failure;
        match wav.publish() {
            Ok(path) => Err(trf!(
                "{error}. WAV-Aufnahme gespeichert: {}",
                "{error}. WAV recording saved: {}",
                path.display()
            )),
            Err(publish) => Err(trf!(
                "{error}. WAV-Aufnahme nicht gespeichert: {publish}",
                "{error}. WAV recording not saved: {publish}"
            )),
        }
    }

    /// Takes over the result of the filling: Filled gaps are no longer a disturbance and are
    /// only in the recording log, otherwise the reason for the note comes in the task row.
    fn note_repair(&mut self, outcome: gap_repair::Outcome) {
        match outcome {
            gap_repair::Outcome::Filled { places, frames } => {
                let text = format!(
                    "Gaps of the repeat filled from the first recording: {places} {}, {frames} frames ({} ms)",
                    if places == 1 { "place" } else { "places" },
                    frames * 1000 / u64::from(process_capture::SAMPLE_RATE)
                );
                app_log::info(app_log::Area::Output, &text);
                let diagnosis = self.slot.conversion_warning.take().unwrap_or_default();
                if let Some(report) = &mut self.slot.pending_report {
                    report.warning = Some(format!("{text}; before filling: {diagnosis}"));
                }
                self.slot.output_note = None;
                self.slot.capture_problem = false;
                self.slot.take.levels.clear_gaps();
                self.gap_log.settle(gap_log::Outcome::Filled);
            }
            gap_repair::Outcome::Refused(reason) | gap_repair::Outcome::Damaged(reason) => {
                let text = crate::logged!(
                    info,
                    app_log::Area::Output,
                    "Lücken nicht aus der ersten Aufnahme gefüllt: {reason}.",
                    "Gaps not filled from the first recording: {reason}."
                );
                self.gap_log.settle(gap_log::Outcome::Unrepaired(reason));
                if let Some(note) = &mut self.slot.output_note {
                    note.push(' ');
                    note.push_str(&text);
                }
                if let Some(problem) = self.slot.conversion_warning.clone() {
                    self.warn_recording(&problem);
                }
            }
        }
    }

    /// Adds a warning from the output; `text` builds it, once in English for the log.
    fn add_conversion_warning<T: Into<String>>(&mut self, text: impl Fn() -> T) {
        app_log::info(
            app_log::Area::Output,
            crate::i18n::in_english(|| text().into()),
        );
        let text: String = text().into();
        let text = text.as_str();
        match &mut self.slot.conversion_warning {
            Some(warning) => {
                warning.push(' ');
                warning.push_str(text);
            }
            None => self.slot.conversion_warning = Some(text.to_owned()),
        }
    }

    /// Abrupt silence, which is considered a mistake. Excluded are places behind the
    /// reported track end, silences of one playback block on macOS
    /// ([`crate::BLOCK_SILENCE`]) and those that already had the first recording in the same
    /// place: They belong to the track. The flag says whether the last rule applied.
    pub(crate) fn unexpected_silences(
        &self,
        mut silences: Vec<process_capture::Gap>,
        trim: Option<u64>,
        report: &recording_report::Report,
    ) -> (Vec<process_capture::Gap>, bool) {
        let end = report.end.and_then(|mark| mark.received_frame);
        silences.retain(|gap| end.is_none_or(|end| gap.start + gap.frames < end));
        let first = self
            .slot
            .automatic_recording
            .as_ref()
            .and_then(|run| self.gap_retries.get(&run.track().id));
        let in_output = |gap: &process_capture::Gap| process_capture::Gap {
            start: gap.start.saturating_sub(trim.unwrap_or(0)),
            frames: gap.frames,
        };
        silences.retain(|gap| {
            let block = crate::BLOCK_SILENCE
                .as_ref()
                .is_some_and(|block| block.contains(&gap.frames));
            if block {
                app_log::info(
                    app_log::Area::Recording,
                    format!(
                        "Abrupt silence of {} frames at frame {} of the output, the length of one playback block on macOS; it counts as part of the track",
                        gap.frames,
                        in_output(gap).start
                    ),
                );
            }
            !block
        });
        let found = silences.len();
        silences.retain(|gap| {
            !first.is_some_and(|first| {
                crate::SILENCE_CAN_BELONG
                    && first
                        .silences
                        .iter()
                        .any(|known| dropouts::same_place(known, &in_output(gap)))
            })
        });
        let belongs = silences.len() < found;
        if belongs {
            app_log::info(
                app_log::Area::Recording,
                format!(
                    "Abrupt silence at the same place in both recordings, so it belongs to the track: {}",
                    found - silences.len()
                ),
            );
        }
        (silences, belongs)
    }

    /// Begins the diagnostic report of a recording with gaps in the music. Without a
    /// complete list `gaps`, the digits reported during the recording count.
    fn open_gap_report(
        &mut self,
        gaps: Option<&[process_capture::Gap]>,
        silences: &[process_capture::Gap],
        trim: Option<u64>,
    ) {
        let take = &self.slot.take;
        let track = self
            .slot
            .automatic_recording
            .as_ref()
            .map(automatic_recording::Run::track);
        let track_id = track.map(|track| track.id.clone());
        self.gap_log.open(gap_log::Report {
            title: track.map_or_else(|| take.title.clone(), |track| track.title.clone()),
            repeat: track_id
                .as_ref()
                .is_some_and(|id| self.gap_retries.contains_key(id)),
            track_id,
            places: in_music(gaps.unwrap_or_else(|| take.levels.gaps()), trim)
                .into_iter()
                .map(|gap| gap_log::Place {
                    gap,
                    found_in_content: silences.contains(&gap),
                })
                .collect(),
            complete: gaps.is_some(),
            trimmed: Some(trim.unwrap_or(0)),
            outcome: gap_log::Outcome::Open,
        });
    }

    /// First frame with signal in the recording; enters it in the log and provides the
    /// number of frames in front of it, if there are any.
    fn leading_silence(
        path: &std::path::Path,
        report: &mut recording_report::Report,
    ) -> Option<u64> {
        match wav_trim::first_signal_frame(path) {
            Ok(Some(frame)) => {
                report.first_signal_frame = Some(frame);
                app_log::debug(
                    app_log::Area::Output,
                    format!("First signal of the recording at frame {frame}"),
                );
                (frame > 0).then_some(frame)
            }
            Ok(None) => {
                app_log::info(
                    app_log::Area::Output,
                    "The recording contains no signal; nothing is removed",
                );
                None
            }
            Err(error) => {
                app_log::info(
                    app_log::Area::Output,
                    format!("First signal not found, nothing is removed: {error}"),
                );
                None
            }
        }
    }

    /// log basis from the track observation, which belongs to the recording with the
    /// beginning `started` (QPC, 100 ns).
    pub(crate) fn capture_report(&self, started: Option<u64>) -> recording_report::Report {
        let mut report = recording_report::Report::default();
        if let Some(run) = &self.slot.automatic_recording {
            report.track_id = Some(run.track().id.clone());
            report.title = Some(run.track().title.clone());
        }
        // The web player often starts the next track before the result of the recording is
        // there (measured on 11-12-2026: 82 ms before). In automatic running, therefore,
        // only the observation of the recorded track counts.
        let observation = [
            &self.slot.track_boundary,
            &self.slot.previous_track_boundary,
        ]
        .into_iter()
        .flatten()
        .find(|observation| {
            started.is_some()
                && observation.capture_started == started
                && report
                    .track_id
                    .as_ref()
                    .is_none_or(|id| *id == observation.track.id)
        });
        let Some(observation) = observation else {
            return report;
        };
        if report.track_id.is_none() {
            report.track_id = Some(observation.track.id.clone());
            report.title = Some(observation.track.title.clone());
        }
        report.duration = Some(observation.duration);
        report.start = Some(recording_report::Mark {
            position: observation.start,
            received_frame: observation.start_received_frame,
        });
        report.end = observation.end.map(|position| recording_report::Mark {
            position,
            received_frame: observation.end_received_frame,
        });
        report.media_origin = observation.media_origin.and_then(|origin| {
            Some(recording_report::MediaOriginFrames {
                earliest: received_frame(started, Some(origin.earliest))?,
                latest: received_frame(started, Some(origin.latest))?,
                samples: origin.samples,
            })
        });
        if observation.interrupted {
            report.interruption = Some(format!(
                "{}{}",
                observation
                    .interruption_reason
                    .map_or_else(|| "no reason".to_owned(), |reason| format!("{reason:?}")),
                observation
                    .interruption_trigger
                    .as_ref()
                    .map(|trigger| format!(", event {}", trigger.event))
                    .unwrap_or_default()
            ));
        }
        report
    }

    /// Saves a recording log in the app’s data folder.
    fn save_report(mut report: recording_report::Report) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
        report.written_utc = now.map_or_else(
            || "unknown".to_owned(),
            |ms| {
                let (year, month, day, hour, minute, second, _) = app_log::utc_parts(ms);
                format!("{day:02}-{month:02}-{year:04} {hour:02}:{minute:02}:{second:02} UTC")
            },
        );
        let name = report
            .output
            .as_deref()
            .and_then(std::path::Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
            .or_else(|| report.title.clone())
            .unwrap_or_else(|| "Recording".to_owned());
        let saved = output_folder::app_data_dir().and_then(|folder| {
            recording_report::save(&folder.join(recording_report::FOLDER), &name, &report)
        });
        match saved {
            Ok(path) => app_log::info(
                app_log::Area::Output,
                format!("Recording report saved: {}", path.display()),
            ),
            Err(error) => app_log::info(
                app_log::Area::Output,
                format!("Recording report not saved: {error}"),
            ),
        }
    }

    /// Reads the pending events of the running capture and the output threads and reacts to
    /// them; called once per frame.
    #[expect(
        clippy::too_many_lines,
        reason = "One sequence in fixed order; splitting by line count would separate state changes that belong together"
    )]
    pub(crate) fn poll_recording(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;

        self.poll_last_take();
        self.follow_take();
        if let Some(recording) = &self.slot.process_recording {
            loop {
                match recording.try_event() {
                    Ok(process_loopback::Event::Started(started)) => {
                        app_log::info(app_log::Area::Recording, "Web player recording running");
                        self.recording_warning = None;
                        app_log::debug(
                            app_log::Area::Recording,
                            format!("Recording start QPC {started} (100 ns)"),
                        );
                        self.slot.process_recording_started = Some(started);
                        self.slot.live_gaps = None;
                        self.slot.take = take::Take::default();
                        if let Some(run) = &mut self.slot.automatic_recording {
                            run.capture_started(std::time::Instant::now());
                        }
                        if !self.slot.recording_stopping {
                            self.slot.recording_status =
                                tr!("Webplayer-Aufnahme läuft.", "Web player recording running.")
                                    .into();
                        }
                    }
                    Ok(process_loopback::Event::Gap(gap)) => {
                        self.slot.take.levels.add_gap(gap);
                        Self::note_live_gap(
                            &mut self.slot.live_gaps,
                            self.slot.automatic_recording.as_ref(),
                            self.slot.track_boundary.as_ref(),
                            gap,
                        );
                    }
                    Ok(process_loopback::Event::Levels(levels)) => {
                        self.slot.take.levels.add(levels, std::time::Instant::now());
                    }
                    Ok(process_loopback::Event::Finished(result)) => {
                        let result = *result;
                        self.slot.live_gaps = None;
                        match &result {
                            Ok(result) => {
                                app_log::info(
                                    app_log::Area::Recording,
                                    format!(
                                        "Web player recording finished and checked: {} frames, still at {}",
                                        result.summary.frames,
                                        result.summary.info.path.display()
                                    ),
                                );
                                if let Some(warning) = &result.warning {
                                    app_log::info(app_log::Area::Recording, warning);
                                }
                            }
                            Err(error) => app_log::info(
                                app_log::Area::Recording,
                                format!("Web player recording failed: {error}"),
                            ),
                        }
                        let interrupted_automatic =
                            self.slot.automatic_recording.as_ref().is_some_and(|run| {
                                run.phase() != automatic_recording::Phase::Stopping
                                    || result.is_err()
                            });
                        self.slot.process_recording = None;
                        // A track whose end is not confirmed is incomplete and will not be
                        // spent.
                        let result = match result {
                            Ok(capture) if interrupted_automatic => {
                                let message = process_loopback::rejected(
                                    || {
                                        tr!("Automatische Aufnahme vor dem bestätigten Titelende beendet", "Automatic recording ended before the confirmed end of the track")
                                    },
                                    capture.wav,
                                );
                                Err(message)
                            }
                            other => other,
                        };
                        if interrupted_automatic {
                            self.abort_automatic_recording(tr!(
                                "Aufnahme wurde vorzeitig beendet",
                                "Recording ended early"
                            ));
                        }
                        let started = self.slot.process_recording_started.take();
                        let result = result.map_err(|error| {
                            trf!(
                                "Webplayer-Aufnahme fehlgeschlagen: {error}",
                                "Web player recording failed: {error}"
                            )
                        });
                        self.finish_process_capture(ctx, result, started);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.abort_automatic_recording(tr!(
                            "Aufnahmearbeiter unerwartet beendet",
                            "Recording worker ended unexpectedly"
                        ));
                        self.slot.take.break_off(tr!(
                            "Aufnahmearbeiter unerwartet beendet",
                            "Recording worker ended unexpectedly"
                        ));
                        self.slot.process_recording = None;
                        self.slot.process_recording_started = None;
                        self.slot.process_diagnostic = false;
                        self.slot.process_aborted = false;
                        let path = self.slot.output_target.take();
                        self.slot.recording_format = None;
                        self.slot.recording_stopping = false;
                        self.slot.recording_status = crate::logged!(info, app_log::Area::Recording, "Webplayer-Aufnahmearbeiter unerwartet beendet; eine Teildatei (.part) kann verbleiben{}.", "Web player recording worker ended unexpectedly; a partial file (.part) may remain{}.",
                            path.as_ref().map(|path| trf!(" neben {}", " next to {}", path.display())).unwrap_or_default());
                        let status = self.slot.recording_status.clone();
                        self.show_recording_failure(&status);
                        break;
                    }
                }
            }
        }
        if let Some(conversion) = &self.slot.conversion {
            match conversion.try_recv() {
                Ok(result) => {
                    self.slot.conversion = None;
                    let result = result.map(|done| {
                        if let Some(report) = &mut self.slot.pending_report {
                            report.trimmed_frames = done.trimmed;
                        }
                        if let Some(note) = &done.note {
                            self.add_conversion_warning(|| note.clone());
                        }
                        if let Some(outcome) = done.repair {
                            self.note_repair(outcome);
                        }
                        done.summary
                    });
                    self.finish_recording(&result);
                }
                Err(TryRecvError::Disconnected) => {
                    self.slot.conversion = None;
                    self.finish_recording(&Err(tr!(
                        "Ausgabe-Arbeiter unerwartet beendet; die Aufnahme wurde verworfen.",
                        "Output worker ended unexpectedly; the recording was discarded."
                    )
                    .into()));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.slot.process_recording.is_some() || self.slot.conversion.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Locks the web player profile and creates the exclusive `WebView2` environment for it.
    /// Returns `true` once the environment is ready; `false` while it is still being created
    /// or after an error, which is stored in `webview_error`.
    pub(crate) fn prepare_recording_environment(&mut self, ctx: &egui::Context) -> bool {
        if self.slot.recording_profile.is_none() {
            match output_folder::app_data_dir()
                .and_then(|base| recording_profile::RecordingProfile::acquire(&base))
            {
                Ok(profile) => {
                    self.slot.recording_profile = Some(profile);
                    app_log::debug(app_log::Area::Webplayer, "Web player profile locked");
                }
                Err(error) => {
                    let message = crate::logged!(
                        info,
                        app_log::Area::Webplayer,
                        "Webplayer-Profil konnte nicht geöffnet werden: {error}",
                        "Web player profile could not be opened: {error}"
                    );
                    self.slot.webview_error = Some(message);
                    return false;
                }
            }
        }
        if self.slot.recording_environment.is_some() {
            return true;
        }
        if self.slot.pending_recording_environment.is_none() {
            let started = std::time::Instant::now();
            let Some(profile) = &self.slot.recording_profile else {
                let message = crate::logged!(
                    info,
                    app_log::Area::Webplayer,
                    "Webplayer-Profil ist nicht verfügbar.",
                    "Web player profile is not available."
                )
                .to_owned();
                self.slot.webview_error = Some(message);
                return false;
            };
            match exclusive_webview::PendingEnvironment::start(profile.path(), ctx.clone(), started)
            {
                Ok(pending) => {
                    self.slot.pending_recording_environment = Some((pending, started));
                    app_log::debug(app_log::Area::Webplayer, exclusive_webview::REQUESTED);
                }
                Err(error) => {
                    let message = crate::logged!(
                        info,
                        app_log::Area::Webplayer,
                        "Webplayer-Profil konnte nicht geöffnet werden: {error}",
                        "Web player profile could not be opened: {error}"
                    );
                    self.slot.webview_error = Some(message);
                    ctx.request_repaint();
                    return false;
                }
            }
        }
        let Some((pending, started)) = &self.slot.pending_recording_environment else {
            return false;
        };
        match pending.poll(started.elapsed()) {
            Ok(Some(environment)) => {
                self.slot.pending_recording_environment = None;
                self.slot.recording_environment = Some(environment);
                app_log::debug(app_log::Area::Webplayer, exclusive_webview::READY);
                true
            }
            Ok(None) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                false
            }
            Err(error) => {
                self.slot.pending_recording_environment = None;
                let message = crate::logged!(
                    info,
                    app_log::Area::Webplayer,
                    "Webplayer-Profil konnte nicht geöffnet werden: {error}",
                    "Web player profile could not be opened: {error}"
                );
                self.slot.webview_error = Some(message);
                ctx.request_repaint();
                false
            }
        }
    }
}

/// Keeps an aborted recording as a WAV file with the word "cancelled" in its name, for
/// checking only: it gets no tags and no history entry. See [`crate::KEEP_CANCELLED_NEAR_END`].
fn keep_cancelled(mut wav: process_capture::SealedWav) -> String {
    let destination = wav.destination();
    let stem = destination
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = format!("{stem} {}.wav", tr!("(abgebrochen)", "(cancelled)"));
    let target = destination.with_file_name(name);
    wav.retarget(target);
    match wav.publish() {
        Ok(path) => crate::logged!(
            info,
            app_log::Area::Recording,
            "Aufnahme kurz vor dem Titelende abgebrochen; zur Prüfung behalten, ohne Verlaufseintrag: {}",
            "Recording cancelled just before the end of the track; kept for checking, without a history entry: {}",
            path.display()
        ),
        Err(error) => crate::logged!(
            info,
            app_log::Area::Recording,
            "Aufnahme kurz vor dem Titelende abgebrochen; sie konnte nicht behalten werden: {error}",
            "Recording cancelled just before the end of the track; it could not be kept: {error}"
        ),
    }
}
