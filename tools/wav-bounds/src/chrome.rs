//! Fensterrahmen und Erscheinungsbild: dunkles Farbschema im Stil von
//! Windows 11, Systemschriften, goldene Titelleiste mit eigenen
//! Fensterschaltflaechen und Randbereiche zum Aendern der Groesse.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Vec2};

/// Fensterhintergrund.
pub const BACKGROUND: Color32 = Color32::from_rgb(32, 32, 32);
/// Seitenleiste.
pub const SIDEBAR: Color32 = Color32::from_rgb(28, 28, 28);
/// Flaeche einer Karte.
pub const CARD: Color32 = Color32::from_rgb(43, 43, 43);
/// Rand einer Karte.
pub const CARD_STROKE: Color32 = Color32::from_rgb(54, 54, 54);
/// Normaler Text.
pub const TEXT: Color32 = Color32::from_rgb(255, 255, 255);
/// Zweitrangiger Text.
pub const MUTED: Color32 = Color32::from_rgb(157, 157, 157);
/// Akzentfarbe fuer Auswahl, Regler und Markierungen.
pub const ACCENT: Color32 = Color32::from_rgb(96, 205, 255);
/// Hinweise auf Fehler.
pub const CRITICAL: Color32 = Color32::from_rgb(255, 153, 164);

const GOLD: Color32 = Color32::from_rgb(212, 175, 55);
const GOLD_HOVER: Color32 = Color32::from_rgb(190, 154, 40);
const GOLD_TEXT: Color32 = Color32::from_rgb(32, 26, 8);
const CLOSE_HOVER: Color32 = Color32::from_rgb(196, 43, 28);

/// Hoehe der Titelleiste.
const TITLE_HEIGHT: f32 = 32.0;
/// Breite des Randbereichs, an dem sich die Fenstergroesse aendern laesst.
const RESIZE_BORDER: f32 = 6.0;

/// Schriftfamilie fuer Ueberschriften.
pub const SEMIBOLD: &str = "semibold";
const ICONS: &str = "caption_icons";

/// Merkt sich, ob die Symbolschrift fuer die Fensterschaltflaechen geladen
/// werden konnte.
#[derive(Debug, Clone, Copy)]
pub struct Chrome {
    icons: bool,
}

fn system_font(names: &[&str]) -> Option<Vec<u8>> {
    let fonts = std::path::PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
    names
        .iter()
        .find_map(|name| std::fs::read(fonts.join(name)).ok())
}

/// Setzt eine Schrift an die erste Stelle ihrer Familie.
fn add_font(fonts: &mut egui::FontDefinitions, name: &str, bytes: Vec<u8>, family: FontFamily) {
    fonts.font_data.insert(
        name.to_owned(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    fonts
        .families
        .entry(family)
        .or_default()
        .insert(0, name.to_owned());
}

/// Laedt die Windows-Schriften und setzt das Farbschema. Fehlt eine Schrift,
/// bleibt die mitgelieferte Schrift von egui in Gebrauch.
pub fn configure(ctx: &egui::Context) -> Chrome {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = system_font(&["segoeui.ttf"]) {
        add_font(&mut fonts, "segoe_ui", bytes, FontFamily::Proportional);
    }
    if let Some(bytes) = system_font(&["consola.ttf"]) {
        add_font(&mut fonts, "consolas", bytes, FontFamily::Monospace);
    }
    // Die Familie gibt es immer, notfalls nur mit den normalen Schriften,
    // damit eine Verwendung nie auf eine unbekannte Familie trifft.
    let proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), proportional);
    if let Some(bytes) = system_font(&["seguisb.ttf"]) {
        add_font(
            &mut fonts,
            "segoe_ui_semibold",
            bytes,
            FontFamily::Name(SEMIBOLD.into()),
        );
    }
    // Glyphen der Fensterschaltflaechen: Microsoft Learn, "Segoe Fluent
    // Icons font", Abschnitt Chrome; unter Windows 10 "Segoe MDL2 Assets".
    let icons = system_font(&["SegoeIcons.ttf", "segmdl2.ttf"]);
    let chrome = Chrome {
        icons: icons.is_some(),
    };
    if let Some(bytes) = icons {
        add_font(&mut fonts, ICONS, bytes, FontFamily::Name(ICONS.into()));
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (
            TextStyle::Heading,
            FontId::new(20.0, FontFamily::Name(SEMIBOLD.into())),
        ),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();

    let visuals = &mut style.visuals;
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = SIDEBAR;
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = None;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::BLACK);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_STROKE);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    for (widget, fill, stroke) in [
        (&mut widgets.inactive, 45, 60),
        (&mut widgets.hovered, 50, 70),
        (&mut widgets.active, 40, 60),
        (&mut widgets.open, 45, 60),
    ] {
        widget.bg_fill = Color32::from_gray(fill);
        widget.weak_bg_fill = Color32::from_gray(fill);
        widget.bg_stroke = Stroke::new(1.0, Color32::from_gray(stroke));
        widget.fg_stroke = Stroke::new(1.0, TEXT);
        widget.expansion = 0.0;
    }
    for widget in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(4);
    }

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 5.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.slider_width = 180.0;
    ctx.set_style_of(egui::Theme::Dark, style);
    chrome
}

/// Karte mit Ueberschrift, wie die Einstellungsgruppen unter Windows 11.
pub fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::default()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_STROKE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(
                    egui::RichText::new(title)
                        .size(15.0)
                        .family(FontFamily::Name(SEMIBOLD.into()))
                        .color(TEXT),
                );
                ui.add_space(4.0);
            }
            add(ui)
        })
        .inner
}

impl Chrome {
    /// Zeichnet die goldene Titelleiste mit Titel und Fensterschaltflaechen.
    pub fn title_bar(self, ui: &mut egui::Ui, title: &str) {
        egui::Panel::top("title_bar")
            .exact_size(TITLE_HEIGHT)
            .frame(egui::Frame::default().fill(GOLD))
            .show(ui, |ui| {
                let maximized = ui.input(|input| input.viewport().maximized.unwrap_or(false));
                let ctx = ui.ctx().clone();
                let send = |command| ctx.send_viewport_cmd(command);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if self
                        .button(ui, "\u{e8bb}", "\u{00d7}", "Close", true)
                        .clicked()
                    {
                        send(egui::ViewportCommand::Close);
                    }
                    let (symbol, fallback, hint) = if maximized {
                        ("\u{e923}", "\u{2750}", "Restore")
                    } else {
                        ("\u{e922}", "\u{25a1}", "Maximize")
                    };
                    if self.button(ui, symbol, fallback, hint, false).clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    }
                    if self
                        .button(ui, "\u{e921}", "\u{2212}", "Minimize", false)
                        .clicked()
                    {
                        send(egui::ViewportCommand::Minimized(true));
                    }
                    let drag =
                        ui.allocate_response(ui.available_size(), egui::Sense::click_and_drag());
                    ui.painter().text(
                        drag.rect.left_center() + Vec2::new(14.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        title,
                        FontId::new(13.0, FontFamily::Name(SEMIBOLD.into())),
                        GOLD_TEXT,
                    );
                    if drag.double_clicked() {
                        send(egui::ViewportCommand::Maximized(!maximized));
                    } else if drag.drag_started_by(egui::PointerButton::Primary) {
                        send(egui::ViewportCommand::StartDrag);
                    }
                });
            });
    }

    fn button(
        self,
        ui: &mut egui::Ui,
        symbol: &str,
        fallback: &str,
        label: &str,
        close: bool,
    ) -> egui::Response {
        let response = ui.allocate_response(Vec2::new(46.0, TITLE_HEIGHT), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        let hovered = response.hovered() || response.has_focus();
        if hovered {
            let fill = if close { CLOSE_HOVER } else { GOLD_HOVER };
            ui.painter().rect_filled(response.rect, 0, fill);
        }
        let (text, font) = if self.icons {
            (symbol, FontId::new(10.0, FontFamily::Name(ICONS.into())))
        } else {
            (fallback, FontId::proportional(15.0))
        };
        let color = if hovered && close { TEXT } else { GOLD_TEXT };
        ui.painter().text(
            response.rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            font,
            color,
        );
        response.on_hover_text(label)
    }
}

/// Randbereiche, ueber die sich das rahmenlose Fenster in der Groesse
/// aendern laesst. egui-winit reicht `BeginResize` an
/// `Window::drag_resize_window` weiter.
pub fn resize_border(ui: &egui::Ui) {
    use egui::viewport::ResizeDirection::{
        East, North, NorthEast, NorthWest, South, SouthEast, SouthWest, West,
    };
    use egui::CursorIcon::{ResizeHorizontal, ResizeNeSw, ResizeNwSe, ResizeVertical};

    if ui.input(|input| input.viewport().maximized == Some(true)) {
        return;
    }
    let rect = ui.ctx().viewport_rect();
    let [left, right, top, bottom] = [rect.left(), rect.right(), rect.top(), rect.bottom()];
    let (inner_left, inner_right) = (left + RESIZE_BORDER, right - RESIZE_BORDER);
    let (inner_top, inner_bottom) = (top + RESIZE_BORDER, bottom - RESIZE_BORDER);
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
            ui.scope_id().with(("resize_border", index)),
            egui::Sense::drag(),
        );
        if edge
            .on_hover_cursor(cursor)
            .drag_started_by(egui::PointerButton::Primary)
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
    }
}

const RAIL: Color32 = Color32::from_rgb(110, 110, 110);
const THUMB: Color32 = Color32::from_rgb(69, 69, 69);
const THUMB_RING: Color32 = Color32::from_rgb(88, 88, 88);
const SLIDER_HEIGHT: f32 = 22.0;
const RAIL_HEIGHT: f32 = 4.0;
const THUMB_RADIUS: f32 = 9.0;

/// Schlanker Regler im Stil von Windows 11 mit Eingabefeld fuer den Wert.
/// Pfeiltasten verschieben den Wert um einen Schritt, solange der Regler
/// den Fokus hat.
pub fn slider<Num: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut Num,
    range: std::ops::RangeInclusive<Num>,
    suffix: &str,
) -> egui::Response {
    let (low, high) = (range.start().to_f64(), range.end().to_f64());
    let span = (high - low).max(f64::EPSILON);
    ui.horizontal(|ui| {
        let width = ui.spacing().slider_width;
        let (rect, mut response) = ui.allocate_exact_size(
            Vec2::new(width, SLIDER_HEIGHT),
            egui::Sense::click_and_drag(),
        );
        let left = rect.left() + THUMB_RADIUS;
        let right = rect.right() - THUMB_RADIUS;
        let mut current = value.to_f64().clamp(low, high);

        if let Some(pointer) = response.interact_pointer_pos() {
            let share = f64::from(((pointer.x - left) / (right - left)).clamp(0.0, 1.0));
            current = low + share * span;
            response.request_focus();
        }
        if response.has_focus() {
            let step = if Num::INTEGRAL { 1.0 } else { span / 100.0 };
            let (minus, plus) = ui.input(|input| {
                (
                    input.key_pressed(egui::Key::ArrowLeft)
                        || input.key_pressed(egui::Key::ArrowDown),
                    input.key_pressed(egui::Key::ArrowRight)
                        || input.key_pressed(egui::Key::ArrowUp),
                )
            });
            if minus {
                current -= step;
            }
            if plus {
                current += step;
            }
        }
        if Num::INTEGRAL {
            current = current.round();
        }
        let next = Num::from_f64(current.clamp(low, high));
        if next != *value {
            *value = next;
            response.mark_changed();
        }

        let share = ((value.to_f64() - low) / span).clamp(0.0, 1.0) as f32;
        let x = left + share * (right - left);
        let y = rect.center().y;
        let painter = ui.painter();
        let rail = egui::Rect::from_min_max(
            egui::pos2(left, y - RAIL_HEIGHT / 2.0),
            egui::pos2(right, y + RAIL_HEIGHT / 2.0),
        );
        painter.rect_filled(rail, RAIL_HEIGHT / 2.0, RAIL);
        painter.rect_filled(
            egui::Rect::from_min_max(rail.min, egui::pos2(x, rail.max.y)),
            RAIL_HEIGHT / 2.0,
            ACCENT,
        );
        let center = egui::pos2(x, y);
        painter.circle(center, THUMB_RADIUS, THUMB, Stroke::new(1.0, THUMB_RING));
        // Der Punkt waechst bei Beruehrung und schrumpft beim Ziehen.
        let dot = if response.is_pointer_button_down_on() {
            4.0
        } else if response.hovered() || response.has_focus() {
            6.0
        } else {
            5.0
        };
        painter.circle_filled(center, dot, ACCENT);

        let mut field = egui::DragValue::new(value)
            .range(range)
            .suffix(suffix)
            .speed(span / 200.0);
        if !Num::INTEGRAL {
            field = field.fixed_decimals(0);
        }
        if ui.add(field).changed() {
            response.mark_changed();
        }
        response
    })
    .inner
}
