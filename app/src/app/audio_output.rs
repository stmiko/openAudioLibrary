//! Muting the default output device and watching for output device changes.

#![forbid(unsafe_code)]

use crate::{
    app_log, may_unmute, no_audio_output, output_mute, tr, tracks, trf, AudioLibraryApp,
    AUDIO_OUTPUT_CHECK, UNMUTE_HOLD,
};
use eframe::egui;

impl AudioLibraryApp {
    /// Whether the output device should be muted right now: during a recording, unless
    /// listening is currently effective (`listening_now`).
    pub(crate) fn mute_wanted(&self) -> bool {
        (self.slot.automatic_recording.is_some() || self.slot.process_recording.is_some())
            && !self.listening_now()
    }

    /// Mutes the output device as long as a recording or automatic recording is running, and
    /// then restores the previous state. If the mute does not succeed or changes the
    /// standard device, the automatic recording ends, so that nothing continues to run
    /// audibly.
    pub(crate) fn update_output_mute(&mut self, ctx: &egui::Context) {
        let wanted = self.mute_wanted();
        if wanted {
            self.unmute_hold = None;
        }
        if wanted
            && self.output_mute.is_none()
            && self.record_without_output
            && self.audio_output_error.is_some()
        {
            self.watch_for_new_output_device();
            return;
        }
        if !wanted {
            self.output_mute_failed = false;
            // When listening immediately loud; otherwise only when the web player is
            // standing.
            if self.output_mute.is_some() && !self.listening_now() {
                let now = std::time::Instant::now();
                let was_holding = self.unmute_hold.is_some();
                if !may_unmute(self.slot.playback_state, &mut self.unmute_hold, now) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                if was_holding && self.slot.playback_state != Some(tracks::PlaybackState::Paused) {
                    app_log::info(
                        app_log::Area::Recording,
                        format!(
                            "Web player did not report \"paused\" after {} s; unmuting anyway",
                            UNMUTE_HOLD.as_secs()
                        ),
                    );
                }
            }
            if let Some(muted) = self.output_mute.take() {
                match muted.release() {
                    Ok(()) => app_log::info(
                        app_log::Area::Recording,
                        "Output device set back to its previous state after the recording",
                    ),
                    Err(error) => {
                        self.track_status = crate::logged!(info, app_log::Area::Recording, "Stummschaltung des Ausgabegeräts nicht aufgehoben: {error}. Die App versucht es beim nächsten Start erneut.", "Output device not unmuted: {error}. The app tries again at the next start.");
                    }
                }
            }
            return;
        }
        if let Some(muted) = &self.output_mute {
            let due = self
                .output_mute_checked
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2));
            if !due {
                return;
            }
            self.output_mute_checked = Some(std::time::Instant::now());
            let changed = match output_mute::current_device() {
                Ok(device) => device != muted.device(),
                Err(error) => {
                    app_log::debug(app_log::Area::Recording, error);
                    false
                }
            };
            if changed {
                self.abort_all_automatic(tr!(
                    "Das Standard-Ausgabegerät hat gewechselt; die Wiedergabe wäre hörbar",
                    "The default output device changed; playback would be audible"
                ));
            }
            return;
        }
        if self.output_mute_failed {
            return;
        }
        let result = output_mute::state_file()
            .map_err(|error| error.to_string())
            .and_then(|file| output_mute::engage(&file));
        match result {
            Ok(muted) => {
                app_log::info(
                    app_log::Area::Recording,
                    "Output device muted for the recording",
                );
                self.output_mute = Some(muted);
                self.output_mute_checked = Some(std::time::Instant::now());
            }
            Err(error) => {
                self.output_mute_failed = true;
                let reason = trf!(
                    "Ausgabegerät nicht stummgeschaltet ({error})",
                    "Output device not muted ({error})"
                );
                self.abort_all_automatic(&reason);
                self.track_status = crate::logged!(info, app_log::Area::Recording, "Automatische Aufnahme abgebrochen: {reason}. Eine von Hand gestartete Aufnahme ist hörbar.", "Automatic recording cancelled: {reason}. A recording started by hand is audible.");
            }
        }
    }

    /// Check all `AUDIO_OUTPUT_CHECK` to see if Windows reports a default output device as
    /// long as nothing is recorded. During a recording, `update_output_mute` watches over
    /// the device.
    pub(crate) fn update_audio_output(&mut self) {
        if self.slot.process_recording.is_some()
            || self.audio_output_checked.elapsed() < AUDIO_OUTPUT_CHECK
        {
            return;
        }
        self.audio_output_checked = std::time::Instant::now();
        let error = output_mute::output_device_present().err();
        if error == self.audio_output_error {
            return;
        }
        match &error {
            Some(reason) => app_log::info(
                app_log::Area::Recording,
                format!("{} ({reason})", crate::i18n::in_english(no_audio_output)),
            ),
            None => app_log::info(
                app_log::Area::Recording,
                "Audio output device present; recordings are possible again",
            ),
        }
        self.audio_output_error = error;
    }

    /// `true` if the missing output device prevents recording. Recording is nevertheless
    /// permitted with the diagnostic switch.
    pub(crate) fn audio_output_blocks(&self) -> bool {
        self.audio_output_error.is_some() && !self.record_without_output
    }

    /// Diagnosis without an output device: There is nothing to mute. If a device appears
    /// during the recording, the playback would be audible; then the automatic recording
    /// ends as if it were a device change.
    fn watch_for_new_output_device(&mut self) {
        let due = self
            .output_mute_checked
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2));
        if !due {
            return;
        }
        self.output_mute_checked = Some(std::time::Instant::now());
        if output_mute::output_device_present().is_ok() {
            self.audio_output_error = None;
            app_log::info(
                app_log::Area::Recording,
                "An output device appeared during the diagnostic recording",
            );
            self.abort_all_automatic(tr!(
                "Ein Ausgabegerät ist erschienen; die Wiedergabe wäre hörbar",
                "An output device appeared; playback would be audible"
            ));
        }
    }

    /// Red note, as long as there is no output device, with the diagnostic switch for a
    /// recording without device.
    pub(crate) fn render_audio_output_warning(&mut self, ui: &mut egui::Ui) {
        let Some(error) = &self.audio_output_error else {
            return;
        };
        let text = if self.record_without_output {
            tr!("Kein Audio-Ausgabegerät vorhanden – Diagnose: Aufnahme ohne Stummschaltung erlaubt.", "No audio output device – diagnosis: recording without muting allowed.")
        } else {
            no_audio_output()
        };
        ui.label(egui::RichText::new(text).color(egui::Color32::LIGHT_RED))
            .on_hover_text(error.as_str());
        let mut wanted = self.record_without_output;
        let idle = self.slot.process_recording.is_none() && !self.automatic_active();
        let changed = ui
            .add_enabled(
                idle,
                egui::Checkbox::new(
                    &mut wanted,
                    tr!(
                        "Diagnose: ohne Ausgabegerät aufnehmen",
                        "Diagnosis: record without output device"
                    ),
                ),
            )
            .on_hover_text(tr!(
                "Ungeprüft: Ob Windows ohne Ausgabegerät Ton aus dem Webplayer liefert, \
                 ist nicht gemessen. Die Aufnahme läuft ohne Stummschaltung; enthält sie \
                 nur Stille, steht das im Protokoll. Gilt nur bis zum Beenden der App.",
                "Unverified: whether Windows delivers sound from the web player without an \
                 output device has not been measured. The recording runs without muting; if \
                 it contains only silence, the log says so. Applies only until the app is closed."
            ))
            .changed();
        if changed {
            self.record_without_output = wanted;
            app_log::info(
                app_log::Area::Recording,
                format!(
                    "Diagnosis \"record without output device\": {}",
                    if wanted { "on" } else { "off" }
                ),
            );
        }
    }
}
