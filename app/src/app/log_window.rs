//! Separate log window with its title bar, resize border and message list.

#![forbid(unsafe_code)]

use crate::{
    app_log, icon, log_color, tr, trf, AudioLibraryApp, ACCENT, BACKGROUND, CAPTION_ICONS,
    LOG_FOLLOW_RESUME_SECS, MUTED, SIDEBAR, SURFACE,
};
use eframe::egui;

impl AudioLibraryApp {
    /// Own operating system window so that the log remains visible next to the embedded web
    /// view; an egui window would lie behind it.
    pub(crate) fn render_log_window(&mut self, ctx: &egui::Context) {
        let book = &mut self.logbook;
        let level = |pinned| {
            if pinned {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }
        };
        let close = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("protokoll"),
            egui::ViewportBuilder::default()
                .with_title(tr!("Protokoll", "Log"))
                .with_inner_size([980.0, 560.0])
                .with_min_inner_size([320.0, 180.0])
                .with_decorations(false)
                .with_window_level(level(book.pinned)),
            |ui, class| {
                if class != egui::ViewportClass::EmbeddedWindow {
                    Self::render_log_title_bar(ui, &mut book.pinned, level);
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::default()
                            .fill(BACKGROUND)
                            .inner_margin(egui::Margin::same(12)),
                    )
                    .show(ui, |ui| Self::render_log(ui, book));
                if class != egui::ViewportClass::EmbeddedWindow
                    && ui.input(|input| input.viewport().maximized != Some(true))
                {
                    Self::render_log_resize_border(ui);
                }
                ui.ctx().input(|input| input.viewport().close_requested())
            },
        );
        if close {
            self.logbook.open = false;
            app_log::debug(app_log::Area::App, "Log window closed");
        }
    }

    fn render_log_resize_border(ui: &egui::Ui) {
        use egui::viewport::ResizeDirection::{
            East, North, NorthEast, NorthWest, South, SouthEast, SouthWest, West,
        };
        use egui::CursorIcon::{ResizeHorizontal, ResizeNeSw, ResizeNwSe, ResizeVertical};

        let rect = ui.ctx().viewport_rect();
        let border = 6.0;
        let [left, right, top, bottom] = [rect.left(), rect.right(), rect.top(), rect.bottom()];
        let (inner_left, inner_right) = (left + border, right - border);
        let (inner_top, inner_bottom) = (top + border, bottom - border);
        let regions = [
            ([left, top], [inner_left, inner_top], NorthWest, ResizeNwSe),
            (
                [inner_left, top],
                [inner_right, inner_top],
                North,
                ResizeVertical,
            ),
            (
                [inner_right, top],
                [right, inner_top],
                NorthEast,
                ResizeNeSw,
            ),
            (
                [left, inner_top],
                [inner_left, inner_bottom],
                West,
                ResizeHorizontal,
            ),
            (
                [inner_right, inner_top],
                [right, inner_bottom],
                East,
                ResizeHorizontal,
            ),
            (
                [left, inner_bottom],
                [inner_left, bottom],
                SouthWest,
                ResizeNeSw,
            ),
            (
                [inner_left, inner_bottom],
                [inner_right, bottom],
                South,
                ResizeVertical,
            ),
            (
                [inner_right, inner_bottom],
                [right, bottom],
                SouthEast,
                ResizeNwSe,
            ),
        ];
        for (index, (min, max, direction, cursor)) in regions.into_iter().enumerate() {
            let edge = ui.interact(
                egui::Rect::from_min_max(min.into(), max.into()),
                ui.scope_id().with(("log_resize", index)),
                egui::Sense::drag(),
            );
            if edge
                .on_hover_cursor(cursor)
                .drag_started_by(egui::PointerButton::Primary)
            {
                // egui-winit passes on BeginResize to Window::drag_resize_window.
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
                app_log::debug(app_log::Area::App, "Log window: resizing started");
            }
        }
    }

    /// Title bar of the log window with its caption buttons; `pinned` keeps the window in
    /// front, `level` maps that choice to the window level.
    pub(crate) fn render_log_title_bar(
        ui: &mut egui::Ui,
        pinned: &mut bool,
        level: impl Fn(bool) -> egui::WindowLevel,
    ) {
        egui::Panel::top("log_title_bar")
            .exact_size(32.0)
            .frame(egui::Frame::default().fill(SIDEBAR))
            .show(ui, |ui| {
                let maximized = ui.input(|input| input.viewport().maximized.unwrap_or(false));
                let ctx = ui.ctx().clone();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let send = |command| ctx.send_viewport_cmd(command);
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if Self::log_caption_button(
                        ui,
                        icon::CLOSE,
                        "×",
                        tr!("Schließen", "Close"),
                        None,
                        true,
                    )
                    .clicked()
                    {
                        send(egui::ViewportCommand::Close);
                    }
                    let (symbol, fallback, hint) = if maximized {
                        (icon::RESTORE, "❐", tr!("Wiederherstellen", "Restore"))
                    } else {
                        (icon::MAXIMIZE, "□", tr!("Maximieren", "Maximise"))
                    };
                    if Self::log_caption_button(ui, symbol, fallback, hint, None, false).clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    }
                    if Self::log_caption_button(
                        ui,
                        icon::MINIMIZE,
                        "−",
                        tr!("Minimieren", "Minimise"),
                        None,
                        false,
                    )
                    .clicked()
                    {
                        send(egui::ViewportCommand::Minimized(true));
                    }
                    let hint = if *pinned {
                        tr!("Anheften lösen", "Unpin")
                    } else {
                        tr!("Immer im Vordergrund", "Always on top")
                    };
                    let symbol = if *pinned { icon::UNPIN } else { icon::PIN };
                    if Self::log_caption_button(ui, symbol, "•", hint, Some(*pinned), false)
                        .clicked()
                    {
                        *pinned = !*pinned;
                        send(egui::ViewportCommand::WindowLevel(level(*pinned)));
                    }
                    let title =
                        ui.allocate_response(ui.available_size(), egui::Sense::click_and_drag());
                    ui.painter().text(
                        title.rect.left_center() + egui::vec2(12.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        tr!("Protokoll", "Log"),
                        egui::TextStyle::Body.resolve(ui.style()),
                        ui.visuals().text_color(),
                    );
                    if title.double_clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    } else if title.drag_started_by(egui::PointerButton::Primary) {
                        send(egui::ViewportCommand::StartDrag);
                    }
                });
            });
    }

    fn log_caption_button(
        ui: &mut egui::Ui,
        symbol: &str,
        fallback: &str,
        label: &str,
        selected: Option<bool>,
        close: bool,
    ) -> egui::Response {
        let response = ui.allocate_response(egui::vec2(46.0, 32.0), egui::Sense::click());
        response.widget_info(|| match selected {
            Some(value) => egui::WidgetInfo::selected(egui::Role::CheckBox, true, value, label),
            None => egui::WidgetInfo::labeled(egui::Role::Button, true, label),
        });
        if response.hovered() || response.has_focus() {
            let fill = if close {
                egui::Color32::from_rgb(196, 43, 28)
            } else {
                SURFACE
            };
            ui.painter().rect_filled(response.rect, 0, fill);
        }
        let system_icons = ui.data(|data| data.get_temp::<bool>(egui::Id::unique(CAPTION_ICONS)));
        let (text, font) = if system_icons == Some(true) {
            (
                symbol,
                egui::FontId::new(
                    icon::CAPTION_SIZE,
                    egui::FontFamily::Name(CAPTION_ICONS.into()),
                ),
            )
        } else {
            (fallback, egui::FontId::proportional(14.0))
        };
        let color = if selected == Some(true) {
            ACCENT
        } else {
            ui.visuals().text_color()
        };
        ui.painter().text(
            response.rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            font,
            color,
        );
        response.on_hover_text(label)
    }

    /// Filter bar and message list of the log window. Following is turned off by scrolling
    /// and turned on again after `LOG_FOLLOW_RESUME_SECS` without input.
    #[expect(
        clippy::too_many_lines,
        reason = "Builds one egui view from top to bottom; parts would only pass state around"
    )]
    pub(crate) fn render_log(ui: &mut egui::Ui, book: &mut app_log::Logbook) {
        // Read before the ScrollArea: it consumes the mouse wheel movement.
        let (now, operated) = ui.input(|input| {
            (
                input.time,
                input.pointer.any_down() || input.smooth_scroll_delta() != egui::Vec2::ZERO,
            )
        });
        if let Some(paused_at) = book.follow_paused_at {
            let paused_at = if operated { now } else { paused_at };
            let idle = now - paused_at;
            if idle >= LOG_FOLLOW_RESUME_SECS {
                book.follow = true;
                book.follow_paused_at = None;
                app_log::debug(
                    app_log::Area::App,
                    "Log: following switched on again after 10 s without input",
                );
            } else {
                book.follow_paused_at = Some(paused_at);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        LOG_FOLLOW_RESUME_SECS - idle,
                    ));
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut book.show_info, "INFO");
            ui.checkbox(&mut book.show_debug, "DEBUG");
            ui.add_space(8.0);
            egui::ComboBox::from_id_salt("log_area")
                .selected_text(book.area.map_or(
                    tr!("Alle Bereiche", "All areas"),
                    app_log::Area::screen_label,
                ))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut book.area, None, tr!("Alle Bereiche", "All areas"));
                    for area in app_log::Area::ALL {
                        ui.selectable_value(&mut book.area, Some(area), area.screen_label());
                    }
                });
            ui.add_space(8.0);
            if ui
                .checkbox(&mut book.follow, tr!("Mitlaufen", "Follow"))
                .changed()
            {
                // Hand switched: no return after the waiting period has expired.
                book.follow_paused_at = None;
            }
            if ui
                .button(tr!("Kopieren", "Copy"))
                .on_hover_text(tr!(
                    "Kopiert die angezeigten Meldungen in die Zwischenablage.",
                    "Copies the shown messages to the clipboard."
                ))
                .clicked()
            {
                ui.ctx().copy_text(book.visible_text(app_log::local_clock));
            }
            if ui.button(tr!("Leeren", "Clear")).clicked() {
                book.clear();
            }
            ui.label(
                egui::RichText::new(trf!(
                    "{} von {} Meldungen",
                    "{} of {} messages",
                    book.visible().count(),
                    book.len()
                ))
                .color(MUTED),
            );
        });
        ui.separator();
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let mut layout = egui::text::LayoutJob::default();
        for entry in book.visible() {
            let color = log_color(entry.level);
            if !layout.text.is_empty() {
                layout.append("\n", 0.0, egui::TextFormat::simple(font.clone(), color));
            }
            layout.append(
                &app_log::line(entry, app_log::local_clock),
                0.0,
                egui::TextFormat::simple(font.clone(), color),
            );
        }
        // Long messages change at the window width; therefore, it is only scrolled
        // vertically.
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        // The latest message is at the top; running keeps the view there.
        if book.follow {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let scrolled = scroll.show(ui, |ui| {
            let id = ui.make_persistent_id("log_text");
            let layout_id = id.with("layout");
            let selection = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .filter(|range| !range.is_empty());
            let selecting = selection.is_some();
            // New messages are listed above. As long as text is marked, the selection must
            // point to the same text version.
            let layout = if selecting {
                ui.data_mut(|data| {
                    data.get_temp::<std::sync::Arc<egui::text::LayoutJob>>(layout_id)
                })
            } else {
                None
            }
            .unwrap_or_else(|| std::sync::Arc::new(layout));
            ui.data_mut(|data| data.insert_temp(layout_id, layout.clone()));
            let text = layout.text.as_str();
            let mut read_only = text;
            let mut layouter = |ui: &egui::Ui, _: &dyn egui::TextBuffer, wrap_width: f32| {
                let mut job = (*layout).clone();
                job.wrap.max_width = wrap_width;
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            let mut output = egui::TextEdit::multiline(&mut read_only)
                .id(id)
                .font(egui::TextStyle::Monospace)
                .frame(egui::Frame::NONE)
                .desired_rows(1)
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter)
                .show(ui);
            // egui 0.38 sets the selection to the pointer position
            // (`TextCursorState::pointer_interaction` checks `any_pressed`) at the press of
            // the mouse, i.e. also when pressing the right button. However, the right click
            // counts only when letting go, so the selection is restored here.
            let secondary_press =
                ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary));
            if let Some(range) = selection.filter(|_| secondary_press && output.response.hovered())
            {
                output.state.cursor.set_char_range(Some(range));
                output.state.clone().store(ui.ctx(), output.response.id);
                ui.ctx().request_repaint();
            }
            if let Some(range) = output
                .cursor_range
                .filter(|range| output.response.secondary_clicked() && !range.is_empty())
            {
                let copied = range.slice_str(text);
                ui.ctx().copy_text(copied.to_owned());
                app_log::info(
                    app_log::Area::App,
                    format!(
                        "Log: selection copied by right click ({} characters).",
                        copied.chars().count()
                    ),
                );
                output.state.cursor.set_char_range(None);
                output.state.store(ui.ctx(), output.response.id);
                ui.ctx().request_repaint();
            }
        });
        // The fixed position is valid only at the beginning of the picture; the mouse wheel
        // and rolling beams move it only at the end of the ScrollArea (egui 0.38,
        // `Prepared::end`). Without switching off, the view in the next image jumps back to
        // the beginning.
        if book.follow && scrolled.state.clamped_offset().y > 0.5 {
            book.follow = false;
            book.follow_paused_at = Some(now);
            app_log::debug(
                app_log::Area::App,
                "Log: following switched off by scrolling",
            );
        }
    }
}
