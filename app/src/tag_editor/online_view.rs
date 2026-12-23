//! Search online window of the tag editor.

#![forbid(unsafe_code)]

use std::{
    io,
    sync::mpsc::{channel, Receiver, TryRecvError},
};

use eframe::egui;

use super::{
    online::{self, Candidate, Details, Hits, Progress, Source},
    page::{badge, cover_view, paint_cover, CoverView},
};
use crate::app_log::{self, Area};
use crate::{tr, trf};

enum State {
    Idle,
    Searching(Receiver<io::Result<Hits>>),
    Results(Vec<Candidate>),
    Failed(Vec<Candidate>, String),
}

/// Genre and cover of the selected hit, loaded in the background.
enum Preview {
    Loading(Receiver<io::Result<Details>>),
    Ready(Details, Option<CoverView>),
    Failed(String),
}

/// Result of the window.
pub enum Outcome {
    /// The user has chosen a hit; genre and cover are loaded.
    Apply(Box<Candidate>, Details),
    Closed,
}

/// State of the "Online suchen" dialog: query, hits, selected hit and the steps of the latest
/// request.
pub struct OnlineSearch {
    title: String,
    artist: String,
    state: State,
    /// Selected hit and what is known about it so far.
    selected: Option<(Candidate, Preview)>,
    /// Why the hits come from iTunes instead of `MusicBrainz`.
    fallback: Option<String>,
    /// Steps of the latest search or download, shown below the hits.
    activity: Option<Progress>,
}

/// Width of the dialogue in points.
const DIALOG_WIDTH: f32 = 820.0;

/// Width of the preview column in points.
const PREVIEW_WIDTH: f32 = 250.0;

/// Height of the hit list and the preview in points.
const BODY_HEIGHT: f32 = 380.0;

/// Height of the step list below the hits in points.
const STEPS_HEIGHT: f32 = 150.0;

/// Height of one hit in the list in points.
const HIT_HEIGHT: f32 = 48.0;

/// Run `job` in the background and then wake the surface.
fn spawn<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Receiver<io::Result<T>> {
    let (sender, receiver) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        // If the window is already closed or another hit is selected, no one waits for the
        // result anymore.
        let _ = sender.send(job());
        ctx.request_repaint();
    });
    receiver
}

fn received<T>(receiver: &Receiver<io::Result<T>>) -> Option<io::Result<T>> {
    match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err(io::Error::other(tr!(
            "Abruf unerwartet beendet",
            "Request ended unexpectedly"
        )))),
    }
}

impl OnlineSearch {
    /// A window, prefilled with track and artist from the form.
    pub fn new(title: &str, artist: &str) -> Self {
        Self {
            title: title.to_owned(),
            artist: artist.to_owned(),
            state: State::Idle,
            selected: None,
            fallback: None,
            activity: None,
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let State::Searching(receiver) = &self.state {
            match received(receiver) {
                None => {}
                Some(Ok(hits)) => {
                    self.fallback = hits.fallback;
                    self.state = State::Results(hits.candidates);
                }
                Some(Err(error)) => {
                    let message = error.to_string();
                    if let Some(activity) = &self.activity {
                        activity.step(|| {
                            trf!(
                                "Suche fehlgeschlagen: {message}",
                                "Search failed: {message}"
                            )
                        });
                    }
                    self.state = State::Failed(Vec::new(), message);
                }
            }
        }
        if let Some((candidate, preview)) = &mut self.selected {
            if let Preview::Loading(receiver) = preview {
                match received(receiver) {
                    None => {}
                    Some(Ok(details)) => {
                        let view = details
                            .cover
                            .as_ref()
                            .and_then(|cover| cover_view(ctx, cover));
                        app_log::debug(
                            Area::Output,
                            format!(
                                "Tag editor: preview of \"{}\" loaded, cover {}",
                                candidate.title,
                                if view.is_some() { "present" } else { "missing" }
                            ),
                        );
                        *preview = Preview::Ready(details, view);
                    }
                    Some(Err(error)) => {
                        let text = || {
                            trf!(
                                "Genre und Cover nicht geladen: {error}",
                                "Genre and cover not loaded: {error}"
                            )
                        };
                        app_log::info(
                            Area::Output,
                            format!("Tag editor: {}", crate::i18n::in_english(text)),
                        );
                        let message = text();
                        if let Some(activity) = &self.activity {
                            activity.step(text);
                        }
                        *preview = Preview::Failed(message);
                    }
                }
            }
        }
    }

    fn found(&self) -> &[Candidate] {
        match &self.state {
            State::Results(found) | State::Failed(found, _) => found,
            State::Idle | State::Searching(_) => &[],
        }
    }

    /// Selects a hit and starts loading its genre and cover.
    fn select(&mut self, ctx: &egui::Context, candidate: Candidate) {
        app_log::info(
            Area::Output,
            format!(
                "Tag editor: match \"{}\" chosen, loading genre and cover",
                candidate.title
            ),
        );
        let job = candidate.clone();
        let progress = waking_progress(ctx);
        progress.step(|| trf!("Treffer „{}“ gewählt", "Hit “{}” chosen", candidate.title));
        let steps = progress.clone();
        let receiver = spawn(ctx, move || online::details(&job, &steps));
        self.activity = Some(progress);
        self.selected = Some((candidate, Preview::Loading(receiver)));
    }

    /// Entries for the search; `true` if you want to search.
    fn query(&mut self, ui: &mut egui::Ui) -> bool {
        let spacing = 10.0;
        let field = (ui.available_width() - 2.0 * spacing - 110.0) / 2.0;
        let mut search = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            let title = ui.add(
                egui::TextEdit::singleline(&mut self.title)
                    .hint_text(tr!("Titel", "Title"))
                    .desired_width(field),
            );
            let artist = ui.add(
                egui::TextEdit::singleline(&mut self.artist)
                    .hint_text(tr!("Künstler", "Artist"))
                    .desired_width(field),
            );
            let enter = (title.lost_focus() || artist.lost_focus())
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let filled = !self.title.trim().is_empty() || !self.artist.trim().is_empty();
            let clicked = ui
                .add_enabled(
                    filled,
                    egui::Button::new(tr!("Suchen", "Search")).min_size(egui::vec2(110.0, 0.0)),
                )
                .clicked();
            search = filled && (clicked || enter);
        });
        search
    }

    /// Draws the window; `Some` as soon as it is to be closed.
    pub fn show(&mut self, ctx: &egui::Context, muted: egui::Color32) -> Option<Outcome> {
        self.poll(ctx);
        let mut outcome = None;
        let mut search = false;
        let mut chosen = None;
        let mut apply = false;
        let mut retry = false;
        let searching = matches!(self.state, State::Searching(_));
        let response = egui::Modal::new(egui::Id::unique("tag_editor_online")).show(ctx, |ui| {
            ui.set_width(DIALOG_WIDTH);
            ui.label(
                egui::RichText::new(tr!("Online suchen", "Search online"))
                    .size(17.0)
                    .strong()
                    .color(crate::HEADING),
            );
            ui.add_space(6.0);
            ui.add_enabled_ui(!searching, |ui| search = self.query(ui));
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.vertical(|ui| {
                    ui.set_width(DIALOG_WIDTH - PREVIEW_WIDTH - 16.0);
                    ui.set_height(BODY_HEIGHT);
                    chosen = self.show_hits_and_steps(ui, muted);
                });
                ui.vertical(|ui| {
                    ui.set_width(PREVIEW_WIDTH);
                    ui.set_height(BODY_HEIGHT);
                    retry = self.show_preview(ui, muted);
                });
            });
            ui.add_space(8.0);
            let ready = matches!(self.selected, Some((_, Preview::Ready(..))));
            let height = ui.spacing().interact_size.y;
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let take = egui::Button::new(
                        egui::RichText::new(tr!("Übernehmen", "Apply"))
                            .strong()
                            .color(crate::HEADING),
                    )
                    .fill(ui.visuals().selection.bg_fill)
                    .min_size(egui::vec2(120.0, 0.0));
                    apply = ui
                        .add_enabled(ready, take)
                        .on_hover_text(tr!(
                            "Setzt die Angaben ins Formular; gespeichert wird erst dort.",
                            "Puts the details into the form; saving happens there."
                        ))
                        .clicked();
                    if ui.button(tr!("Abbrechen", "Cancel")).clicked() {
                        outcome = Some(Outcome::Closed);
                    }
                },
            );
        });
        if response.should_close() && outcome.is_none() {
            outcome = Some(Outcome::Closed);
        }
        if apply {
            if let Some((candidate, Preview::Ready(details, _))) = self.selected.take() {
                return Some(Outcome::Apply(Box::new(candidate), details));
            }
        }
        if search {
            let (title, artist) = (self.title.clone(), self.artist.clone());
            self.selected = None;
            self.fallback = None;
            let progress = waking_progress(ctx);
            let steps = progress.clone();
            self.state =
                State::Searching(spawn(ctx, move || online::search(&title, &artist, &steps)));
            self.activity = Some(progress);
        } else if let Some(candidate) = chosen {
            self.select(ctx, candidate);
        } else if retry {
            if let Some((candidate, _)) = self.selected.take() {
                app_log::info(
                    Area::Output,
                    format!(
                        "Tag editor: loading genre and cover of \"{}\" again",
                        candidate.title
                    ),
                );
                self.select(ctx, candidate);
            }
        }
        outcome
    }

    /// Hit list with the steps of the latest request below it; returns the hit clicked in
    /// this frame.
    fn show_hits_and_steps(&self, ui: &mut egui::Ui, muted: egui::Color32) -> Option<Candidate> {
        let list = if self.activity.is_some() {
            BODY_HEIGHT - STEPS_HEIGHT
        } else {
            BODY_HEIGHT
        };
        let chosen = ui
            .allocate_ui(egui::vec2(ui.available_width(), list), |ui| {
                ui.set_height(list);
                self.show_hits(ui, muted)
            })
            .inner;
        if let Some(activity) = &self.activity {
            let running = matches!(self.state, State::Searching(_))
                || matches!(self.selected, Some((_, Preview::Loading(_))));
            show_steps(ui, activity, running, muted);
        }
        chosen
    }

    /// Hit list; returns the hit clicked in this frame.
    fn show_hits(&self, ui: &mut egui::Ui, muted: egui::Color32) -> Option<Candidate> {
        match &self.state {
            State::Searching(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr!("Suche läuft …", "Searching …"));
                });
                return None;
            }
            State::Failed(_, error) => {
                ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            }
            State::Results(found) if found.is_empty() => {
                ui.label(egui::RichText::new(tr!("Keine Treffer.", "No hits.")).color(muted));
                return None;
            }
            State::Idle => {
                ui.label(
                    egui::RichText::new(tr!(
                        "Titel oder Künstler eingeben und suchen.",
                        "Enter title or artist and search."
                    ))
                    .color(muted),
                );
                return None;
            }
            State::Results(_) => {}
        }
        if let Some(reason) = &self.fallback {
            ui.label(
                egui::RichText::new(trf!(
                    "MusicBrainz nicht verfügbar ({reason}). Treffer von iTunes.",
                    "MusicBrainz not available ({reason}). Hits from iTunes."
                ))
                .small()
                .color(crate::GAP_COLOR),
            );
            ui.add_space(4.0);
        }
        let found = self.found();
        if found.is_empty() {
            return None;
        }
        let current = self.selected.as_ref().map(|(candidate, _)| candidate);
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("tag_editor_online_results")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for candidate in found {
                    let selected = current == Some(candidate);
                    if hit_row(ui, candidate, selected, muted).clicked() && !selected {
                        chosen = Some(candidate.clone());
                    }
                }
            });
        chosen
    }

    /// Preview of the selected hit; `true` when genre and cover should be loaded again.
    fn show_preview(&self, ui: &mut egui::Ui, muted: egui::Color32) -> bool {
        let mut retry = false;
        let Some((candidate, preview)) = &self.selected else {
            paint_cover(
                ui,
                None,
                PREVIEW_WIDTH,
                tr!("Kein Treffer gewählt", "No hit chosen"),
                muted,
            );
            ui.label(
                egui::RichText::new(tr!(
                    "Treffer links wählen, um Cover und Angaben zu sehen.",
                    "Choose a hit on the left to see cover and details."
                ))
                .small()
                .color(muted),
            );
            return false;
        };
        match preview {
            Preview::Loading(_) => {
                paint_cover(
                    ui,
                    None,
                    PREVIEW_WIDTH,
                    tr!("Wird geladen …", "Loading …"),
                    muted,
                );
            }
            Preview::Ready(details, view) => {
                let placeholder = if details.cover.is_some() {
                    tr!("Bild nicht darstellbar", "Image cannot be shown")
                } else {
                    tr!("Kein Cover gefunden", "No cover found")
                };
                paint_cover(ui, view.as_ref(), PREVIEW_WIDTH, placeholder, muted);
                if let (Some(view), Some(cover)) = (view, &details.cover) {
                    ui.label(
                        egui::RichText::new(view.describe(cover))
                            .small()
                            .color(muted),
                    );
                } else {
                    retry = ui
                        .small_button(tr!("Cover erneut laden", "Load cover again"))
                        .on_hover_text(tr!(
                            "Fragt Genre und Cover dieses Treffers noch einmal ab.",
                            "Asks for genre and cover of this hit again."
                        ))
                        .clicked();
                }
            }
            Preview::Failed(error) => {
                paint_cover(
                    ui,
                    None,
                    PREVIEW_WIDTH,
                    tr!("Nicht geladen", "Not loaded"),
                    muted,
                );
                ui.horizontal(|ui| {
                    retry = ui
                        .small_button(tr!("Erneut versuchen", "Try again"))
                        .on_hover_text(tr!(
                            "Fragt Genre und Cover dieses Treffers noch einmal ab.",
                            "Asks for genre and cover of this hit again."
                        ))
                        .clicked();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(tr!("Nicht geladen", "Not loaded"))
                                .small()
                                .color(egui::Color32::LIGHT_RED),
                        )
                        .truncate(),
                    )
                    .on_hover_text(error);
                });
            }
        }
        ui.add_space(4.0);
        Self::show_preview_fields(ui, candidate, preview, muted);
        retry
    }

    /// Text details of the selected hit below its cover.
    fn show_preview_fields(
        ui: &mut egui::Ui,
        candidate: &Candidate,
        preview: &Preview,
        muted: egui::Color32,
    ) {
        let genre = match preview {
            Preview::Ready(details, _) => details.genre.as_ref().map_or_else(
                || "–".to_owned(),
                |(name, source)| format!("{name} ({source})"),
            ),
            Preview::Loading(_) | Preview::Failed(_) => "…".to_owned(),
        };
        // Text rows only; the global minimum height is meant for controls.
        ui.spacing_mut().interact_size.y = 0.0;
        egui::Grid::new("tag_editor_online_preview")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for (label, value) in [
                    (tr!("Titel", "Title"), candidate.title.as_str()),
                    (tr!("Künstler", "Artist"), candidate.artist.as_str()),
                    ("Album", candidate.album.as_deref().unwrap_or("–")),
                    (
                        tr!("Jahr", "Year"),
                        candidate.year.as_deref().unwrap_or("–"),
                    ),
                    ("Track", candidate.track.as_deref().unwrap_or("–")),
                    ("Genre", genre.as_str()),
                ] {
                    ui.label(egui::RichText::new(label).color(muted));
                    ui.add(egui::Label::new(value).truncate());
                    ui.end_row();
                }
            });
    }
}

/// Progress whose new steps repaint the window.
fn waking_progress(ctx: &egui::Context) -> Progress {
    let ctx = ctx.clone();
    Progress::new(move || ctx.request_repaint())
}

/// Steps of the latest search or download, oldest first. While it runs, the newest step gets
/// a spinner; the list scrolls along with new steps.
fn show_steps(ui: &mut egui::Ui, progress: &Progress, running: bool, muted: egui::Color32) {
    let steps = progress.steps();
    ui.add_space(6.0);
    ui.separator();
    ui.label(
        egui::RichText::new(tr!("Ablauf", "Steps"))
            .strong()
            .color(muted),
    );
    egui::ScrollArea::vertical()
        .id_salt("tag_editor_online_steps")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            // Text rows only; the app's minimum height of 34 points is meant
            // for controls and left a blank line between the steps.
            ui.spacing_mut().interact_size.y = 0.0;
            let last = steps.len().saturating_sub(1);
            for (index, step) in steps.iter().enumerate() {
                let current = running && index == last;
                ui.horizontal(|ui| {
                    if current {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                    let text = egui::RichText::new(step);
                    let text = if current { text } else { text.color(muted) };
                    ui.add(egui::Label::new(text).truncate())
                        .on_hover_text(step);
                });
            }
        });
}

/// One hit: Title and match on the first line, artist, album and year below.
fn hit_row(
    ui: &mut egui::Ui,
    candidate: &Candidate,
    selected: bool,
    muted: egui::Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), HIT_HEIGHT),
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
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(10.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let label = match candidate.source {
        Source::MusicBrainz => format!("{} %", candidate.score),
        Source::Itunes => Source::Itunes.label().to_owned(),
    };
    badge(
        &mut row,
        &label,
        if selected { crate::HEADING } else { muted },
    );
    row.add_space(4.0);
    row.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let content = ui.text_style_height(&egui::TextStyle::Body)
            + 1.0
            + ui.text_style_height(&egui::TextStyle::Small);
        ui.add_space(((HIT_HEIGHT - content) / 2.0).max(0.0));
        let title_color = if selected {
            crate::HEADING
        } else {
            ui.visuals().text_color()
        };
        ui.add(
            egui::Label::new(egui::RichText::new(&candidate.title).color(title_color))
                .truncate()
                .selectable(false),
        );
        let mut line = candidate.artist.clone();
        for part in [&candidate.album, &candidate.year].into_iter().flatten() {
            if !line.is_empty() {
                line.push_str(" · ");
            }
            line.push_str(part);
        }
        ui.add(
            egui::Label::new(egui::RichText::new(line).small().color(muted))
                .truncate()
                .selectable(false),
        );
    });
    response
}
