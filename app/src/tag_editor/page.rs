//! Tag editor page.

#![forbid(unsafe_code)]

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{channel, Receiver, TryRecvError},
};

use eframe::egui;

use super::rename;
use super::{
    fields::{Field, Fields, ImageKind, Picture},
    form::Form,
    load,
    online::{Candidate, Details},
    online_view::{OnlineSearch, Outcome},
    save, Loaded, Saved,
};
use crate::app_log::{self, Area};
use crate::playback::{Player, State as PlayState};
use crate::{tr, trf};

/// Longest edge of the cover texture in pixels, twice [`COVER_BOX`] so the image stays sharp
/// at 200% display scaling.
const COVER_SIDE: u32 = 392;

/// Edge length of the cover box in points.
const COVER_BOX: f32 = 196.0;

/// Outer width of the file list card in points.
const LIST_WIDTH: f32 = 330.0;

/// Gap between the two cards and between cover and fields in points.
const GAP: f32 = 16.0;

/// Inner Margin of a Card in Points.
const CARD_MARGIN: i8 = 18;

/// Height of one row in the file list in points.
const ROW_HEIGHT: f32 = 46.0;

/// Width of the year and track fields in points.
const SHORT_FIELD: f32 = 120.0;

/// Amber used for unsaved changes, the same as for gaps in a recording.
const CHANGED: egui::Color32 = crate::GAP_COLOR;

/// Extensions of the formats that the editor can edit.
const EXTENSIONS: [&str; 6] = ["wav", "flac", "mp3", "m4a", "opus", "ogg"];

/// Lowest searched subfolder level, as on the “Conversion” page.
const MAX_DEPTH: usize = 8;

/// A stored file; the history takes over the new information.
#[derive(Clone, Debug)]
pub struct SavedFile {
    pub path: PathBuf,
    pub fields: Fields,
    /// Path before “Rename when saving”, if the file was renamed.
    pub previous: Option<PathBuf>,
}

/// Outcome of the save thread: the tags, then the rename if it was asked for and the tags
/// were saved.
struct SaveResult {
    saved: io::Result<Saved>,
    renamed: Option<io::Result<Option<PathBuf>>>,
}

/// Playback volume, linear 0 to 1; starts at full volume.
struct Volume(f32);

impl Default for Volume {
    fn default() -> Self {
        Self(1.0)
    }
}

#[derive(Default)]
pub struct TagEditorPage {
    loaded: Option<Loaded>,
    form: Form,
    /// Display of the cover from `form`; `None` means rebuild.
    texture: Option<CoverView>,
    saving: Option<Receiver<SaveResult>>,
    /// “Rename it when saving” to “Track – Artist”.
    rename_on_save: bool,
    /// Names a running recording will publish under; see [`Self::show`].
    reserved: Vec<PathBuf>,
    /// Player for the open file; dropped when another file is opened, before saving and when
    /// the page is left.
    player: Option<Player>,
    volume: Volume,
    /// Position in seconds while the slider is being dragged.
    seeking: Option<f64>,
    status: Option<(String, bool)>,
    /// File that opens after query instead of the changed one.
    discard_for: Option<PathBuf>,
    listing: Option<Listing>,
    filter: String,
    /// Pass in which the page was last drawn (`Context::cumulative_pass_nr`).
    last_pass: Option<u64>,
    /// Open window “Search online”.
    online: Option<OnlineSearch>,
}

/// Editable files in the output folder.
struct Listing {
    folder: PathBuf,
    files: Vec<PathBuf>,
    error: Option<String>,
}

impl Listing {
    fn scan(folder: &Path) -> Self {
        let mut files = Vec::new();
        let error = collect(folder, 0, &mut files).err().map(|error| {
            trf!(
                "Ordner konnte nicht gelesen werden: {error}",
                "Folder could not be read: {error}"
            )
        });
        files.sort_by_key(|path| relative(folder, path).to_lowercase());
        app_log::debug(
            Area::Output,
            format!("Tag editor: {} editable files found", files.len()),
        );
        Self {
            folder: folder.to_owned(),
            files,
            error,
        }
    }
}

/// Path below `folder` for display.
fn relative(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn is_editable(path: &Path) -> bool {
    let temporary = crate::convert::is_temporary(&file_name(path));
    !temporary
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                EXTENSIONS
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
            })
}

/// Collects editable files. Linkages are not tracked (`DirEntry::file_type` does not follow
/// any), so that the search does not leave the folder and does not run in a circle. Files
/// already found will remain in the event of an error.
fn collect(folder: &Path, depth: usize, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() && depth < MAX_DEPTH {
            collect(&path, depth + 1, files)?;
        } else if kind.is_file() && is_editable(&path) {
            files.push(path);
        }
    }
    Ok(())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Cover as shown on the page, with the size of the embedded image.
pub(super) struct CoverView {
    texture: egui::TextureHandle,
    /// Width and Height of the Embedded Image in Pixels
    pixels: [u32; 2],
}

impl CoverView {
    /// Format and size of the image, e.g. ‘JPEG · 500 × 500 px’.
    pub(super) fn describe(&self, picture: &Picture) -> String {
        format!(
            "{} · {} × {} px",
            image_kind_label(picture.kind),
            self.pixels[0],
            self.pixels[1]
        )
    }
}

/// Draws a square box of `side` points with the cover fitted inside, or `placeholder` when
/// there is no image to show.
pub(super) fn paint_cover(
    ui: &mut egui::Ui,
    view: Option<&CoverView>,
    side: f32,
    placeholder: &str,
    muted: egui::Color32,
) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        8.0,
        crate::BACKGROUND,
        egui::Stroke::new(1.0, crate::CARD_STROKE),
        egui::StrokeKind::Inside,
    );
    if let Some(view) = view {
        // Fit into the box without distorting the image.
        let image = view.texture.resolution_vec2();
        let scale = (rect.width() - 2.0) / image.x.max(image.y).max(1.0);
        let shown = egui::Rect::from_center_size(rect.center(), image * scale);
        painter.image(
            view.texture.id(),
            shown,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            placeholder,
            egui::TextStyle::Body.resolve(ui.style()),
            muted,
        );
    }
}

/// Decodes `picture` for display; `None` if the image cannot be read.
pub(super) fn cover_view(ctx: &egui::Context, picture: &Picture) -> Option<CoverView> {
    let decoded = image::load_from_memory(&picture.data).ok()?;
    let pixels = [decoded.width(), decoded.height()];
    // `DynamicImage::thumbnail` keeps the aspect ratio; smaller images are left alone so
    // they are not scaled twice.
    let decoded = if pixels.iter().any(|&side| side > COVER_SIDE) {
        decoded.thumbnail(COVER_SIDE, COVER_SIDE)
    } else {
        decoded
    };
    let rgba = decoded.to_rgba8();
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Some(CoverView {
        texture: ctx.load_texture("tag_editor_cover", image, egui::TextureOptions::LINEAR),
        pixels,
    })
}

fn image_kind_label(kind: ImageKind) -> &'static str {
    match kind {
        ImageKind::Jpeg => "JPEG",
        ImageKind::Png => "PNG",
    }
}

/// Card in the style of the settings page, `width` × `height` points including margin and
/// border.
fn card<R>(ui: &mut egui::Ui, width: f32, height: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let border = 1.0;
    let inset = 2.0 * (f32::from(CARD_MARGIN) + border);
    egui::Frame::default()
        .fill(crate::SIDEBAR)
        .stroke(egui::Stroke::new(border, crate::CARD_STROKE))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_width((width - inset).max(0.0));
            ui.set_height((height - inset).max(0.0));
            // The Cards Sit in a Horizontal Row; Their Content Runs Top Down.
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), add)
                .inner
        })
        .inner
}

fn card_title(ui: &mut egui::Ui, title: &str) {
    ui.label(
        egui::RichText::new(title)
            .size(17.0)
            .strong()
            .color(crate::HEADING),
    );
}

fn divider(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (line, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
    ui.painter().rect_filled(line, 0.0, crate::CARD_STROKE);
}

/// Small outlined tag, as next to the log folder on the settings page. Painted by hand so it
/// keeps its size inside rows taller than the text.
pub(super) fn badge(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let galley = egui::WidgetText::from(egui::RichText::new(text).small().color(color))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Small,
        );
    let padding = egui::vec2(6.0, 2.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + 2.0 * padding, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_stroke(
        rect,
        5.0,
        egui::Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + padding, galley, color);
}

/// Format shown in the file list, taken from the file name extension.
fn extension_label(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_uppercase())
        .unwrap_or_default()
}

/// One clickable row of the file list: name, sub folder below it and the format on the
/// right.
fn file_row(
    ui: &mut egui::Ui,
    name: &str,
    folder: &str,
    format: &str,
    selected: bool,
    muted: egui::Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Sense::click(),
    );
    let visuals = ui.visuals();
    let fill = if selected {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    let inner = rect.shrink2(egui::vec2(10.0, 0.0));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    badge(
        &mut row,
        format,
        if selected { crate::HEADING } else { muted },
    );
    row.add_space(4.0);
    row.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let name_height = ui.text_style_height(&egui::TextStyle::Body);
        let folder_height = ui.text_style_height(&egui::TextStyle::Small);
        let content = if folder.is_empty() {
            name_height
        } else {
            name_height + 1.0 + folder_height
        };
        ui.add_space(((ROW_HEIGHT - content) / 2.0).max(0.0));
        let name_color = if selected {
            crate::HEADING
        } else {
            ui.visuals().text_color()
        };
        ui.add(
            egui::Label::new(egui::RichText::new(name).color(name_color))
                .truncate()
                .selectable(false),
        );
        if !folder.is_empty() {
            ui.add(
                egui::Label::new(egui::RichText::new(folder).small().color(muted))
                    .truncate()
                    .selectable(false),
            );
        }
    });
    response.on_hover_text(if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}{}{name}", std::path::MAIN_SEPARATOR)
    })
}

/// Play triangle or pause bars centered in `rect`.
fn paint_play_icon(ui: &egui::Ui, rect: egui::Rect, playing: bool, enabled: bool) {
    let color = if enabled {
        crate::HEADING
    } else {
        ui.visuals().weak_text_color()
    };
    let painter = ui.painter();
    let center = rect.center();
    if playing {
        for offset in [-4.0, 4.0] {
            let bar = egui::Rect::from_center_size(
                center + egui::vec2(offset, 0.0),
                egui::vec2(4.0, 13.0),
            );
            painter.rect_filled(bar, 1.0, color);
        }
    } else {
        // Shifted right so the triangle looks centered.
        let left = center.x - 4.0;
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(left, center.y - 7.0),
                egui::pos2(left + 12.0, center.y),
                egui::pos2(left, center.y + 7.0),
            ],
            color,
            egui::Stroke::NONE,
        ));
    }
}

/// Shown in place of the editor while no file is open.
fn empty_editor(ui: &mut egui::Ui, saving: bool, muted: egui::Color32) -> bool {
    let mut open = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.32).max(0.0));
        card_title(ui, tr!("Keine Datei geöffnet", "No file open"));
        ui.label(
            egui::RichText::new(tr!(
                "Datei links wählen, über „Datei öffnen …“ auswählen oder hierher ziehen.",
                "Pick a file on the left, choose one with “Open file …” or drag it here."
            ))
            .color(muted),
        );
        ui.label(
            egui::RichText::new(tr!(
                "Unterstützt: WAV, FLAC, MP3, M4A, Opus und Ogg Vorbis.",
                "Supported: WAV, FLAC, MP3, M4A, Opus and Ogg Vorbis."
            ))
            .small()
            .color(muted),
        );
        ui.add_space(10.0);
        open = ui
            .add_enabled(
                !saving,
                egui::Button::new(tr!("Datei öffnen …", "Open file …")),
            )
            .clicked();
    });
    open
}

impl TagEditorPage {
    /// Shows a status line; `text` builds it, once in English for the log.
    fn set_status<T: Into<String>>(&mut self, text: impl Fn() -> T, error: bool) {
        app_log::info(
            Area::Output,
            format!("Tag editor: {}", crate::i18n::in_english(|| text().into())),
        );
        self.status = Some((text().into(), error));
    }

    fn dirty(&self) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|loaded| self.form.is_dirty(&loaded.fields))
    }

    fn request_open(&mut self, path: PathBuf) {
        if self.dirty() {
            self.discard_for = Some(path);
        } else {
            self.open(&path);
        }
    }

    fn open(&mut self, path: &Path) {
        self.stop_playback("other file opened");
        app_log::info(
            Area::Output,
            format!("Tag editor: opening {}", file_name(path)),
        );
        match load(path) {
            Ok(loaded) => {
                app_log::debug(
                    Area::Output,
                    format!(
                        "Tag editor: {} read, format {}, {} picture(s)",
                        file_name(path),
                        loaded.format.label(),
                        loaded.picture_count()
                    ),
                );
                self.form = Form::from_fields(&loaded.fields);
                self.loaded = Some(loaded);
                self.texture = None;
                self.status = None;
            }
            Err(error) => {
                self.set_status(
                    || {
                        trf!(
                            "{} lässt sich nicht bearbeiten: {error}",
                            "{} cannot be edited: {error}",
                            file_name(path)
                        )
                    },
                    true,
                );
            }
        }
    }

    fn choose_cover(&mut self) {
        let path = match crate::file_dialog::choose_file(
            tr!("Cover wählen (JPEG oder PNG)", "Choose cover (JPEG or PNG)"),
            None,
        ) {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                self.set_status(
                    || {
                        trf!(
                            "Dateiauswahl fehlgeschlagen: {error}",
                            "File selection failed: {error}"
                        )
                    },
                    true,
                );
                return;
            }
        };
        let picture = std::fs::read(&path).and_then(Picture::from_file_bytes);
        match picture {
            Ok(picture) => {
                app_log::info(
                    Area::Output,
                    format!("Tag editor: new cover chosen ({})", file_name(&path)),
                );
                self.form.set_cover(Some(picture));
                self.texture = None;
            }
            Err(error) => {
                self.set_status(
                    || {
                        trf!(
                            "{} ist als Cover nicht geeignet: {error}",
                            "{} is not suitable as a cover: {error}",
                            file_name(&path)
                        )
                    },
                    true,
                );
            }
        }
    }

    /// New file name without extension if renaming is on and the edited title and artist
    /// give one.
    fn rename_stem(&self) -> Option<String> {
        if !self.rename_on_save {
            return None;
        }
        let fields = self.form.fields();
        rename::stem(fields.get(Field::Title), fields.get(Field::Artist))
    }

    /// Whether saving would rename the file.
    fn rename_pending(&self, loaded: &Loaded) -> bool {
        self.rename_stem()
            .is_some_and(|stem| !rename::already_named(&loaded.path, &stem))
    }

    fn start_save(&mut self, ctx: &egui::Context) {
        let Some(loaded) = self.loaded.clone() else {
            return;
        };
        // The player keeps the file open; close it before the file is replaced or renamed.
        self.stop_playback("before saving");
        let edited = self.form.fields();
        let stem = self
            .rename_stem()
            .filter(|stem| !rename::already_named(&loaded.path, stem));
        let reserved = self.reserved.clone();
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let saved = save(&loaded, &edited);
            let renamed = match (&saved, stem) {
                (Ok(_), Some(stem)) => Some(rename::rename(&loaded.path, &stem, &reserved)),
                _ => None,
            };
            // If the page is already gone, there is no one else to notify.
            let _ = sender.send(SaveResult { saved, renamed });
            ctx.request_repaint();
        });
        self.saving = Some(receiver);
        self.status = Some((
            tr!("Speichern und prüfen …", "Saving and checking …").into(),
            false,
        ));
    }

    fn poll(&mut self) -> Option<SavedFile> {
        let receiver = self.saving.as_ref()?;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => SaveResult {
                saved: Err(io::Error::other(tr!(
                    "Speichervorgang unerwartet beendet",
                    "Saving ended unexpectedly"
                ))),
                renamed: None,
            },
        };
        self.saving = None;
        let loaded = self.loaded.clone()?;
        let path = loaded.path.clone();
        let fields = match result.saved {
            Ok(Saved::Unchanged) => None,
            Ok(Saved::Written(fields)) => Some(fields),
            Err(error) => {
                self.status = Some((
                    trf!(
                        "Nicht gespeichert, die Datei ist unverändert: {error}",
                        "Not saved, the file is unchanged: {error}"
                    ),
                    true,
                ));
                return None;
            }
        };
        let (current, previous, rename_error) = match result.renamed {
            Some(Ok(Some(renamed))) => (renamed, Some(path.clone()), None),
            Some(Ok(None)) | None => (path.clone(), None, None),
            Some(Err(error)) => (path.clone(), None, Some(error)),
        };
        if fields.is_some() || previous.is_some() {
            // Reload so that the status of the file is correct for the next save.
            self.open(&current);
            if let Some(folder) = self.listing.as_ref().map(|listing| listing.folder.clone()) {
                self.listing = Some(Listing::scan(&folder));
            }
        }
        let failed = rename_error.is_some();
        let text = || {
            let text = match (&fields, &previous) {
                (Some(_), Some(_)) => trf!(
                    "{} gespeichert, geprüft und in {} umbenannt.",
                    "{} saved, checked and renamed to {}.",
                    file_name(&path),
                    file_name(&current)
                ),
                (Some(_), None) => trf!(
                    "{} gespeichert und geprüft.",
                    "{} saved and checked.",
                    file_name(&path)
                ),
                (None, Some(_)) => {
                    trf!(
                        "{} umbenannt in {}.",
                        "{} renamed to {}.",
                        file_name(&path),
                        file_name(&current)
                    )
                }
                (None, None) => tr!("Nichts geändert.", "Nothing changed.").to_owned(),
            };
            match &rename_error {
                Some(error) => trf!(
                    "{text} Nicht umbenannt: {error}",
                    "{text} Not renamed: {error}"
                ),
                None => text,
            }
        };
        self.set_status(text, failed);
        if fields.is_none() && previous.is_none() {
            return None;
        }
        Some(SavedFile {
            path: current,
            fields: fields.unwrap_or(loaded.fields),
            previous,
        })
    }

    /// Stops playback, e.g. when the page is left; `reason` goes to the log.
    pub fn stop_playback(&mut self, reason: &str) {
        if self.player.take().is_some() {
            app_log::info(
                Area::Output,
                format!("Tag editor: playback stopped ({reason})"),
            );
        }
        self.seeking = None;
    }

    /// Draws the page: on the left the editable files in `folder`, the output folder, on the
    /// right the editor. Delivers the saved file as soon as a saving is finished. While
    /// `recording` runs the player is off, because the output device is muted; saving
    /// stays possible (measured in `recording_tests`). `reserved` are the names a running
    /// recording will publish under; a rename never takes them.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        folder: Option<&Path>,
        recording: bool,
        reserved: &[PathBuf],
        muted: egui::Color32,
    ) -> Option<SavedFile> {
        reserved.clone_into(&mut self.reserved);
        let saved = self.poll();
        let saving = self.saving.is_some();
        let dropped = ui.ctx().input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .find(|path| !path.as_os_str().is_empty())
        });
        if let (Some(path), false) = (dropped, saving) {
            self.request_open(path);
        }

        // Re-read the page so that new recordings and conversions appear; then only via
        // “Update”.
        let pass = ui.ctx().cumulative_pass_nr();
        let returned = self
            .last_pass
            .is_none_or(|last| last != pass && last + 1 != pass);
        self.last_pass = Some(pass);
        if let Some(folder) = folder {
            let other_folder = self
                .listing
                .as_ref()
                .map(|listing| listing.folder.as_path())
                != Some(folder);
            if returned || other_folder {
                self.listing = Some(Listing::scan(folder));
            }
        } else {
            self.listing = None;
        }
        let height = ui.available_height();
        let editor_width = (ui.available_width() - LIST_WIDTH - GAP).max(0.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            card(ui, LIST_WIDTH, height, |ui| {
                self.show_list(ui, folder, saving, muted);
            });
            card(ui, editor_width, height, |ui| {
                if let Some(loaded) = self.loaded.clone() {
                    self.show_editor(ui, &loaded, folder, recording, saving, muted);
                } else {
                    if empty_editor(ui, saving, muted) {
                        self.choose_audio(folder);
                    }
                    ui.vertical_centered(|ui| self.show_status(ui, saving, muted));
                }
            });
        });
        self.show_discard_prompt(ui.ctx());
        self.show_online(ui.ctx(), muted);
        saved
    }

    fn show_online(&mut self, ctx: &egui::Context, muted: egui::Color32) {
        let Some(online) = &mut self.online else {
            return;
        };
        match online.show(ctx, muted) {
            None => {}
            Some(Outcome::Closed) => self.online = None,
            Some(Outcome::Apply(candidate, details)) => {
                self.online = None;
                self.apply_online(&candidate, details);
            }
        }
    }

    /// Put all the details of the selected hit in the form. Save is only saved via “save”;
    /// “discard changes” restores the status of the file. The comment remains, no service
    /// delivers one.
    fn apply_online(&mut self, candidate: &Candidate, details: Details) {
        let genre = details.genre.as_ref().map(|(name, _)| name.clone());
        for (field, value) in [
            (Field::Title, Some(candidate.title.clone())),
            (
                Field::Artist,
                Some(candidate.artist.clone()).filter(|a| !a.is_empty()),
            ),
            (Field::Album, candidate.album.clone()),
            (Field::Year, candidate.year.clone()),
            (Field::Track, candidate.track.clone()),
            (Field::Genre, genre),
        ] {
            if let (Some(value), Some(text)) = (value, self.form.text_mut(field)) {
                *text = value;
            }
        }
        let cover = details.cover.is_some();
        if let Some(picture) = details.cover {
            self.form.set_cover(Some(picture));
            self.texture = None;
        }
        let genre = details.genre;
        self.set_status(
            || {
                let genre = genre.as_ref().map_or_else(
                    || tr!("kein Genre", "no genre").to_owned(),
                    |(_, source)| trf!("Genre aus {source}", "genre from {source}"),
                );
                trf!(
                "Angaben von {} übernommen ({genre}, {}). Noch nicht gespeichert; „Änderungen verwerfen“ stellt den alten Stand her.", "Details taken from {} ({genre}, {}). Not saved yet; “Discard changes” restores the previous state.",
                candidate.source.label(),
                if cover { tr!("Cover übernommen", "cover taken") } else { tr!("kein Cover gefunden", "no cover found") }
            )},
            false,
        );
    }

    fn choose_audio(&mut self, folder: Option<&Path>) {
        match crate::file_dialog::choose_file(
            tr!(
                "Audiodatei für den Tag-Editor wählen",
                "Choose audio file for the tag editor"
            ),
            folder,
        ) {
            Ok(Some(path)) => self.request_open(path),
            Ok(None) => {}
            Err(error) => {
                self.set_status(
                    || {
                        trf!(
                            "Dateiauswahl fehlgeschlagen: {error}",
                            "File selection failed: {error}"
                        )
                    },
                    true,
                );
            }
        }
    }

    fn show_list(
        &mut self,
        ui: &mut egui::Ui,
        folder: Option<&Path>,
        saving: bool,
        muted: egui::Color32,
    ) {
        card_title(ui, tr!("Dateien", "Files"));
        let Some(folder) = folder else {
            ui.label(
                egui::RichText::new(tr!(
                    "Für die Dateiliste in den Einstellungen einen Ausgabeordner festlegen.",
                    "Set an output folder in the settings for the file list."
                ))
                .color(muted),
            );
            return;
        };
        let folder_text = folder.display().to_string();
        ui.add(egui::Label::new(egui::RichText::new(&folder_text).color(muted)).truncate())
            .on_hover_text(&folder_text);
        ui.add_space(2.0);
        divider(ui);
        ui.add_space(2.0);
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui.button(tr!("Aktualisieren", "Refresh")).clicked() {
                    app_log::info(Area::Output, "Tag editor: file list read again");
                    self.listing = Some(Listing::scan(folder));
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text(tr!("Suchen", "Search"))
                        .desired_width(ui.available_width()),
                );
            },
        );
        let Some(listing) = &self.listing else {
            return;
        };
        if let Some(error) = &listing.error {
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
        }
        let needle = self.filter.trim().to_lowercase();
        let shown: Vec<(&PathBuf, String)> = listing
            .files
            .iter()
            .map(|path| (path, relative(folder, path)))
            .filter(|(_, name)| needle.is_empty() || name.to_lowercase().contains(&needle))
            .collect();
        ui.label(
            egui::RichText::new(trf!(
                "{} von {} Dateien",
                "{} of {} files",
                shown.len(),
                listing.files.len()
            ))
            .small()
            .color(muted),
        );
        let open = self.loaded.as_ref().map(|loaded| loaded.path.as_path());
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("tag_editor_files")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_enabled_ui(!saving, |ui| {
                    for (path, _) in &shown {
                        let selected = open == Some(path.as_path());
                        let sub_folder = path
                            .parent()
                            .map(|parent| relative(folder, parent))
                            .unwrap_or_default();
                        let row = file_row(
                            ui,
                            &file_name(path),
                            &sub_folder,
                            &extension_label(path),
                            selected,
                            muted,
                        );
                        if row.clicked() && !selected {
                            chosen = Some((*path).clone());
                        }
                    }
                });
            });
        if let Some(path) = chosen {
            self.request_open(path);
        }
    }

    fn show_status(&self, ui: &mut egui::Ui, saving: bool, muted: egui::Color32) {
        const SPINNER: f32 = 16.0;
        let Some((text, error)) = &self.status else {
            return;
        };
        let color = if *error {
            egui::Color32::LIGHT_RED
        } else {
            muted
        };
        // The status sits in the bottom-up action area. A wrapped label there overlapped the
        // line above it, so the text is laid out first and the row gets the measured height
        // of all its lines.
        let width = ui.available_width();
        let spinner_width = if saving {
            SPINNER + ui.spacing().item_spacing.x
        } else {
            0.0
        };
        let galley = egui::WidgetText::from(egui::RichText::new(text).color(color)).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            (width - spinner_width).max(0.0),
            egui::TextStyle::Body,
        );
        let height = galley.size().y.max(if saving { SPINNER } else { 0.0 });
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                if saving {
                    ui.add(egui::Spinner::new().size(SPINNER));
                }
                ui.add(egui::Label::new(galley));
            },
        );
    }

    /// Header of the Editor Card: File Name, Format, Unsaved Marker and Folder.
    fn show_header(
        &mut self,
        ui: &mut egui::Ui,
        loaded: &Loaded,
        folder: Option<&Path>,
        saving: bool,
        muted: egui::Color32,
    ) {
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui
                    .add_enabled(
                        !saving,
                        egui::Button::new(tr!("Datei öffnen …", "Open file …")),
                    )
                    .clicked()
                {
                    self.choose_audio(folder);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(file_name(&loaded.path))
                                .size(17.0)
                                .strong()
                                .color(crate::HEADING),
                        )
                        .truncate(),
                    );
                });
            },
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            badge(ui, loaded.format.label(), crate::ACCENT);
            if self.form.is_dirty(&loaded.fields) {
                badge(ui, tr!("Ungespeichert", "Unsaved"), CHANGED);
            }
            let parent = loaded
                .path
                .parent()
                .map(|parent| parent.display().to_string())
                .unwrap_or_default();
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(&parent).color(muted)).truncate())
                .on_hover_text(&parent);
        });
    }

    fn show_editor(
        &mut self,
        ui: &mut egui::Ui,
        loaded: &Loaded,
        folder: Option<&Path>,
        recording: bool,
        saving: bool,
        muted: egui::Color32,
    ) {
        self.show_header(ui, loaded, folder, saving, muted);
        ui.add_space(4.0);
        self.show_transport(ui, loaded, recording, saving, muted);
        ui.add_space(4.0);
        divider(ui);
        ui.add_space(4.0);
        // Laid out from the bottom so the action bar stays in place while the form scrolls
        // above it.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            self.show_actions(ui, loaded, saving);
            self.show_rename_preview(ui, loaded, muted);
            self.show_status(ui, saving, muted);
            ui.add_space(4.0);
            divider(ui);
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("tag_editor_form")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!saving, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = GAP;
                                ui.vertical(|ui| {
                                    ui.set_width(COVER_BOX);
                                    self.show_cover(ui, loaded, muted);
                                });
                                ui.vertical(|ui| self.show_fields(ui, loaded, muted));
                            });
                        });
                    });
            });
        });
    }

    fn show_fields(&mut self, ui: &mut egui::Ui, loaded: &Loaded, muted: egui::Color32) {
        let errors = self.form.errors(&loaded.fields);
        let width = ui.available_width();
        let mut field_block = |ui: &mut egui::Ui, field: Field, width: f32| {
            ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(egui::RichText::new(field.label()).color(muted));
                    if let Some(text) = self.form.text_mut(field) {
                        let edit = if field == Field::Comment {
                            egui::TextEdit::multiline(text).desired_rows(4)
                        } else {
                            egui::TextEdit::singleline(text)
                        };
                        ui.add(edit.desired_width(width));
                    }
                    if let Some((_, error)) = errors.iter().find(|(f, _)| *f == field) {
                        ui.label(
                            egui::RichText::new(error)
                                .small()
                                .color(egui::Color32::LIGHT_RED),
                        );
                    }
                });
            });
        };
        for field in [Field::Title, Field::Artist, Field::Album] {
            field_block(ui, field, width);
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            field_block(ui, Field::Year, SHORT_FIELD);
            field_block(ui, Field::Track, SHORT_FIELD);
            let rest = (width - 2.0 * SHORT_FIELD - 2.0 * 12.0).max(SHORT_FIELD);
            field_block(ui, Field::Genre, rest);
        });
        field_block(ui, Field::Comment, width);
    }

    fn show_cover(&mut self, ui: &mut egui::Ui, loaded: &Loaded, muted: egui::Color32) {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.label(egui::RichText::new("Cover").color(muted));
        if self.texture.is_none() {
            self.texture = self
                .form
                .cover()
                .and_then(|cover| cover_view(ui.ctx(), cover));
        }
        let placeholder = if self.form.cover().is_some() {
            tr!("Bild nicht darstellbar", "Image cannot be shown")
        } else {
            tr!("Kein Cover", "No cover")
        };
        paint_cover(ui, self.texture.as_ref(), COVER_BOX, placeholder, muted);
        if let (Some(view), Some(cover)) = (&self.texture, self.form.cover()) {
            ui.label(
                egui::RichText::new(view.describe(cover))
                    .small()
                    .color(muted),
            );
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let half = egui::vec2((COVER_BOX - 6.0) / 2.0, 0.0);
            if ui
                .add(egui::Button::new(tr!("Bild wählen …", "Choose image …")).min_size(half))
                .clicked()
            {
                self.choose_cover();
            }
            if ui
                .add_enabled(
                    self.form.cover().is_some(),
                    egui::Button::new(tr!("Entfernen", "Remove")).min_size(half),
                )
                .on_hover_text(tr!(
                    "Entfernt das Cover beim nächsten Speichern.",
                    "Removes the cover at the next save."
                ))
                .clicked()
            {
                app_log::info(Area::Output, "Tag editor: cover marked for removal");
                self.form.set_cover(None);
                self.texture = None;
            }
        });
        if loaded.picture_count() > 1 {
            ui.label(
                egui::RichText::new(trf!(
                    "Die Datei enthält {} Bilder; geändert wird nur das angezeigte.",
                    "The file contains {} images; only the shown one is changed.",
                    loaded.picture_count()
                ))
                .small()
                .color(muted),
            );
        }
    }

    /// Shows the name the file gets when renaming is on.
    fn show_rename_preview(&self, ui: &mut egui::Ui, loaded: &Loaded, muted: egui::Color32) {
        if !self.rename_on_save {
            return;
        }
        let text = match self.rename_stem() {
            None => tr!(
                "Zum Umbenennen Titel und Künstler angeben.",
                "Enter title and artist to rename."
            )
            .to_owned(),
            Some(stem) if rename::already_named(&loaded.path, &stem) => tr!(
                "Der Dateiname passt bereits zu Titel und Künstler.",
                "The file name already matches title and artist."
            )
            .to_owned(),
            Some(stem) => {
                let extension = loaded
                    .path
                    .extension()
                    .map(|ext| format!(".{}", ext.to_string_lossy()))
                    .unwrap_or_default();
                trf!(
                    "Neuer Name beim Speichern: {stem}{extension}",
                    "New name when saving: {stem}{extension}"
                )
            }
        };
        ui.add(egui::Label::new(egui::RichText::new(text).color(muted)).truncate());
    }

    /// Play button, position slider and volume for the open file.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui row from left to right; parts would only pass state around"
    )]
    fn show_transport(
        &mut self,
        ui: &mut egui::Ui,
        loaded: &Loaded,
        recording: bool,
        saving: bool,
        muted: egui::Color32,
    ) {
        if recording {
            self.stop_playback("recording running");
        }
        let status = self
            .player
            .as_ref()
            .filter(|player| player.path() == loaded.path)
            .map(Player::status);
        let playing = status
            .as_ref()
            .is_some_and(|status| matches!(status.state, PlayState::Playing | PlayState::Opening));
        if playing {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        let height = 36.0;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let enabled = !recording && !saving;
                let button = ui
                    .add_enabled(
                        enabled,
                        egui::Button::new("")
                            .min_size(egui::Vec2::splat(height))
                            .corner_radius(18),
                    )
                    .on_hover_text(if playing {
                        "Pause"
                    } else {
                        tr!("Abspielen", "Play")
                    });
                let button = if recording {
                    button.on_disabled_hover_text(tr!(
                        "Während einer Aufnahme ist das Ausgabegerät stummgeschaltet.",
                        "The output device is muted during a recording."
                    ))
                } else {
                    button
                };
                paint_play_icon(ui, button.rect, playing, enabled);
                if button.clicked() {
                    self.toggle_playback(ui.ctx(), loaded, status.as_ref());
                }
                let position = self
                    .seeking
                    .or_else(|| status.as_ref().map(crate::playback::Status::seconds))
                    .unwrap_or(0.0);
                let length = status.as_ref().and_then(crate::playback::Status::length);
                let time = |seconds: f64| crate::clock_text(seconds);
                ui.label(egui::RichText::new(time(position)).monospace().color(muted));
                // Slim sliders; the global minimum height is meant for buttons.
                ui.spacing_mut().interact_size.y = 18.0;
                let volume_width = 110.0;
                let length_width = 48.0;
                let spacing = ui.spacing().item_spacing.x;
                ui.spacing_mut().slider_width =
                    (ui.available_width() - length_width - volume_width - 3.0 * spacing).max(60.0);
                let mut value = position;
                let can_seek = length.is_some() && enabled;
                let slider = ui.add_enabled(
                    can_seek,
                    egui::Slider::new(&mut value, 0.0..=length.unwrap_or(1.0).max(0.001))
                        .show_value(false),
                );
                if slider.changed() || slider.dragged() {
                    self.seeking = Some(value);
                }
                if !slider.dragged() {
                    if let (Some(target), Some(player), Some(status)) =
                        (self.seeking.take(), &self.player, &status)
                    {
                        app_log::info(
                            Area::Output,
                            format!("Tag editor: jump to {}", crate::clock_text(target)),
                        );
                        player.seek(status.frame_at(target));
                    }
                }
                ui.label(
                    egui::RichText::new(length.map_or_else(|| "-:--".to_owned(), time))
                        .monospace()
                        .color(muted),
                );
                ui.spacing_mut().slider_width = volume_width - 30.0;
                ui.label(egui::RichText::new("Vol.").small().color(muted));
                let mut volume = self.volume.0;
                if ui
                    .add(egui::Slider::new(&mut volume, 0.0..=1.0).show_value(false))
                    .on_hover_text(trf!("Lautstärke {:.0} %", "Volume {:.0} %", volume * 100.0))
                    .changed()
                {
                    self.volume.0 = volume;
                    if let Some(player) = &self.player {
                        player.set_volume(volume);
                    }
                }
            },
        );
        if let Some(crate::playback::Status {
            state: PlayState::Failed(message),
            ..
        }) = &status
        {
            ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_RED));
        }
    }

    fn toggle_playback(
        &mut self,
        ctx: &egui::Context,
        loaded: &Loaded,
        status: Option<&crate::playback::Status>,
    ) {
        match status.map(|status| &status.state) {
            Some(PlayState::Playing) => {
                app_log::info(Area::Output, "Tag editor: playback paused");
                if let Some(player) = &self.player {
                    player.pause();
                }
            }
            Some(PlayState::Paused | PlayState::Ended) => {
                app_log::info(Area::Output, "Tag editor: playback resumed");
                if let Some(player) = &self.player {
                    player.play();
                }
            }
            Some(PlayState::Opening) => {}
            None | Some(PlayState::Failed(_)) => {
                app_log::info(
                    Area::Output,
                    format!("Tag editor: playing {}", file_name(&loaded.path)),
                );
                self.player = None;
                let repaint = ctx.clone();
                self.player = Some(Player::start(&loaded.path, self.volume.0, move || {
                    repaint.request_repaint();
                }));
            }
        }
    }

    /// Buttons at the bottom of the editor card, saving on the right.
    fn show_actions(&mut self, ui: &mut egui::Ui, loaded: &Loaded, saving: bool) {
        let dirty = self.form.is_dirty(&loaded.fields);
        let valid = self.form.errors(&loaded.fields).is_empty();
        let changed = self.form.can_save(&loaded.fields) || (valid && self.rename_pending(loaded));
        let can_save = changed && !saving;
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let save = egui::Button::new(
                    egui::RichText::new(tr!("Speichern", "Save"))
                        .strong()
                        .color(crate::HEADING),
                )
                .fill(ui.visuals().selection.bg_fill)
                .min_size(egui::vec2(120.0, 0.0));
                if ui
                    .add_enabled(can_save, save)
                    .on_hover_text(
                        tr!("Schreibt nur die geänderten Angaben; die Audiodaten bleiben unverändert.", "Writes only the changed details; the audio data stays unchanged."),
                    )
                    .clicked()
                {
                    app_log::info(
                        Area::Output,
                        format!(
                            "Tag editor: saving {} requested",
                            file_name(&loaded.path)
                        ),
                    );
                    self.start_save(ui.ctx());
                }
                if ui
                    .add_enabled(dirty && !saving, egui::Button::new(tr!("Änderungen verwerfen", "Discard changes")))
                    .clicked()
                {
                    app_log::info(Area::Output, "Tag editor: changes discarded");
                    self.form = Form::from_fields(&loaded.fields);
                    self.texture = None;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!saving, egui::Button::new(tr!("Online suchen …", "Search online …")))
                        .on_hover_text(
                            tr!("Sucht Angaben und Cover bei MusicBrainz, bei Ausfall bei iTunes; übernommen wird erst nach Auswahl.", "Searches details and cover at MusicBrainz, at iTunes if that fails; nothing is taken before you choose."),
                        )
                        .clicked()
                    {
                        let text =
                            |field| self.form.fields().get(field).unwrap_or_default().to_owned();
                        self.online =
                            Some(OnlineSearch::new(&text(Field::Title), &text(Field::Artist)));
                    }
                    ui.add_space(8.0);
                    let toggle = ui
                        .add_enabled(
                            !saving,
                            egui::Checkbox::new(&mut self.rename_on_save, tr!("Beim Speichern umbenennen", "Rename when saving")),
                        )
                        .on_hover_text(
                            tr!("Benennt die Datei nach dem Speichern in „Titel - Künstler“ um. Ein belegter Name bekommt eine Nummer, nichts wird überschrieben.", "Renames the file to “Title - Artist” after saving. A name in use gets a number; nothing is overwritten."),
                        );
                    if toggle.changed() {
                        app_log::info(
                            Area::Output,
                            format!(
                                "Tag editor: rename on save {}",
                                if self.rename_on_save { "on" } else { "off" }
                            ),
                        );
                    }
                });
            },
        );
    }
    fn show_discard_prompt(&mut self, ctx: &egui::Context) {
        let Some(path) = self.discard_for.clone() else {
            return;
        };
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::unique("tag_editor_discard")).show(ctx, |ui| {
            ui.set_max_width(440.0);
            ui.heading(tr!("Änderungen verwerfen?", "Discard changes?"));
            ui.label(trf!(
                "Die Änderungen an der geöffneten Datei sind nicht gespeichert. Trotzdem {} öffnen?", "The changes to the open file are not saved. Open {} anyway?",
                file_name(&path)
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(tr!("Abbrechen", "Cancel")).clicked() {
                    choice = Some(false);
                }
                if ui.button(tr!("Verwerfen und öffnen", "Discard and open")).clicked() {
                    choice = Some(true);
                }
            });
        });
        if response.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => {
                self.discard_for = None;
                app_log::info(Area::Output, "Tag editor: unsaved changes discarded");
                self.open(&path);
            }
            Some(false) => self.discard_for = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flac_samples(path: &Path) -> Vec<i32> {
        claxon::FlacReader::open(path)
            .unwrap()
            .samples()
            .map(Result::unwrap)
            .collect()
    }

    /// Lays out a long status between two labels in the bottom-up action area and returns
    /// the free height between them and one text row.
    fn status_gap(saving: bool) -> (f32, f32) {
        let page = TagEditorPage {
            status: Some(("Details taken from MusicBrainz (genre from the recording, cover from the release). Not saved yet; “Discard changes” restores the previous state of every field.".into(), false)),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut measured = (0.0, 0.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                let below = ui.label("New name on saving").rect;
                page.show_status(ui, saving, egui::Color32::GRAY);
                let above = ui.label("above").rect;
                measured = (below.top() - above.bottom(), below.height());
            });
        });
        output.textures_delta.clear();
        measured
    }

    #[test]
    fn a_wrapped_status_does_not_overlap_its_neighbours() {
        for saving in [false, true] {
            let (gap, row) = status_gap(saving);
            // The text needs several lines at 400 points; all of them must fit between the
            // two neighbouring labels.
            assert!(gap >= 3.0 * row, "gap {gap} at row height {row}");
        }
    }

    fn save_and_wait(page: &mut TagEditorPage) -> Option<SavedFile> {
        let ctx = egui::Context::default();
        page.start_save(&ctx);
        let started = std::time::Instant::now();
        while page.saving.is_some() {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            if let Some(saved) = page.poll() {
                return Some(saved);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn saving_with_rename_writes_the_tags_and_renames_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tag_editor/sine.flac");
        let source = dir.path().join("Recording 1.flac");
        std::fs::copy(&fixture, &source).unwrap();
        // The plain name is taken; the file must get ‘(2)’.
        std::fs::write(dir.path().join("Vogue - AC_DC.flac"), b"other file").unwrap();
        let audio_before = flac_samples(&source);

        let mut page = TagEditorPage::default();
        page.open(&source);
        *page.form.text_mut(Field::Title).unwrap() = "Vogue".into();
        *page.form.text_mut(Field::Artist).unwrap() = "AC/DC".into();
        page.rename_on_save = true;
        let loaded = page.loaded.clone().unwrap();
        assert!(page.rename_pending(&loaded));
        let saved = save_and_wait(&mut page).expect("saved");

        let expected = dir.path().join("Vogue - AC_DC (2).flac");
        assert_eq!(saved.path, expected);
        assert_eq!(saved.previous.as_deref(), Some(source.as_path()));
        assert!(!source.exists());
        assert_eq!(
            std::fs::read(dir.path().join("Vogue - AC_DC.flac")).unwrap(),
            b"other file"
        );
        assert_eq!(flac_samples(&expected), audio_before);
        let reread = super::super::load(&expected).unwrap();
        assert_eq!(reread.fields.get(Field::Title), Some("Vogue"));
        assert_eq!(reread.fields.get(Field::Artist), Some("AC/DC"));
        assert_eq!(page.loaded.as_ref().unwrap().path, expected);

        // Saving again changes nothing: the name already fits.
        let loaded = page.loaded.clone().unwrap();
        assert!(!page.rename_pending(&loaded));
        assert!(!page.form.can_save(&loaded.fields));
    }

    #[test]
    fn rename_alone_is_a_change_that_can_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tag_editor/sine.flac");
        let source = dir.path().join("x.flac");
        std::fs::copy(&fixture, &source).unwrap();
        let bytes = std::fs::read(&source).unwrap();

        let mut page = TagEditorPage::default();
        page.open(&source);
        let loaded = page.loaded.clone().unwrap();
        assert!(!page.form.can_save(&loaded.fields));
        page.rename_on_save = true;
        assert!(page.rename_pending(&loaded));
        let saved = save_and_wait(&mut page).expect("renamed");
        // Title and artist of the fixture.
        let expected = dir.path().join("Test track - Zoë Artist.flac");
        assert_eq!(saved.path, expected);
        assert_eq!(std::fs::read(&expected).unwrap(), bytes, "file unchanged");

        // Without title the rename is not offered.
        *page.form.text_mut(Field::Title).unwrap() = String::new();
        let loaded = page.loaded.clone().unwrap();
        assert!(!page.rename_pending(&loaded));
    }

    #[test]
    fn listing_shows_every_editable_format_below_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut deep = root.to_path_buf();
        for level in 0..=MAX_DEPTH {
            deep.push(format!("e{level}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        let sub = root.join("Playlist");
        std::fs::create_dir_all(&sub).unwrap();
        for name in ["a.wav", "b.FLAC", "c.mp3", "d.m4a", "e.opus", "f.ogg"] {
            std::fs::write(sub.join(name), b"").unwrap();
        }
        for name in [
            "g.txt",
            "h.wav.part",
            "i.tags.part",
            ".flac-1-0.tmp",
            "~converting-1-0.mp3",
            "~konvertierung-1-1.mp3",
        ] {
            std::fs::write(root.join(name), b"").unwrap();
        }
        // A level below the boundary and right on it.
        std::fs::write(deep.parent().unwrap().join("deep.mp3"), b"").unwrap();
        std::fs::write(deep.join("too-deep.mp3"), b"").unwrap();

        let listing = Listing::scan(root);
        assert!(listing.error.is_none());
        let names: Vec<String> = listing
            .files
            .iter()
            .map(|path| relative(root, path).replace('\\', "/"))
            .collect();
        let mut expected: Vec<String> = ["a.wav", "b.FLAC", "c.mp3", "d.m4a", "e.opus", "f.ogg"]
            .iter()
            .map(|name| format!("Playlist/{name}"))
            .collect();
        let deep_path: Vec<String> = (0..MAX_DEPTH).map(|level| format!("e{level}")).collect();
        expected.insert(0, format!("{}/deep.mp3", deep_path.join("/")));
        assert_eq!(names, expected);
    }
}
