//! Pegelanzeige der laufenden oder zuletzt beendeten Aufnahme: Wellenform
//! des Titels mit Abspielposition, Zeitraster und roten Linien an
//! Fehlerstellen, daneben ein Stereo-Aussteuerungsmesser in dBFS. Grundlage
//! sind die Pegel der Blöcke, die tatsächlich in die Datei geschrieben wurden.

use std::time::{Duration, Instant};

use eframe::egui;

use crate::process_capture::{levels::BLOCK_FRAMES, Gap, Level, SAMPLE_RATE};

/// Untere Grenze der Skala des Aussteuerungsmessers.
const FLOOR_DB: f32 = -70.0;
/// Rücklauf der Anzeige, wie bei digitalen Spitzenmessern üblich.
const RELEASE_DB_PER_SECOND: f32 = 20.0;
/// So lange steht die Spitzenmarke.
const HOLD_SECONDS: f32 = 1.5;
/// Höchstens zwei Stunden Blöcke; danach wächst die Liste nicht weiter.
const MAX_BLOCKS: usize = 2 * 60 * 60 * 20;
/// Skalenwerte zwischen den beiden Balken des Messers.
const SCALE: [f32; 5] = [-48.0, -24.0, -12.0, -6.0, 0.0];

const PANEL: egui::Color32 = egui::Color32::from_rgb(20, 25, 32);
const PANEL_EDGE: egui::Color32 = egui::Color32::from_rgb(48, 57, 70);
const WAVE_PEAK: egui::Color32 = egui::Color32::from_rgb(44, 128, 92);
const WAVE_RMS: egui::Color32 = egui::Color32::from_rgb(118, 214, 158);
const SCALE_TEXT: egui::Color32 = egui::Color32::from_rgb(120, 132, 146);
const METER_RED: egui::Color32 = egui::Color32::from_rgb(232, 72, 66);
const METER_TRACK: egui::Color32 = egui::Color32::from_rgb(11, 14, 18);
/// Farben des Messers in dBFS; dazwischen gehen sie weich ineinander über.
const METER_COLORS: [(f32, egui::Color32); 6] = [
    (FLOOR_DB, egui::Color32::from_rgb(26, 112, 84)),
    (-18.0, egui::Color32::from_rgb(70, 196, 130)),
    (-12.0, egui::Color32::from_rgb(176, 206, 92)),
    (-6.0, egui::Color32::from_rgb(238, 186, 72)),
    (-3.0, egui::Color32::from_rgb(238, 122, 62)),
    (0.0, METER_RED),
];
/// Linie an einer Fehlerstelle.
pub const FAULT: egui::Color32 = egui::Color32::from_rgb(255, 48, 48);

/// Pegel und Lücken einer Aufnahme, nach WAV-Frames.
#[derive(Debug, Default)]
pub struct Levels {
    blocks: Vec<Level>,
    gaps: Vec<Gap>,
    /// Ankunft der jüngsten Blöcke; daran misst der Rücklauf des Messers.
    arrived: Option<Instant>,
}

/// Lage des Titels in der WAV: Frame und Titelposition des Titelstarts,
/// dazu der Frame des Titelendes, sobald es bekannt ist.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timebase {
    pub start_frame: u64,
    pub start_seconds: f64,
    pub end_frame: Option<u64>,
}

impl Timebase {
    /// Titelposition eines WAV-Frames; außerhalb des Titels `None`.
    fn seconds(&self, frame: u64) -> Option<f64> {
        let inside = frame >= self.start_frame && self.end_frame.is_none_or(|end| frame < end);
        inside.then(|| {
            self.start_seconds + (frame - self.start_frame) as f64 / f64::from(SAMPLE_RATE)
        })
    }
}

/// Anzeige eines Kanals im Aussteuerungsmesser, dBFS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub level: f32,
    pub hold: f32,
}

/// Pegel aller Blöcke, die in eine Spalte der Wellenform fallen: die
/// höchste Spitze und der Effektivwert über alle Blöcke der Spalte. So
/// bleiben leisere und lautere Stellen auch bei vielen Blöcken je Spalte
/// unterscheidbar.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Column {
    pub peak: [f32; 2],
    pub rms: [f32; 2],
}

impl Levels {
    pub fn add(&mut self, levels: Vec<Level>, now: Instant) {
        if levels.is_empty() {
            return;
        }
        let room = MAX_BLOCKS.saturating_sub(self.blocks.len());
        self.blocks.extend(levels.into_iter().take(room));
        self.arrived = Some(now);
    }

    pub fn add_gap(&mut self, gap: Gap) {
        self.gaps.push(gap);
    }

    /// Alle gemeldeten Lücken in Frames der Aufnahme.
    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }

    /// Alle Lücken sind gefüllt; die Linien entfallen.
    pub fn clear_gaps(&mut self) {
        self.gaps.clear();
    }

    /// Höchste Spitze des ganzen Titels je Kanal, für die stehende Anzeige.
    fn title_peak(&self, base: Option<&Timebase>) -> [Reading; 2] {
        let mut peak = [0.0_f32; 2];
        if let Some(base) = base {
            for level in &self.blocks {
                if base.seconds(level.start).is_some() {
                    peak = [peak[0].max(level.peak[0]), peak[1].max(level.peak[1])];
                }
            }
        }
        peak.map(|peak| Reading {
            level: FLOOR_DB,
            hold: decibels(peak),
        })
    }

    /// Anzeige des Messers: sofortiger Anstieg, Rücklauf mit
    /// [`RELEASE_DB_PER_SECOND`], Spitzenmarke für [`HOLD_SECONDS`].
    pub fn meter(&self, now: Instant) -> [Reading; 2] {
        let silent = Reading {
            level: FLOOR_DB,
            hold: FLOOR_DB,
        };
        let Some(arrived) = self.arrived else {
            return [silent; 2];
        };
        let block = BLOCK_FRAMES as f32 / SAMPLE_RATE as f32;
        let since = now.saturating_duration_since(arrived).as_secs_f32();
        // Nach dieser Zeit ist jeder Block auf den Boden der Skala gefallen.
        let window = (-FLOOR_DB / RELEASE_DB_PER_SECOND / block).ceil() as usize + 1;
        let mut readings = [silent; 2];
        for (back, level) in self.blocks.iter().rev().take(window).enumerate() {
            let age = since + back as f32 * block;
            for (reading, peak) in readings.iter_mut().zip(level.peak) {
                let db = decibels(peak);
                reading.level = reading.level.max(db - RELEASE_DB_PER_SECOND * age);
                if age <= HOLD_SECONDS {
                    reading.hold = reading.hold.max(db);
                }
            }
        }
        for reading in &mut readings {
            reading.level = reading.level.max(FLOOR_DB);
            reading.hold = reading.hold.max(reading.level);
        }
        readings
    }

    /// Wellenform des Titels in `width` Spalten über `duration` Sekunden.
    /// Spalten ohne Block bleiben leer.
    pub fn columns(&self, base: &Timebase, duration: f64, width: usize) -> Vec<Option<Column>> {
        let mut columns = vec![None; width];
        let mut counts = vec![0u32; width];
        if width == 0 || duration <= 0.0 {
            return columns;
        }
        for level in &self.blocks {
            let Some(at) = base.seconds(level.start) else {
                continue;
            };
            let index = (at / duration * width as f64).floor();
            if !(0.0..width as f64).contains(&index) {
                continue;
            }
            let column: &mut Column = columns[index as usize].get_or_insert_default();
            counts[index as usize] += 1;
            for channel in 0..2 {
                column.peak[channel] = column.peak[channel].max(level.peak[channel]);
                // Erst Summe der Quadrate, unten der Effektivwert daraus.
                column.rms[channel] += level.rms[channel] * level.rms[channel];
            }
        }
        for (column, count) in columns.iter_mut().zip(counts) {
            if let Some(column) = column {
                column.rms = column.rms.map(|squares| (squares / count as f32).sqrt());
            }
        }
        columns
    }

    /// Lücken im Titel als Anfang und Ende in Sekunden.
    pub fn gap_marks(&self, base: &Timebase) -> Vec<(f64, f64)> {
        self.gaps
            .iter()
            .filter_map(|gap| {
                let from = base.seconds(gap.start)?;
                Some((from, from + gap.frames as f64 / f64::from(SAMPLE_RATE)))
            })
            .collect()
    }
}

/// Pegel als dBFS, nach unten durch [`FLOOR_DB`] begrenzt.
fn decibels(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        FLOOR_DB
    } else {
        (20.0 * amplitude.log10()).max(FLOOR_DB)
    }
}

/// Lage eines Pegels auf der Skala, 0 bis 1. Abschnittsweise linear wie die
/// Skala nach IEC 60268-18: oben fein, unten grob.
fn scale_position(db: f32) -> f32 {
    let percent = if db < -70.0 {
        0.0
    } else if db < -60.0 {
        (db + 70.0) * 0.25
    } else if db < -50.0 {
        (db + 60.0) * 0.5 + 2.5
    } else if db < -40.0 {
        (db + 50.0) * 0.75 + 7.5
    } else if db < -30.0 {
        (db + 40.0) * 1.5 + 15.0
    } else if db < -20.0 {
        (db + 30.0) * 2.0 + 30.0
    } else if db < 0.0 {
        (db + 20.0) * 2.5 + 50.0
    } else {
        100.0
    };
    percent / 100.0
}

/// Farbe des Messers bei einem Pegel, auf der Skala zwischen den Stützwerten
/// von [`METER_COLORS`] gemischt.
fn meter_color(db: f32) -> egui::Color32 {
    let position = scale_position(db);
    for pair in METER_COLORS.windows(2) {
        let [(low, from), (high, to)] = pair else {
            continue;
        };
        if db <= *high {
            let (start, end) = (scale_position(*low), scale_position(*high));
            return from.lerp_to_gamma(*to, ((position - start) / (end - start)).clamp(0.0, 1.0));
        }
    }
    METER_RED
}

/// Abstand der Rasterlinien in Sekunden, damit sie mindestens `min_px`
/// auseinanderliegen.
fn grid_step(duration: f64, width: f32, min_px: f32) -> f64 {
    const STEPS: [f64; 8] = [5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    let per_second = f64::from(width) / duration.max(1.0);
    STEPS
        .into_iter()
        .find(|step| step * per_second >= f64::from(min_px))
        .unwrap_or(1800.0)
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Was die Anzeige zeigt.
pub struct View {
    /// Ohne bekannten Titelstart bleibt die Wellenform leer und zeigt `hint`.
    pub base: Option<Timebase>,
    pub hint: &'static str,
    pub position: f64,
    pub duration: f64,
    /// Stelle im Titel, an der die Aufnahme abbrach, Sekunden.
    pub broken_at: Option<f64>,
    /// Die Aufnahme läuft; die Anzeige wird laufend neu gezeichnet.
    pub live: bool,
}

/// Text zu den roten Linien; höchstens fünf Stellen einzeln.
fn fault_text(levels: &Levels, view: &View) -> Option<String> {
    const LISTED: usize = 5;
    let marks = view
        .base
        .as_ref()
        .map(|base| levels.gap_marks(base))
        .unwrap_or_default();
    let mut lines: Vec<String> = marks
        .iter()
        .take(LISTED)
        .map(|(from, to)| {
            format!(
                "Lücke bei {} ({:.0} ms)",
                clock(*from),
                (to - from) * 1000.0
            )
        })
        .collect();
    if marks.len() > LISTED {
        lines.push(format!("und {} weitere Lücken", marks.len() - LISTED));
    }
    if let Some(at) = view.broken_at {
        lines.push(format!("Abbruch bei {}", clock(at)));
    }
    (!lines.is_empty()).then(|| format!("Rote Linie: {}", lines.join(", ")))
}

/// Höhe der großen Anzeige in der Aufnahmeansicht.
pub const HEIGHT: f32 = 92.0;
const METER_WIDTH: f32 = 216.0;

/// Anzeige über die volle Breite: Wellenform mit Zeitbeschriftung, Messer
/// mit Skala und Zahlen je Kanal.
pub fn show(ui: &mut egui::Ui, levels: &Levels, view: &View, now: Instant) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), HEIGHT),
        egui::Sense::hover(),
    );
    if view.live {
        ui.ctx().request_repaint_after(Duration::from_millis(40));
    }
    let readings = if view.live {
        levels.meter(now)
    } else {
        levels.title_peak(view.base.as_ref())
    };
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let meter_width = METER_WIDTH.min(rect.width() * 0.4);
        let wave = egui::Rect::from_min_max(
            rect.min,
            egui::pos2(rect.max.x - meter_width - 8.0, rect.max.y),
        );
        let meter = egui::Rect::from_min_max(egui::pos2(wave.max.x + 8.0, rect.min.y), rect.max);
        paint_wave(&painter, wave, levels, view);
        paint_meter(&painter, meter, readings);
    }
    let span = if view.live {
        format!("Spitze der letzten {HOLD_SECONDS} s")
    } else {
        "Spitze des Titels".to_owned()
    };
    let mut text = format!(
        "Pegel der Aufnahme (dBFS), {span}: L {} · R {}",
        readout(readings[0].hold),
        readout(readings[1].hold)
    );
    if let Some(faults) = fault_text(levels, view) {
        text.push('\n');
        text.push_str(&faults);
    }
    response.on_hover_text(text)
}

fn readout(db: f32) -> String {
    if db <= FLOOR_DB {
        "−∞".to_owned()
    } else {
        format!("{db:.1}").replace('-', "−").replace('.', ",")
    }
}

fn panel(painter: &egui::Painter, rect: egui::Rect) {
    painter.rect(
        rect,
        4,
        PANEL,
        egui::Stroke::new(1.0, PANEL_EDGE),
        egui::StrokeKind::Inside,
    );
}

/// Wellenform mit Zeiten im Kopfstreifen.
fn paint_wave(painter: &egui::Painter, rect: egui::Rect, levels: &Levels, view: &View) {
    panel(painter, rect);
    let inner = rect
        .shrink2(egui::vec2(1.0, 12.0))
        .translate(egui::vec2(0.0, 5.0));
    let center = inner.center().y;
    let half = inner.height() / 2.0;
    let duration = view.duration;
    let x_of =
        |seconds: f64| inner.min.x + (seconds / duration).clamp(0.0, 1.0) as f32 * inner.width();
    let label = egui::FontId::proportional(9.5);
    if duration > 0.0 {
        let step = grid_step(duration, inner.width(), 56.0);
        let mut at = 0.0;
        while at <= duration {
            let x = x_of(at).round() + 0.5;
            painter.line_segment(
                [egui::pos2(x, inner.min.y), egui::pos2(x, inner.max.y)],
                egui::Stroke::new(1.0, egui::Color32::from_white_alpha(10)),
            );
            if x + 24.0 < rect.max.x {
                painter.text(
                    egui::pos2(x + 3.0, rect.min.y + 2.0),
                    egui::Align2::LEFT_TOP,
                    clock(at),
                    label.clone(),
                    SCALE_TEXT,
                );
            }
            at += step;
        }
    }
    painter.line_segment(
        [
            egui::pos2(inner.min.x, center),
            egui::pos2(inner.max.x, center),
        ],
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(22)),
    );
    let Some(base) = view.base.filter(|_| duration > 0.0) else {
        painter.text(
            inner.center(),
            egui::Align2::CENTER_CENTER,
            view.hint,
            egui::FontId::proportional(11.0),
            SCALE_TEXT,
        );
        return;
    };
    // Oben der linke, unten der rechte Kanal; außen die Spitze, innen der
    // Effektivwert.
    let width = inner.width().floor().max(0.0) as usize;
    let mut mesh = egui::Mesh::default();
    for (index, column) in levels.columns(&base, duration, width).iter().enumerate() {
        let Some(column) = column else {
            continue;
        };
        let x = inner.min.x + index as f32;
        let bar = |top: f32, bottom: f32| {
            egui::Rect::from_min_max(egui::pos2(x, top), egui::pos2(x + 1.0, bottom))
        };
        let up = |value: f32| center - value.clamp(0.0, 1.0) * half;
        let down = |value: f32| center + value.clamp(0.0, 1.0) * half;
        mesh.add_colored_rect(bar(up(column.peak[0]), center), WAVE_PEAK);
        mesh.add_colored_rect(bar(center, down(column.peak[1])), WAVE_PEAK);
        mesh.add_colored_rect(bar(up(column.rms[0]), center), WAVE_RMS);
        mesh.add_colored_rect(bar(center, down(column.rms[1])), WAVE_RMS);
    }
    painter.add(egui::Shape::mesh(mesh));
    // Fehlerstellen: rote Linie über die volle Höhe mit Marke oben. Eine
    // Lücke, die breiter als die Linie ist, bekommt zusätzlich ein Band.
    for (from, to) in levels.gap_marks(&base) {
        let (left, right) = (x_of(from), x_of(to));
        if right - left > FAULT_WIDTH {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(left, inner.min.y),
                    egui::pos2(right, inner.max.y),
                ),
                0,
                FAULT.gamma_multiply(0.35),
            );
        }
        paint_fault(painter, left, rect);
    }
    if let Some(at) = view.broken_at {
        paint_fault(painter, x_of(at), rect);
    }
    if view.live {
        let x = x_of(view.position).round() + 0.5;
        painter.line_segment(
            [
                egui::pos2(x, inner.min.y - 2.0),
                egui::pos2(x, rect.max.y - 1.0),
            ],
            egui::Stroke::new(1.0, egui::Color32::from_white_alpha(220)),
        );
    }
}

/// Breite der roten Linie an einer Fehlerstelle.
const FAULT_WIDTH: f32 = 2.0;

/// Rote Linie mit Dreiecksmarke; am Rand bleibt sie ganz sichtbar.
fn paint_fault(painter: &egui::Painter, x: f32, rect: egui::Rect) {
    const MARKER: f32 = 4.0;
    let x = x.clamp(rect.min.x + FAULT_WIDTH, rect.max.x - FAULT_WIDTH);
    let top = rect.min.y + 1.0;
    painter.line_segment(
        [egui::pos2(x, top), egui::pos2(x, rect.max.y - 1.0)],
        egui::Stroke::new(FAULT_WIDTH, FAULT),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(x - MARKER, top),
            egui::pos2(x + MARKER, top),
            egui::pos2(x, top + MARKER),
        ],
        FAULT,
        egui::Stroke::NONE,
    ));
}

/// Balken eines Kanals: dunkle Rinne, bis zum Pegel mit Farbverlauf gefüllt,
/// dazu eine feine Linie an der gehaltenen Spitze.
fn paint_bar(painter: &egui::Painter, bar: egui::Rect, reading: Reading) {
    painter.rect_filled(bar, 2, METER_TRACK);
    let x_of = |db: f32| bar.min.x + scale_position(db) * bar.width();
    let end = x_of(reading.level);
    if end > bar.min.x {
        // Nach unten etwas dunkler, damit der Balken nicht flach wirkt.
        let mut mesh = egui::Mesh::default();
        let inside = METER_COLORS.iter().map(|(db, _)| *db);
        for db in inside
            .filter(|db| *db < reading.level)
            .chain([reading.level])
        {
            let color = meter_color(db);
            mesh.colored_vertex(egui::pos2(x_of(db), bar.min.y + 1.0), color);
            mesh.colored_vertex(
                egui::pos2(x_of(db), bar.max.y - 1.0),
                color.lerp_to_gamma(METER_TRACK, 0.28),
            );
        }
        let columns = u32::try_from(mesh.vertices.len() / 2).unwrap_or(0);
        for left in (0..columns.saturating_sub(1)).map(|column| column * 2) {
            mesh.add_triangle(left, left + 1, left + 2);
            mesh.add_triangle(left + 1, left + 2, left + 3);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    painter.rect_stroke(
        bar,
        2,
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(14)),
        egui::StrokeKind::Inside,
    );
    if reading.hold > FLOOR_DB {
        let x = x_of(reading.hold).clamp(bar.min.x + 1.0, bar.max.x - 1.0);
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x - 0.75, bar.min.y + 1.0),
                egui::pos2(x + 0.75, bar.max.y - 1.0),
            ),
            0,
            meter_color(reading.hold).lerp_to_gamma(egui::Color32::WHITE, 0.45),
        );
    }
}

fn readout_color(db: f32) -> egui::Color32 {
    if db >= -0.1 {
        METER_RED
    } else {
        egui::Color32::from_gray(215)
    }
}

/// Messer mit der Skala zwischen den Balken, sodass beide Kanäle an ihr
/// ablesbar sind.
fn paint_meter(painter: &egui::Painter, rect: egui::Rect, readings: [Reading; 2]) {
    const BAR_HEIGHT: f32 = 12.0;
    /// Abstand der Balkenmitten von der Mitte der Skala.
    const OFFSET: f32 = 22.0;
    panel(painter, rect);
    let (left, right) = (rect.min.x + 24.0, rect.max.x - 52.0);
    let middle = rect.center().y;
    for (name, reading, side) in [("L", readings[0], -1.0), ("R", readings[1], 1.0)] {
        let y = middle + side * OFFSET;
        let bar = egui::Rect::from_min_max(
            egui::pos2(left, y - BAR_HEIGHT / 2.0),
            egui::pos2(right, y + BAR_HEIGHT / 2.0),
        );
        painter.text(
            egui::pos2(rect.min.x + 13.0, y),
            egui::Align2::CENTER_CENTER,
            name,
            egui::FontId::proportional(11.0),
            SCALE_TEXT,
        );
        paint_bar(painter, bar, reading);
        painter.text(
            egui::pos2(rect.max.x - 10.0, y),
            egui::Align2::RIGHT_CENTER,
            readout(reading.hold),
            egui::FontId::monospace(12.0),
            readout_color(reading.hold),
        );
        for db in SCALE {
            let x = (left + scale_position(db) * (right - left)).round() - 0.5;
            let edge = y - side * (BAR_HEIGHT / 2.0 + 2.0);
            painter.line_segment(
                [egui::pos2(x, edge), egui::pos2(x, edge - side * 3.0)],
                egui::Stroke::new(1.0, SCALE_TEXT.gamma_multiply(0.55)),
            );
        }
    }
    let small = egui::FontId::proportional(9.5);
    for db in SCALE {
        painter.text(
            egui::pos2(left + scale_position(db) * (right - left), middle),
            egui::Align2::CENTER_CENTER,
            format!("{}", db as i32).replace('-', "−"),
            small.clone(),
            SCALE_TEXT,
        );
    }
    painter.text(
        egui::pos2(rect.max.x - 10.0, middle),
        egui::Align2::RIGHT_CENTER,
        "dBFS",
        small,
        SCALE_TEXT.gamma_multiply(0.7),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: u64 = BLOCK_FRAMES as u64;

    fn level(block: u64, peak: f32) -> Level {
        Level {
            start: block * BLOCK,
            peak: [peak, peak / 2.0],
            rms: [peak / 2.0, peak / 4.0],
        }
    }

    #[test]
    fn columns_hold_the_largest_levels_of_the_title_only() {
        let mut levels = Levels::default();
        let now = Instant::now();
        // Block 0 liegt vor dem Titelstart (Frame 2·BLOCK).
        levels.add(
            (0..6)
                .map(|block| level(block, block as f32 / 8.0))
                .collect(),
            now,
        );
        let base = Timebase {
            start_frame: 2 * BLOCK,
            start_seconds: 0.0,
            end_frame: Some(5 * BLOCK),
        };
        // 0,2 s Titel auf zwei Spalten zu je 0,1 s (zwei Blöcke).
        let columns = levels.columns(&base, 0.2, 2);
        assert_eq!(columns[0].unwrap().peak, [0.375, 0.1875]);
        assert_eq!(columns[1].unwrap().peak, [0.5, 0.25]);
        assert_eq!(columns[1].unwrap().rms, [0.25, 0.125]);
        // Spalte 0 mit den Blöcken 2 und 3: Effektivwert über beide, nicht
        // der größere.
        let rms = columns[0].unwrap().rms[0];
        let expected = ((0.125f32.powi(2) + 0.1875f32.powi(2)) / 2.0).sqrt();
        assert!((rms - expected).abs() < 1e-6, "{rms}");
        // Später Titelstart im Webplayer: Position verschiebt sich.
        let shifted = Timebase {
            start_seconds: 0.1,
            ..base
        };
        let columns = levels.columns(&shifted, 0.2, 2);
        assert_eq!(columns[0], None);
        assert_eq!(columns[1].unwrap().peak, [0.375, 0.1875]);
    }

    #[test]
    fn gaps_are_placed_in_title_time_and_outside_ones_dropped() {
        let mut levels = Levels::default();
        levels.add_gap(Gap {
            start: 48_000,
            frames: 6_000,
        });
        levels.add_gap(Gap {
            start: 100,
            frames: 480,
        });
        let base = Timebase {
            start_frame: 24_000,
            start_seconds: 2.0,
            end_frame: None,
        };
        assert_eq!(levels.gap_marks(&base), [(2.5, 2.625)]);
    }

    #[test]
    fn meter_rises_at_once_falls_slowly_and_holds_the_peak() {
        let mut levels = Levels::default();
        let start = Instant::now();
        assert_eq!(levels.meter(start)[0].level, FLOOR_DB);
        levels.add(vec![level(0, 1.0), level(1, 0.1)], start);
        let now = levels.meter(start);
        // Der laute Block ist 50 ms alt: 0 dB minus 1 dB Rücklauf.
        assert!((now[0].level - -1.0).abs() < 1e-4, "{now:?}");
        assert!((now[0].hold - 0.0).abs() < 1e-4);
        let later = levels.meter(start + Duration::from_millis(1000));
        assert!((later[0].level - -21.0).abs() < 1e-3, "{later:?}");
        assert!((later[0].hold - 0.0).abs() < 1e-4);
        let gone = levels.meter(start + Duration::from_secs(5));
        assert_eq!(gone[0].level, FLOOR_DB);
        assert_eq!(gone[0].hold, FLOOR_DB);
    }

    #[test]
    fn faults_are_red_lines_at_their_place() {
        let mut levels = Levels::default();
        levels.add_gap(Gap {
            start: 24_000,
            frames: 480,
        });
        let view = View {
            base: Some(Timebase {
                start_frame: 0,
                start_seconds: 0.0,
                end_frame: None,
            }),
            hint: "",
            position: 0.0,
            duration: 2.0,
            broken_at: Some(1.0),
            live: false,
        };
        let ctx = egui::Context::default();
        let mut width = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = show(ui, &levels, &view, Instant::now()).rect;
            width = rect.width();
        });
        let lines: Vec<f32> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::LineSegment { points, stroke } if stroke.color == FAULT => {
                    assert!(points[1].y - points[0].y > HEIGHT - 4.0, "volle Höhe");
                    Some(points[0].x)
                }
                _ => None,
            })
            .collect();
        output.textures_delta.clear();
        assert_eq!(lines.len(), 2);
        // Lücke bei einem Viertel, Abbruch in der Mitte der Wellenform.
        let wave = width - METER_WIDTH.min(width * 0.4) - 8.0 - 2.0;
        assert!((lines[1] - lines[0] - wave / 4.0).abs() < 0.5, "{lines:?}");
        assert_eq!(
            fault_text(&levels, &view).as_deref(),
            Some("Rote Linie: Lücke bei 0:00 (10 ms), Abbruch bei 0:01")
        );
        // Gefüllte Lücken und Aufnahmen ohne Abbruch zeigen keine Linie.
        levels.clear_gaps();
        let clean = View {
            broken_at: None,
            ..view
        };
        assert_eq!(fault_text(&levels, &clean), None);
    }

    #[test]
    fn finished_title_shows_its_highest_peak() {
        let mut levels = Levels::default();
        levels.add(
            vec![level(0, 1.0), level(1, 0.5), level(2, 0.1)],
            Instant::now(),
        );
        let base = Timebase {
            start_frame: BLOCK,
            start_seconds: 0.0,
            end_frame: None,
        };
        let [left, right] = levels.title_peak(Some(&base));
        assert!((left.hold - -6.02).abs() < 0.01, "{left:?}");
        assert!((right.hold - -12.04).abs() < 0.01, "{right:?}");
        assert_eq!(levels.title_peak(None)[0].hold, FLOOR_DB);
    }

    #[test]
    fn scale_is_finer_near_full_scale_and_colors_match_their_levels() {
        assert_eq!(scale_position(FLOOR_DB), 0.0);
        assert_eq!(scale_position(0.0), 1.0);
        assert_eq!(scale_position(-20.0), 0.5);
        assert!(
            scale_position(-6.0) - scale_position(-12.0)
                > scale_position(-48.0) - scale_position(-54.0)
        );
        for (db, color) in METER_COLORS {
            assert_eq!(meter_color(db), color, "{db}");
        }
        assert_eq!(meter_color(3.0), METER_RED);
    }

    #[test]
    fn grid_lines_keep_their_distance() {
        assert_eq!(grid_step(200.0, 800.0, 56.0), 15.0);
        assert_eq!(grid_step(200.0, 300.0, 56.0), 60.0);
        assert_eq!(grid_step(30.0, 1000.0, 56.0), 5.0);
        assert_eq!(readout(-3.24), "−3,2");
        assert_eq!(readout(FLOOR_DB), "−∞");
    }
}
