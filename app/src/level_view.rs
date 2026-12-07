//! Pegelanzeige der laufenden Aufnahme: Wellenform des Titels mit
//! Abspielposition, Zeitraster und Lücken, daneben ein Stereo-
//! Aussteuerungsmesser in dBFS. Grundlage sind die Pegel der Blöcke, die
//! tatsächlich in die WAV geschrieben wurden.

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
/// Skalenwerte unter dem Messer.
const SCALE: [f32; 5] = [-48.0, -24.0, -12.0, -6.0, 0.0];

const PANEL: egui::Color32 = egui::Color32::from_rgb(20, 25, 32);
const PANEL_EDGE: egui::Color32 = egui::Color32::from_rgb(48, 57, 70);
const WAVE_PEAK: egui::Color32 = egui::Color32::from_rgb(44, 128, 92);
const WAVE_RMS: egui::Color32 = egui::Color32::from_rgb(118, 214, 158);
const SCALE_TEXT: egui::Color32 = egui::Color32::from_rgb(120, 132, 146);
const METER_GREEN: egui::Color32 = egui::Color32::from_rgb(64, 196, 124);
const METER_AMBER: egui::Color32 = egui::Color32::from_rgb(232, 190, 84);
const METER_RED: egui::Color32 = egui::Color32::from_rgb(236, 92, 84);

/// Pegel und Lücken der laufenden Aufnahme, nach WAV-Frames.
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

/// Farbe der Messerzone.
fn zone(db: f32) -> egui::Color32 {
    if db >= -6.0 {
        METER_RED
    } else if db >= -18.0 {
        METER_AMBER
    } else {
        METER_GREEN
    }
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
    /// Ohne bekannten Titelstart bleibt die Wellenform leer.
    pub base: Option<Timebase>,
    pub position: f64,
    pub duration: f64,
    /// Die Aufnahme läuft; die Anzeige wird laufend neu gezeichnet.
    pub live: bool,
    pub gap_color: egui::Color32,
}

/// Höhe der großen Anzeige in der Aufnahmeansicht.
pub const HEIGHT: f32 = 92.0;
const METER_WIDTH: f32 = 176.0;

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
    let readings = levels.meter(now);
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
    response.on_hover_text(format!(
        "Pegel der Aufnahme (dBFS), Spitze der letzten {HOLD_SECONDS} s: L {} · R {}\nOrange: Lücke, mit Stille gefüllt",
        readout(readings[0].hold),
        readout(readings[1].hold)
    ))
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
            "Warte auf den Titelstart",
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
    // Lücken: Band über die volle Höhe und Marke oben, auch wenn sie
    // schmaler als ein Pixel sind.
    let marker = 4.0;
    for (from, to) in levels.gap_marks(&base) {
        let left = x_of(from);
        let right = x_of(to).max(left + 2.0);
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(left, inner.min.y),
                egui::pos2(right, inner.max.y),
            ),
            0,
            view.gap_color.gamma_multiply(0.45),
        );
        let mid = (left + right) / 2.0;
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(mid - marker, rect.min.y + 1.0),
                egui::pos2(mid + marker, rect.min.y + 1.0),
                egui::pos2(mid, rect.min.y + 1.0 + marker),
            ],
            view.gap_color,
            egui::Stroke::NONE,
        ));
    }
    // Abspielposition.
    let x = x_of(view.position).round() + 0.5;
    painter.line_segment(
        [
            egui::pos2(x, inner.min.y - 2.0),
            egui::pos2(x, rect.max.y - 1.0),
        ],
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(220)),
    );
}

/// Leuchtsegmente eines Kanals von `left` bis `right`: an bis zum Pegel,
/// darüber nur angedeutet; dazu die Haltemarke.
fn paint_bar(
    painter: &egui::Painter,
    left: f32,
    right: f32,
    top: f32,
    height: f32,
    reading: Reading,
) {
    const SEGMENT: f32 = 3.0;
    let width = right - left;
    let mut mesh = egui::Mesh::default();
    let mut x = left;
    while x + SEGMENT <= right {
        let middle = (x + SEGMENT / 2.0 - left) / width;
        let db = db_at(middle);
        let color = if middle <= scale_position(reading.level) {
            zone(db)
        } else {
            zone(db).gamma_multiply(0.12)
        };
        mesh.add_colored_rect(
            egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(SEGMENT - 1.0, height)),
            color,
        );
        x += SEGMENT;
    }
    painter.add(egui::Shape::mesh(mesh));
    if reading.hold > FLOOR_DB {
        let hold = left + scale_position(reading.hold) * width;
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2((hold - 2.0).max(left), top - 1.0),
                egui::vec2(2.0, height + 2.0),
            ),
            0,
            zone(reading.hold),
        );
    }
}

fn readout_color(db: f32) -> egui::Color32 {
    if db >= -0.1 {
        METER_RED
    } else {
        egui::Color32::from_gray(205)
    }
}

fn paint_meter(painter: &egui::Painter, rect: egui::Rect, readings: [Reading; 2]) {
    panel(painter, rect);
    let small = egui::FontId::proportional(9.5);
    let bars = egui::Rect::from_min_max(
        egui::pos2(rect.min.x + 18.0, rect.min.y + 8.0),
        egui::pos2(rect.max.x - 40.0, rect.max.y - 16.0),
    );
    let bar_height = 10.0;
    for (channel, (name, reading)) in ["L", "R"].into_iter().zip(readings).enumerate() {
        let top = bars.min.y + channel as f32 * (bar_height + 6.0);
        painter.text(
            egui::pos2(rect.min.x + 8.0, top + bar_height / 2.0),
            egui::Align2::CENTER_CENTER,
            name,
            small.clone(),
            SCALE_TEXT,
        );
        paint_bar(painter, bars.min.x, bars.max.x, top, bar_height, reading);
        painter.text(
            egui::pos2(rect.max.x - 6.0, top + bar_height / 2.0),
            egui::Align2::RIGHT_CENTER,
            readout(reading.hold),
            egui::FontId::monospace(10.0),
            readout_color(reading.hold),
        );
    }
    for db in SCALE {
        let x = bars.min.x + scale_position(db) * bars.width();
        painter.text(
            egui::pos2(x, rect.max.y - 3.0),
            egui::Align2::CENTER_BOTTOM,
            format!("{}", db as i32).replace('-', "−"),
            small.clone(),
            SCALE_TEXT,
        );
    }
}

/// Umkehrung von [`scale_position`] durch Halbierung, für die Farbe der
/// Segmente.
fn db_at(position: f32) -> f32 {
    let (mut low, mut high) = (FLOOR_DB, 0.0);
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if scale_position(middle) < position {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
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
    fn scale_is_finer_near_full_scale_and_reversible() {
        assert_eq!(scale_position(FLOOR_DB), 0.0);
        assert_eq!(scale_position(0.0), 1.0);
        assert_eq!(scale_position(-20.0), 0.5);
        assert!(
            scale_position(-6.0) - scale_position(-12.0)
                > scale_position(-48.0) - scale_position(-54.0)
        );
        for db in [-60.0, -24.0, -6.0, -1.0] {
            assert!((db_at(scale_position(db)) - db).abs() < 0.01, "{db}");
        }
        assert_eq!(zone(-3.0), METER_RED);
        assert_eq!(zone(-12.0), METER_AMBER);
        assert_eq!(zone(-30.0), METER_GREEN);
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
