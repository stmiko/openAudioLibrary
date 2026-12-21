//! Recording card, last take and gap diagnostics shown during and after a recording.

#![forbid(unsafe_code)]

use crate::{
    about_text, app_log, clock, decode_cover, gap_log, history_covers, level_view, live_gap_text,
    numeric, paint_cover, process_capture, rec_led_lit, settings_hint, take, task_store, tr,
    track_about, track_progress, tracks, trf, AudioLibraryApp, RecordingCard, TakeCover, ALERT_RED,
    GAP_COLOR, MUTED, RECORDING_DOT, REC_BLINK_HALF, SURFACE, TASK_DONE,
};
use eframe::egui;

impl AudioLibraryApp {
    /// Recording section of the settings: web player recording, diagnostic recording and
    /// their status.
    pub(crate) fn render_recording(&mut self, ui: &mut egui::Ui) {
        self.render_audio_output_warning(ui);
        settings_hint(
            ui,
            tr!("Aufgenommen wird der Browserprozess des Webplayers. Andere Medien im selben Profil können mit aufgenommen werden. Titelstart und -ende müssen manuell gesteuert werden.", "The web player's browser process is recorded. Other media in the same profile may be recorded too. Track start and end must be controlled manually."),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            self.render_webplayer_recording_button(ui);
            if self.slot.process_recording.is_none()
                && ui
                    .add_enabled(
                        self.webplayer_recording_can_start(),
                        egui::Button::new(tr!(
                            "Diagnoseaufnahme starten",
                            "Start diagnostic recording"
                        )),
                    )
                    .on_hover_text(tr!(
                        "WAV zur Diagnose behalten; keine FLAC und kein Verlauf.",
                        "Keep WAV for diagnosis; no FLAC and no history."
                    ))
                    .clicked()
            {
                self.start_process_recording(true);
            }
        });
        if !self.slot.recording_status.is_empty() {
            ui.label(&self.slot.recording_status);
        }
    }

    /// Gaps in the ongoing recording from the track position; their positions are only known
    /// exactly in the finished file.
    fn running_gaps(&self, outcome: gap_log::Outcome) -> Option<gap_log::Report> {
        let take = &self.slot.take;
        let frames = |seconds: f64| {
            numeric::saturating_u64((seconds * f64::from(process_capture::SAMPLE_RATE)).round())
        };
        let places: Vec<_> = take
            .levels
            .gap_marks(take.base.as_ref()?)
            .into_iter()
            .map(|(from, to)| gap_log::Place {
                gap: process_capture::Gap {
                    start: frames(from),
                    frames: frames(to - from),
                },
                found_in_content: false,
            })
            .collect();
        (!places.is_empty()).then(|| gap_log::Report {
            track_id: take.track_id.clone(),
            title: take.title.clone(),
            repeat: take
                .track_id
                .as_ref()
                .is_some_and(|id| self.gap_retries.contains_key(id)),
            places,
            complete: true,
            trimmed: None,
            outcome,
        })
    }

    /// Holds the gaps of a failed or aborted recording.
    pub(crate) fn log_lost_gaps(&mut self, reason: &str) {
        let outcome = gap_log::Outcome::Unrepaired(reason.to_owned());
        if let Some(report) = self.running_gaps(outcome) {
            self.gap_log.add(report);
        }
    }

    /// What the web player is reporting. Track IDs, frames and timestamps are only in the
    /// reference text.
    pub(crate) fn render_player_diagnostics(&self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Webplayer").strong());
        let state = self.slot.playback_state.map_or(
            tr!("Noch keine Meldung", "No report yet"),
            tracks::PlaybackState::description,
        );
        ui.label(egui::RichText::new(trf!("Zustand: {state}", "State: {state}")).color(MUTED));
        let observed = self.slot.track_boundary.as_ref();
        if let Some(track) = &self.slot.current_track {
            // Otherwise, the line below already calls the same track.
            if observed.is_none_or(|observation| observation.track.id != track.id) {
                ui.label(
                    egui::RichText::new(trf!(
                        "Titel im Webplayer: „{}“ · Anfang noch nicht erkannt",
                        "Track in the web player: “{}” · start not recognised yet",
                        track.title
                    ))
                    .color(MUTED),
                )
                .on_hover_text(trf!("Titel-ID: {}", "Track ID: {}", track.id));
            }
        }
        for (label, open_end, observation) in [
            (
                tr!("Beobachteter Titel", "Observed track"),
                tr!("Ende noch nicht erreicht", "End not reached yet"),
                observed,
            ),
            (
                tr!("Vorheriger Titel", "Previous track"),
                tr!("Ende nicht erkannt", "End not recognised"),
                self.slot.previous_track_boundary.as_ref(),
            ),
        ] {
            if let Some(observation) = observation {
                ui.label(
                    egui::RichText::new(format!("{label}: {}", observation.summary(open_end)))
                        .color(MUTED),
                )
                .on_hover_text(observation.technical_details());
            }
        }
        ui.add_space(6.0);
    }

    /// Gaps of this session with location, length and result, the latest recording first.
    pub(crate) fn render_gap_diagnostics(&self, ui: &mut egui::Ui) {
        let running = (self.slot.take_is_live() && self.slot.take.end == take::End::Recording)
            .then(|| self.running_gaps(gap_log::Outcome::Open))
            .flatten();
        ui.label(
            egui::RichText::new(tr!(
                "Lücken in den Aufnahmen dieser Sitzung",
                "Gaps in this session's recordings"
            ))
            .strong(),
        );
        let reports: Vec<_> = running.iter().chain(self.gap_log.newest_first()).collect();
        if reports.is_empty() {
            ui.label(
                egui::RichText::new(tr!(
                    "Keine Lücke in der Musik erkannt.",
                    "No gap in the music detected."
                ))
                .color(MUTED),
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("gap_diagnostics")
                .max_height(220.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    for report in reports {
                        ui.horizontal_wrapped(|ui| {
                            let kind = if report.repeat {
                                tr!(" (Wiederholung)", " (repeat)")
                            } else {
                                ""
                            };
                            ui.label(
                                egui::RichText::new(format!("{}{kind}", report.title)).strong(),
                            );
                            let color = match &report.outcome {
                                outcome if outcome.fixed() => TASK_DONE,
                                gap_log::Outcome::Unrepaired(_) => level_view::FAULT,
                                _ => GAP_COLOR,
                            };
                            ui.label(egui::RichText::new(report.outcome.text()).color(color));
                        });
                        for line in report.lines() {
                            ui.label(egui::RichText::new(format!("    {line}")).color(MUTED));
                        }
                    }
                });
        }
        ui.add_space(6.0);
    }

    /// Applies track, location and position of the ongoing recording to the signal level
    /// display. In the automatic run, everything stops after the reported track end.
    pub(crate) fn follow_take(&mut self) {
        if !self.slot.take_is_live() || self.slot.take.end != take::End::Recording {
            return;
        }
        if let Some(run) = &self.slot.automatic_recording {
            let track = run.track();
            self.slot.take.track_id = Some(track.id.clone());
            self.slot.take.title.clone_from(&track.title);
        }
        let ended = self
            .slot
            .take
            .base
            .is_some_and(|base| base.end_frame.is_some());
        let update = self
            .slot
            .observed_take()
            .filter(|_| !ended || self.slot.take.track_id.is_none())
            .map(|observation| {
                (
                    observation.track.clone(),
                    observation
                        .start_received_frame
                        .map(|start_frame| level_view::Timebase {
                            start_frame,
                            start_seconds: observation.start,
                            end_frame: observation.end_received_frame,
                        }),
                    track_progress(observation, self.slot.media_progress.as_ref()),
                )
            });
        let id = update
            .as_ref()
            .map(|(track, ..)| track.id.clone())
            .or_else(|| self.slot.take.track_id.clone());
        let about = id.and_then(|id| {
            track_about(self.task_tags.get(&id)).or_else(|| self.task_group(&id).map(str::to_owned))
        });
        let take = &mut self.slot.take;
        take.about = about;
        if let Some((track, base, progress)) = update {
            take.title = track.title;
            take.base = base;
            if let Some((position, duration)) = progress {
                take.position = position;
                take.duration = duration;
            }
        }
    }

    /// Read the last recorded audio in the background so that the signal level indicator
    /// shows something after the start.
    pub(crate) fn load_last_take(&mut self, ctx: &egui::Context) {
        let finished = self.history.iter().map(|entry| take::Candidate {
            path: entry.path.clone(),
            track_id: entry.track_id.clone(),
            title: entry.title.clone(),
            about: about_text(
                entry.artist.as_deref(),
                entry.album.as_deref(),
                entry.year.as_deref(),
            ),
            completed: Some(entry.completed_unix_seconds),
        });
        // Recordings with gaps are not in the history, but as an output of their task.
        let unfinished = self.task_outputs.iter().map(|(id, path)| take::Candidate {
            path: path.clone(),
            track_id: Some(id.clone()),
            title: self
                .tasks
                .iter()
                .find(|track| track.id == *id)
                .map(|track| track.title.clone()),
            about: track_about(self.task_tags.get(id)),
            completed: None,
        });
        let candidates: Vec<_> = finished.chain(unfinished).collect();
        if candidates.is_empty() {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("last-take".into())
            .spawn(move || {
                if sender.send(take::load_newest(candidates)).is_ok() {
                    repaint.request_repaint();
                }
            });
        match spawned {
            Ok(_) => self.last_take = Some(receiver),
            Err(error) => app_log::info(
                app_log::Area::Recording,
                format!("Last recording for the level display not read: {error}"),
            ),
        }
    }

    /// Shows the read last recording if no new one has begun in the meantime.
    pub(crate) fn poll_last_take(&mut self) {
        use std::sync::mpsc::TryRecvError;

        let result = match self
            .last_take
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv)
        {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(result)) => result,
            Some(Err(TryRecvError::Disconnected)) => Err(tr!(
                "Lesethread unerwartet beendet",
                "Reading thread ended unexpectedly"
            )
            .into()),
        };
        self.last_take = None;
        match result {
            Ok(Some(take)) if self.slot.take.title.is_empty() && !self.slot.take_is_live() => {
                self.slot.take = take;
                let outcome = gap_log::Outcome::Unrepaired(
                    tr!(
                        "Die zuletzt gespeicherte Datei enthält die Stille",
                        "The last saved file contains the silence"
                    )
                    .into(),
                );
                if let Some(mut report) = self.running_gaps(outcome) {
                    report.trimmed = Some(0);
                    for place in &mut report.places {
                        place.found_in_content = true;
                    }
                    self.gap_log.add(report);
                }
            }
            Ok(_) => {}
            Err(error) => app_log::info(
                app_log::Area::Recording,
                format!("Last recording for the level display not read: {error}"),
            ),
        }
    }

    /// Find the cover to the track of the signal level indicator. A found image remains,
    /// even if the task is removed after saving together with the image file.
    pub(crate) fn update_take_cover(&mut self, ctx: &egui::Context) {
        const RETRY: std::time::Duration = std::time::Duration::from_secs(1);

        let take = &self.slot.take;
        let key = take.track_id.as_ref().unwrap_or(&take.title);
        if *key != self.take_cover.key {
            self.take_cover = TakeCover {
                key: key.clone(),
                ..TakeCover::default()
            };
        }
        let now = std::time::Instant::now();
        if key.is_empty()
            || self.take_cover.texture.is_some()
            || self.take_cover.next_check.is_some_and(|next| now < next)
        {
            return;
        }
        self.take_cover.next_check = Some(now + RETRY);
        let stored = || {
            let folder = self.task_covers_dir.as_deref()?;
            task_store::load_cover(folder, take.track_id.as_deref()?).ok()?
        };
        // An unreadable picture was already reported at reception.
        let image = take
            .cover
            .clone()
            .or_else(stored)
            .and_then(|bytes| decode_cover(&bytes).ok())
            .and_then(|image| history_covers::shrink(image, 256));
        if let Some(image) = image {
            self.take_cover.texture =
                Some(ctx.load_texture("take-cover", image, egui::TextureOptions::LINEAR));
        }
    }

    /// Data of the card with the signal level indicator: the ongoing recording, otherwise
    /// the last one ended.
    pub(crate) fn recording_card(&self) -> RecordingCard<'_> {
        let take = &self.slot.take;
        let live = self.slot.take_is_live();
        let empty = !live && take.title.is_empty();
        let placed = take.base.is_some() && take.duration > 0.0;
        let gaps = take.gaps();
        let (status, status_color, hint) = match &take.end {
            _ if empty => (String::new(), MUTED, None),
            take::End::Cancelled => (tr!("abgebrochen", "cancelled").to_owned(), MUTED, None),
            take::End::Failed(reason) => (
                tr!("Fehler", "Error").to_owned(),
                level_view::FAULT,
                Some(reason.clone()),
            ),
            running_or_saved => {
                let status = match running_or_saved {
                    take::End::Recording if placed => {
                        format!("{:.0} %", take.position / take.duration * 100.0)
                    }
                    take::End::Recording => {
                        tr!("Warte auf den Titelstart", "Waiting for the track start").to_owned()
                    }
                    take::End::Saved => tr!("gespeichert", "saved").to_owned(),
                    _ => tr!("wird gespeichert", "saving").to_owned(),
                };
                let repeat = take
                    .track_id
                    .as_ref()
                    .is_some_and(|id| self.gap_retries.contains_key(id));
                let live_gaps = self
                    .slot
                    .live_gaps
                    .as_ref()
                    .map(|gaps| live_gap_text(gaps, repeat));
                if gaps > 0 || live_gaps.is_some() {
                    let hint = live_gaps.unwrap_or_else(|| {
                        trf!(
                            "{gaps} {} in der Musik, in der Anzeige rot markiert.",
                            "{gaps} {} in the music, marked red in the display.",
                            if gaps == 1 {
                                tr!("Lücke", "gap")
                            } else {
                                tr!("Lücken", "gaps")
                            }
                        )
                    });
                    (
                        trf!("{status} · Lücke", "{status} · gap"),
                        level_view::FAULT,
                        Some(hint),
                    )
                } else {
                    (status, TASK_DONE, None)
                }
            }
        };
        RecordingCard {
            cover: self.take_cover.texture.as_ref(),
            title: if take.title.is_empty() && live {
                tr!("Webplayer-Aufnahme", "Web player recording")
            } else {
                &take.title
            },
            about: take.about.as_deref(),
            time: placed.then(|| {
                if live {
                    format!("{} / {}", clock(take.position), clock(take.duration))
                } else {
                    clock(take.duration)
                }
            }),
            status,
            status_color,
            hint,
            levels: &take.levels,
            view: level_view::View {
                base: take.base,
                hint: if live {
                    tr!("Warte auf den Titelstart", "Waiting for the track start")
                } else if !empty {
                    tr!("Kein Titelstart erkannt", "No track start detected")
                } else if self.last_take.is_some() {
                    tr!("Letzte Aufnahme wird gelesen …", "Reading last recording …")
                } else {
                    tr!("Noch keine Aufnahme", "No recording yet")
                },
                position: take.position,
                duration: take.duration,
                broken_at: take.broken_at,
                live,
            },
        }
    }

    /// Map above the task table: track, time, status and the large signal level indicator.
    pub(crate) fn render_recording_card(ui: &mut egui::Ui, card: &RecordingCard<'_>) {
        egui::Frame::default()
            .fill(SURFACE)
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(48, 57, 70)))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    if card.view.live {
                        // Red dot that pulsates slowly, like a recording lamp.
                        let (dot, _) =
                            ui.allocate_exact_size(egui::vec2(12.0, 20.0), egui::Sense::hover());
                        let pulse = numeric::f32_from_f64(
                            (ui.input(|input| input.time) * std::f64::consts::PI).sin(),
                        );
                        ui.painter().circle_filled(
                            dot.center(),
                            5.0,
                            RECORDING_DOT.gamma_multiply(0.7 + 0.3 * pulse),
                        );
                    }
                    let (label, color) = if card.view.live {
                        (crate::tr!("AUFNAHME", "RECORDING"), RECORDING_DOT)
                    } else {
                        (crate::tr!("ZULETZT AUFGENOMMEN", "LAST RECORDED"), MUTED)
                    };
                    ui.label(egui::RichText::new(label).size(11.0).strong().color(color));
                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let status = ui.label(
                            egui::RichText::new(&card.status)
                                .strong()
                                .color(card.status_color),
                        );
                        if let Some(hint) = &card.hint {
                            status.on_hover_text(hint);
                        }
                        if let Some(time) = &card.time {
                            ui.label(egui::RichText::new(time).monospace().size(14.0));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let title = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(card.title).size(17.0).strong(),
                                )
                                .truncate(),
                            );
                            title.on_hover_text(card.title);
                            if let Some(about) = card.about {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(about).color(MUTED))
                                        .truncate(),
                                );
                            }
                        });
                    });
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let side = egui::vec2(level_view::HEIGHT, level_view::HEIGHT);
                    let (rect, _) = ui.allocate_exact_size(side, egui::Sense::hover());
                    paint_cover(ui, rect, card.cover);
                    level_view::show(ui, card.levels, &card.view, std::time::Instant::now());
                });
            });
        ui.add_space(6.0);
    }

    /// Red luminaire with “REC” as an indication of an ongoing recording. It blinks quietly
    /// in two-second time; in the dark half it remains faintly visible so that the header
    /// does not jump.
    pub(crate) fn render_rec_led(ui: &mut egui::Ui) -> egui::Response {
        let time = ui.input(|input| input.time);
        let color = if rec_led_lit(time) {
            ALERT_RED
        } else {
            ALERT_RED.gamma_multiply(0.25)
        };
        // Redraw as soon as the half changes.
        let to_next_half = REC_BLINK_HALF - time.rem_euclid(REC_BLINK_HALF);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(to_next_half));
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 6.0, color);
            ui.label(egui::RichText::new("REC").strong().color(color));
        })
        .response
        .on_hover_text(tr!("Aufnahme läuft", "Recording"))
    }

    /// Button that starts or stops the web player recording.
    pub(crate) fn render_webplayer_recording_button(
        &mut self,
        ui: &mut egui::Ui,
    ) -> egui::Response {
        let recording = self.slot.process_recording.is_some();
        let response = ui
            .add_enabled(
                if recording {
                    !self.slot.recording_stopping
                } else {
                    self.webplayer_recording_can_start()
                },
                egui::Button::new(if recording {
                    tr!("Webplayer-Aufnahme stoppen", "Stop web player recording")
                } else {
                    tr!("Webplayer-Aufnahme starten", "Start web player recording")
                }),
            )
            .on_hover_text(
                tr!("Aufnahme starten, Titel abspielen und selbst stoppen. Benötigt den Webplayer und einen Ausgabeordner; alle Medien dieses Profils werden mitgeschnitten.", "Start recording, play a track and stop yourself. Needs the web player and an output folder; all media of this profile are captured."),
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
}
