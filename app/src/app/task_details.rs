//! Durations, playlists, tags and covers of queued tracks and their storage.

#![forbid(unsafe_code)]

use crate::{
    app_log, audio_tags, details_view, task_store, track_about, tracks, webview_bounds,
    AudioLibraryApp, TakeCover,
};
use eframe::egui;

impl AudioLibraryApp {
    /// Stores track lengths in seconds for queued tracks; values that are not finite, not
    /// positive, a day or longer, or within 0.5 s of the known value are left out.
    pub(crate) fn remember_durations(
        &mut self,
        durations: impl IntoIterator<Item = (String, f64)>,
    ) {
        let mut changed = false;
        for (id, seconds) in durations {
            let usable = seconds.is_finite() && seconds > 0.0 && seconds < 86_400.0;
            if !usable || !self.tasks.iter().any(|track| track.id == id) {
                continue;
            }
            let known = self
                .task_durations
                .get(&id)
                .is_some_and(|value| (value - seconds).abs() < 0.5);
            if !known {
                self.task_durations.insert(id, seconds);
                changed = true;
            }
        }
        self.save_task_durations(changed);
    }

    /// Remember `playlist` for the queued Track `ids`.
    pub(crate) fn remember_playlist(
        &mut self,
        ids: impl IntoIterator<Item = String>,
        playlist: &tracks::Playlist,
    ) {
        let Some(name) = playlist.folder_name() else {
            app_log::info(
                app_log::Area::Tasks,
                "Playlist without a usable name; the tracks get no playlist folder",
            );
            return;
        };
        let mut changed = Vec::new();
        for id in ids {
            if !self.tasks.iter().any(|track| track.id == id) {
                continue;
            }
            if self.task_playlists.get(&id) != Some(&name) {
                self.task_playlists.insert(id.clone(), name.clone());
                changed.push(id);
            }
        }
        if changed.is_empty() {
            return;
        }
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Playlist “{name}” (name from: {}) remembered for {} tracks",
                if playlist.name.is_some() {
                    playlist.source.as_deref().unwrap_or("page")
                } else {
                    "playlist ID, no name found"
                },
                changed.len()
            ),
        );
        self.save_task_playlists(true);
    }

    /// Takes over artist, album and year for task `id`; true if something has changed. It is
    /// only saved by the caller.
    pub(crate) fn store_tags(&mut self, id: &str, details: &tracks::TrackDetails) -> bool {
        // What this way does not call is preserved by an earlier one.
        let known = self.task_tags.get(id).cloned().unwrap_or_default();
        let tags = task_store::TrackTags {
            artist: details.artist.clone().or(known.artist),
            album: details.album.clone().or(known.album),
            year: details.year.clone().or(known.year),
        };
        if tags == task_store::TrackTags::default() || self.task_tags.get(id) == Some(&tags) {
            return false;
        }
        self.task_tags.insert(id.to_owned(), tags);
        true
    }

    /// Like [`Self::store_tags`] and stores the same.
    pub(crate) fn remember_tags(&mut self, id: &str, details: &tracks::TrackDetails) {
        let changed = self.store_tags(id, details);
        self.save_task_tags(changed);
    }

    /// Saves a cover image for the `id` task if it does not yet have one or only a smaller
    /// one: The image from the track line is too coarse for the audio file. `source`
    /// indicates the origin in the log.
    pub(crate) fn remember_cover(&mut self, id: &str, jpeg: &[u8], source: &str) {
        let Some(folder) = self.task_covers_dir.clone() else {
            return;
        };
        let width = |bytes: &[u8]| audio_tags::jpeg_size(bytes).map_or(0, |(width, _)| width);
        let new_width = width(jpeg);
        if let Ok(Some(stored)) = task_store::load_cover(&folder, id) {
            if width(&stored) >= new_width {
                return;
            }
        }
        match task_store::save_cover(&folder, id, jpeg) {
            Ok(()) => {
                if let Ok(file) = task_store::cover_file(&folder, id) {
                    self.history_covers.refresh(&file);
                }
                // The map may show the smaller picture.
                if self.take_cover.key == id {
                    self.take_cover = TakeCover::default();
                }
                app_log::info(
                    app_log::Area::Tasks,
                    format!(
                        "Cover image for {id} saved (source: {source}, {new_width} pixels wide)"
                    ),
                );
            }
            Err(error) => app_log::info(
                app_log::Area::Tasks,
                format!("Cover image for {id} not saved: {error}"),
            ),
        }
    }

    /// Adds missing information about the running track from the media metadata of the web
    /// player, no matter how the track came into the list. It is only taken over if web
    /// player bar (ID) and metadata (track text) show exactly the track of the run; existing
    /// information remains.
    pub(crate) fn fill_tags_from_player(&mut self) {
        let Some(track) = self
            .slot
            .automatic_recording
            .as_ref()
            .map(|run| run.track().clone())
        else {
            return;
        };
        let same_id = self
            .slot
            .current_track
            .as_ref()
            .is_some_and(|current| current.id == track.id);
        if !same_id || self.slot.playing_title.as_deref() != Some(track.title.as_str()) {
            return;
        }
        // The image is checked and stored only once.
        if self
            .slot
            .playing_cover
            .as_ref()
            .is_some_and(|(title, _)| *title == track.title)
        {
            if let Some((_, bytes)) = self.slot.playing_cover.take() {
                self.remember_cover(&track.id, &bytes, "web player");
            }
        }
        let known = self.task_tags.get(&track.id).cloned().unwrap_or_default();
        let tags = task_store::TrackTags {
            artist: known
                .artist
                .clone()
                .or_else(|| self.slot.playing_artist.clone()),
            album: known
                .album
                .clone()
                .or_else(|| self.slot.playing_album.clone()),
            year: known.year.clone(),
        };
        if tags == known {
            return;
        }
        app_log::info(
            app_log::Area::Tasks,
            format!(
                "Details of “{}” added from the web player: {}",
                track.title,
                track_about(Some(&tags)).unwrap_or_default()
            ),
        );
        self.task_tags.insert(track.id, tags);
        self.save_task_tags(true);
    }

    /// Is `id` still missing artists, album, year or a cover large enough for the audio
    /// file?
    pub(crate) fn details_missing(&self, id: &str) -> bool {
        const COVER_WIDTH: u32 = 500;
        let complete = self.task_tags.get(id).is_some_and(|tags| {
            tags.artist.is_some() && tags.album.is_some() && tags.year.is_some()
        });
        let cover_width = || {
            let stored = task_store::load_cover(self.task_covers_dir.as_deref()?, id).ok()??;
            audio_tags::jpeg_size(&stored).ok().map(|(width, _)| width)
        };
        !complete || cover_width().is_none_or(|width| width < COVER_WIDTH)
    }

    /// Take over what the track page calls and is missing so far. Already known information
    /// remains.
    pub(crate) fn take_page_details(&mut self, details: tracks::TrackDetails) {
        let Some(details) = details.checked() else {
            return;
        };
        if !self.details_queue.answered(&details.id) {
            return;
        }
        let Some(title) = self
            .tasks
            .iter()
            .find(|track| track.id == details.id)
            .map(|track| track.title.clone())
        else {
            return;
        };
        let known = self.task_tags.get(&details.id).cloned().unwrap_or_default();
        let tags = task_store::TrackTags {
            artist: known.artist.clone().or(details.artist),
            album: known.album.clone().or(details.album),
            year: known.year.clone().or(details.year),
        };
        if tags != known {
            app_log::info(
                app_log::Area::Tasks,
                format!(
                    "Details of “{title}” added from the track page: {}",
                    track_about(Some(&tags)).unwrap_or_default()
                ),
            );
            self.task_tags.insert(details.id.clone(), tags);
            self.save_task_tags(true);
        }
        if self.details_missing(&details.id) {
            app_log::info(
                app_log::Area::Tasks,
                format!("The track page of “{title}” does not name all details."),
            );
        }
    }

    /// Loads the track pages of tasks for which information is missing one after the other
    /// and closes the view afterwards.
    pub(crate) fn update_details_view(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.details_failed || self.slot.webview.is_none() {
            return;
        }
        let now = std::time::Instant::now();
        if let Some(id) = self.details_queue.expired(now) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Track page for {id} did not answer"),
            );
        }
        // The running track first: Its file will be finished next.
        let running = self.running_task_id().map(str::to_owned);
        let mut queue = std::mem::take(&mut self.details_queue);
        let ids = running
            .iter()
            .map(String::as_str)
            .chain(self.tasks.iter().map(|track| track.id.as_str()));
        let next = queue.next(ids, |id| self.details_missing(id), now);
        self.details_queue = queue;
        let Some(id) = next else {
            if self.details_queue.waiting() {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            } else {
                self.details_view = None;
            }
            return;
        };
        let url = details_view::address(&id);
        let result = if let Some(view) = &self.details_view {
            view.load_url(&url).map_err(|error| error.to_string())
        } else {
            let (Some(context), Some(environment)) = (
                self.slot.webview_context.as_mut(),
                &self.slot.recording_environment,
            ) else {
                self.details_queue.forget(&[id]);
                return;
            };
            let size = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
            details_view::open(
                frame,
                context,
                environment,
                &url,
                webview_bounds(size, 1.0, true),
                self.slot.track_sender.clone(),
                ctx.clone(),
            )
            .map(|view| self.details_view = Some(view))
        };
        if let Err(error) = result {
            app_log::info(
                app_log::Area::Tasks,
                format!("Track pages cannot be read: {error}"),
            );
            self.details_failed = true;
            self.details_view = None;
        }
    }

    /// Remember the artist, album and cover of the selection for the queued track `ids`, as
    /// far as the page analysis has provided it.
    pub(crate) fn remember_selection_tags(&mut self, ids: &[String]) {
        let mut changed = false;
        for id in ids {
            if !self.tasks.iter().any(|track| &track.id == id) {
                continue;
            }
            if let Some(details) = self.selection_details.get(id).cloned() {
                changed |= self.store_tags(id, &details);
            }
            // An existing image is never smaller than the one from the line.
            let cover = self.selection_cover_bytes.get(id).filter(|_| {
                self.task_covers_dir.as_deref().is_some_and(|folder| {
                    !matches!(task_store::load_cover(folder, id), Ok(Some(_)))
                })
            });
            if let (Some(folder), Some(cover)) = (&self.task_covers_dir, cover) {
                if let Ok(file) = task_store::cover_file(folder, id) {
                    self.history_covers.refresh(&file);
                }
                if let Err(error) = task_store::save_cover(folder, id, cover) {
                    app_log::info(
                        app_log::Area::Tasks,
                        format!("Cover image for {id} not saved: {error}"),
                    );
                }
            }
        }
        self.save_task_tags(changed);
    }

    /// Saves the tags of the queued tracks if `changed`; a failure is logged.
    pub(crate) fn save_task_tags(&mut self, changed: bool) {
        let Some(path) = self.task_tags_path.as_deref().filter(|_| changed) else {
            return;
        };
        if let Err(error) = task_store::save_tags(path, &self.task_tags) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Track details of the tasks could not be saved: {error}"),
            );
        }
    }

    /// Tags for the recording of `track`: track, plus artists, album and cover, as far as
    /// known.
    pub(crate) fn tags_for(&self, track: &tracks::Track) -> audio_tags::Tags {
        let known = self.task_tags.get(&track.id).cloned().unwrap_or_default();
        let cover = self.task_covers_dir.as_deref().and_then(|folder| {
            task_store::load_cover(folder, &track.id).unwrap_or_else(|error| {
                app_log::info(
                    app_log::Area::Output,
                    format!("Cover image for {} not read: {error}", track.id),
                );
                None
            })
        });
        audio_tags::Tags {
            title: Some(track.title.clone()),
            artist: known.artist,
            album: known.album,
            year: known.year,
            cover,
            ..audio_tags::Tags::default()
        }
    }

    /// Saves the playlists of the queued tracks if `changed`; a failure is logged.
    pub(crate) fn save_task_playlists(&mut self, changed: bool) {
        let Some(path) = self.task_playlists_path.as_deref().filter(|_| changed) else {
            return;
        };
        if let Err(error) = task_store::save_playlists(path, &self.task_playlists) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Playlists of the tasks could not be saved: {error}"),
            );
        }
    }

    /// Saves the lengths of the queued tracks if `changed`; a failure is logged.
    pub(crate) fn save_task_durations(&mut self, changed: bool) {
        let Some(path) = self.task_durations_path.as_deref().filter(|_| changed) else {
            return;
        };
        if let Err(error) = task_store::save_durations(path, &self.task_durations) {
            app_log::info(
                app_log::Area::Tasks,
                format!("Durations of the tasks could not be saved: {error}"),
            );
        }
    }

    /// Saves the abort diagnoses of the tasks; a failure is logged and kept in
    /// `task_aborts_error`.
    pub(crate) fn save_task_aborts(&mut self) {
        let Some(path) = self.task_aborts_path.as_deref() else {
            return;
        };
        self.task_aborts_error =
            task_store::save_aborts(path, &self.task_aborts)
                .err()
                .map(|error| {
                    let message = crate::logged!(
                        info,
                        app_log::Area::Tasks,
                        "Abbruchdiagnosen konnten nicht gespeichert werden: {error}",
                        "Abort diagnoses could not be saved: {error}"
                    );
                    message
                });
    }

    /// Saves the notes on outputs; notes on tracks without output are omitted.
    pub(crate) fn save_task_output_notes(&mut self) {
        let outputs = &self.task_outputs;
        self.task_output_notes
            .retain(|id, _| outputs.contains_key(id));
        let result = task_store::notes_path()
            .and_then(|path| task_store::save_notes(&path, &self.task_output_notes));
        if let Err(error) = result {
            app_log::info(
                app_log::Area::Tasks,
                format!("Notes on task outputs not saved: {error}"),
            );
        }
    }
}
