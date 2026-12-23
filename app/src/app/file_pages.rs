//! Tag editor and conversion pages.

#![forbid(unsafe_code)]

use crate::{app_log, history_store, tag_editor, AudioLibraryApp, MUTED};
use eframe::egui;
use std::path::PathBuf;

impl AudioLibraryApp {
    /// Tag editor page. While a recording is captured or converted, its target names count
    /// as taken for renaming.
    pub(crate) fn render_tag_editor(&mut self, ui: &mut egui::Ui) {
        {
            let recording = self.automatic_active() || self.slot.busy();
            // While a recording is captured or converted, its target names are taken.
            let reserved: Vec<PathBuf> = self
                .slot
                .output_target
                .as_ref()
                .filter(|_| self.slot.busy())
                .map(|target| vec![target.with_extension("wav"), target.with_extension("flac")])
                .unwrap_or_default();
            if let Some(saved) = self.tag_editor_page.show(
                ui,
                self.output_folder.as_deref(),
                recording,
                &reserved,
                MUTED,
            ) {
                self.apply_tag_edit(&saved);
            }
        }
    }

    /// Takes the information stored in the tag editor into all history entries of the same
    /// file and reloads their cover. If the file has been renamed, the entries then show the
    /// new name.
    pub(crate) fn apply_tag_edit(&mut self, saved: &tag_editor::page::SavedFile) {
        // After a rename the old path no longer exists and cannot be canonicalised; folder
        // and name are compared instead, the name without case as Windows does.
        let old = saved.previous.as_deref().unwrap_or(&saved.path);
        let key = |path: &std::path::Path| {
            let folder = std::fs::canonicalize(path.parent()?).ok()?;
            let name = path.file_name()?.to_string_lossy().to_lowercase();
            Some((folder, name))
        };
        let target = key(old);
        let same = |path: &std::path::Path| match (&target, key(path)) {
            (Some(target), Some(path)) => *target == path,
            _ => path == old,
        };
        let fields = &saved.fields;
        let mut updated = 0;
        let mut errors = Vec::new();
        for entry in self.history.iter_mut().filter(|entry| same(&entry.path)) {
            entry.title.clone_from(&fields.title);
            entry.artist.clone_from(&fields.artist);
            entry.album.clone_from(&fields.album);
            entry.year.clone_from(&fields.year);
            if saved.previous.is_some() {
                entry.path.clone_from(&saved.path);
            }
            match history_store::update(entry) {
                Ok(()) => updated += 1,
                Err(error) => errors.push(error.to_string()),
            }
        }
        self.history_covers.refresh(&saved.path);
        if let Some(previous) = &saved.previous {
            self.history_covers.refresh(previous);
        }
        if updated > 0 {
            app_log::info(
                app_log::Area::History,
                format!("Tag editor: {updated} history entry/entries updated"),
            );
        }
        if let Some(first) = errors.first() {
            app_log::info(
                app_log::Area::History,
                format!(
                    "Tag editor: {} history entry/entries not updated, first: {first}",
                    errors.len()
                ),
            );
        }
    }

    /// Conversion page; converting is disabled while a recording runs.
    pub(crate) fn render_convert(&mut self, ui: &mut egui::Ui) {
        {
            let recording = self.automatic_active() || self.slot.busy();
            self.convert_page
                .show(ui, self.output_folder.as_deref(), recording, MUTED);
        }
    }
}
