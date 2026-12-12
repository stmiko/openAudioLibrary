//! Signal level curve with threshold, found limits and values under the mouse cursor.

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use wav_bounds::bounds::{self, Bounds, Scan};
use wav_bounds::text::{clock, level};

use crate::chrome::{ACCENT, CRITICAL, MUTED, SIDEBAR};

const FLOOR_DB: f64 = -100.0;
const GRID: Color32 = Color32::from_rgb(52, 52, 52);
const PEAK: Color32 = Color32::from_rgb(44, 98, 128);
const BOUND: Color32 = Color32::from_rgb(108, 203, 95);
const SILENCE: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 110);

const LABEL_BACKGROUND: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 230);

/// Drawing area of the signal level curve for a frame range.
struct Chart {
    painter: egui::Painter,
    plot: Rect,
    from: u64,
    to: u64,
    span: f64,
    rate: u32,
    font: egui::FontId,
}

impl Chart {
    fn y_of(&self, db: f64) -> f32 {
        self.plot.top() + ((-db.max(FLOOR_DB)) / -FLOOR_DB) as f32 * self.plot.height()
    }

    fn x_of(&self, frame: u64) -> f32 {
        self.plot.left()
            + ((frame.saturating_sub(self.from)) as f64 / self.span) as f32 * self.plot.width()
    }

    fn frame_at(&self, x: f32) -> u64 {
        self.from + (f64::from((x - self.plot.left()) / self.plot.width()) * self.span) as u64
    }

    /// Text with a dark background; `anchor` specifies which corner is at `pos`.
    fn tag(&self, pos: Pos2, anchor: egui::Align2, text: String, color: Color32) {
        let galley = self
            .painter
            .layout_no_wrap(text, egui::FontId::proportional(12.0), color);
        let rect = anchor.anchor_size(pos, galley.size());
        self.painter
            .rect_filled(rect.expand2(Vec2::new(5.0, 2.0)), 3.0, LABEL_BACKGROUND);
        self.painter.galley(rect.min, galley, color);
    }

    fn vertical(&self, x: f32, stroke: Stroke) {
        self.painter.line_segment(
            [
                Pos2::new(x, self.plot.top()),
                Pos2::new(x, self.plot.bottom()),
            ],
            stroke,
        );
    }

    fn axes(&self) {
        for db in [0.0, -20.0, -40.0, -60.0, -80.0, -100.0] {
            let y = self.y_of(db);
            self.painter.line_segment(
                [
                    Pos2::new(self.plot.left(), y),
                    Pos2::new(self.plot.right(), y),
                ],
                Stroke::new(1.0, GRID),
            );
            self.painter.text(
                Pos2::new(self.plot.left() - 8.0, y),
                egui::Align2::RIGHT_CENTER,
                format!("{db:.0} dB"),
                self.font.clone(),
                MUTED,
            );
        }
        for (share, align) in [
            (0.0, egui::Align2::LEFT_TOP),
            (0.5, egui::Align2::CENTER_TOP),
            (1.0, egui::Align2::RIGHT_TOP),
        ] {
            let frame = self.from + (self.span * share) as u64;
            self.painter.text(
                Pos2::new(
                    self.plot.left() + self.plot.width() * share as f32,
                    self.plot.bottom() + 6.0,
                ),
                align,
                clock(frame, self.rate),
                self.font.clone(),
                MUTED,
            );
        }
    }

    /// For each image column, the peak and the root-mean-square value of the windows located
    /// therein.
    fn levels(&self, scan: &Scan) {
        let windows = &scan.windows;
        let columns = self.plot.width().max(1.0) as usize;
        for column in 0..columns {
            let left = self.plot.left() + column as f32;
            let first = self.frame_at(left) / scan.window_frames;
            let last = (self.frame_at(left + 1.0) / scan.window_frames).max(first + 1);
            let Some(slice) = windows.get(first as usize..(last as usize).min(windows.len()))
            else {
                continue;
            };
            let (peak, rms) = slice.iter().fold((0.0f64, 0.0f64), |(peak, rms), window| {
                (peak.max(window.peak), rms.max(window.rms))
            });
            for (value, color) in [(peak, PEAK), (rms, ACCENT)] {
                if value > 0.0 {
                    let x = left + 0.5;
                    self.painter.line_segment(
                        [
                            Pos2::new(x, self.plot.bottom()),
                            Pos2::new(x, self.y_of(bounds::decibel(value))),
                        ],
                        Stroke::new(1.0, color),
                    );
                }
            }
        }
    }

    fn bounds(&self, found: Bounds) {
        let start = self
            .x_of(found.start.max(self.from))
            .clamp(self.plot.left(), self.plot.right());
        let end = self
            .x_of(found.end.min(self.to))
            .clamp(self.plot.left(), self.plot.right());
        if found.start > self.from {
            self.painter.rect_filled(
                Rect::from_x_y_ranges(self.plot.left()..=start, self.plot.y_range()),
                0.0,
                SILENCE,
            );
        }
        if found.end < self.to {
            self.painter.rect_filled(
                Rect::from_x_y_ranges(end..=self.plot.right(), self.plot.y_range()),
                0.0,
                SILENCE,
            );
        }
        for (frame, label, align, offset) in [
            (found.start, "Start", egui::Align2::LEFT_TOP, 5.0),
            (found.end, "End", egui::Align2::RIGHT_TOP, -5.0),
        ] {
            if (self.from..=self.to).contains(&frame) {
                let x = self.x_of(frame);
                self.vertical(x, Stroke::new(2.0, BOUND));
                self.tag(
                    Pos2::new(x + offset, self.plot.top() + 4.0),
                    align,
                    label.to_owned(),
                    BOUND,
                );
            }
        }
    }

    fn threshold(&self, db: f64) {
        let y = self.y_of(db);
        self.painter.line_segment(
            [
                Pos2::new(self.plot.left(), y),
                Pos2::new(self.plot.right(), y),
            ],
            Stroke::new(1.5, CRITICAL),
        );
        self.tag(
            Pos2::new(self.plot.right() - 8.0, y - 5.0),
            egui::Align2::RIGHT_BOTTOM,
            format!("Threshold {db:.0} dBFS"),
            CRITICAL,
        );
    }

    fn pointer(&self, x: f32, scan: &Scan) {
        let frame = self.frame_at(x);
        self.vertical(x, Stroke::new(1.0, MUTED));
        let text = scan
            .windows
            .get((frame / scan.window_frames) as usize)
            .map_or_else(
                || clock(frame, self.rate),
                |window| {
                    format!(
                        "{}   RMS {}   Peak {}",
                        clock(frame, self.rate),
                        level(window.rms),
                        level(window.peak)
                    )
                },
            );
        self.tag(
            Pos2::new(self.plot.left() + 10.0, self.plot.top() + 26.0),
            egui::Align2::LEFT_TOP,
            text,
            Color32::WHITE,
        );
    }
}

/// Plots the signal level curve for the frame range `range`.
pub fn render(
    ui: &mut egui::Ui,
    scan: &Scan,
    rate: u32,
    bounds: Option<Bounds>,
    threshold_db: f64,
    range: (u64, u64),
) {
    let height = (ui.available_height() - 36.0).clamp(220.0, 460.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, SIDEBAR);
    let (from, to) = range;
    let chart = Chart {
        painter,
        plot: Rect::from_min_max(
            rect.min + Vec2::new(66.0, 12.0),
            rect.max - Vec2::new(14.0, 28.0),
        ),
        from,
        to,
        span: (to - from).max(1) as f64,
        rate,
        font: egui::FontId::monospace(12.0),
    };
    chart.axes();
    chart.levels(scan);
    if let Some(found) = bounds {
        chart.bounds(found);
    }
    chart.threshold(threshold_db);
    if let Some(pointer) = response
        .hover_pos()
        .filter(|pointer| chart.plot.contains(*pointer))
    {
        chart.pointer(pointer.x, scan);
    }
}
