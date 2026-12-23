//! Gaps in the recordings of this session for diagnosis on the task page: where they are and
//! whether they have been fixed.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use crate::process_capture::{Gap, SAMPLE_RATE};
use crate::{tr, trf};

/// So many recordings with gaps remain in the list.
const KEPT: usize = 50;

/// What became of the gaps in a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The recording has not yet been output.
    Open,
    /// The track is re-recorded because of the gaps.
    Repeating,
    /// Filled from the first recording.
    Filled,
    /// A later recording of the track is complete.
    Repeated,
    /// The silence is the same in both recordings and belongs to the track.
    PartOfTitle,
    /// Not fixed, with reason.
    Unrepaired(String),
}

impl Outcome {
    /// True, if there is a complete file.
    pub fn fixed(&self) -> bool {
        matches!(self, Self::Filled | Self::Repeated | Self::PartOfTitle)
    }

    /// Display text for the gap list.
    pub fn text(&self) -> String {
        match self {
            Self::Open => tr!(
                "Noch offen: wird nach dem Titel geprüft",
                "Still open: checked after the track"
            )
            .into(),
            Self::Repeating => tr!(
                "Noch nicht behoben: Der Titel wird neu aufgenommen",
                "Not fixed yet: the track is recorded again"
            )
            .into(),
            Self::Filled => tr!(
                "Behoben: aus der ersten Aufnahme gefüllt",
                "Fixed: filled from the first recording"
            )
            .into(),
            Self::Repeated => tr!(
                "Behoben: Die Wiederholung ist vollständig; diese Datei behält die Lücke",
                "Fixed: the repeat is complete; this file keeps the gap"
            )
            .into(),
            Self::PartOfTitle => tr!(
                "Kein Fehler: Die Wiederholung hat dieselbe Stille, sie gehört zum Titel",
                "No error: the repeat has the same silence, it belongs to the track"
            )
            .into(),
            Self::Unrepaired(reason) => {
                trf!(
                    "Nicht behoben: {}",
                    "Not fixed: {}",
                    reason.trim_end_matches('.')
                )
            }
        }
    }
}

/// A gap in frames of raw recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub gap: Gap,
    /// Recognized only by content, not reported by Windows.
    pub found_in_content: bool,
}

/// Gaps of a recording.
#[derive(Debug, Clone)]
pub struct Report {
    pub track_id: Option<String>,
    pub title: String,
    /// Automatic repetition after a gap.
    pub repeat: bool,
    pub places: Vec<Place>,
    /// `false` if there are other unfamiliar faults.
    pub complete: bool,
    /// Frames cut off at the start; `None` if the digits are only estimated from the track
    /// position.
    pub trimmed: Option<u64>,
    pub outcome: Outcome,
}

impl Report {
    /// For each gap, one line with location, length and origin.
    pub fn lines(&self) -> Vec<String> {
        const LISTED: usize = 20;
        let rate = u64::from(SAMPLE_RATE);
        let mut lines: Vec<String> = self
            .places
            .iter()
            .take(LISTED)
            .map(|place| {
                let at = place.gap.start.saturating_sub(self.trimmed.unwrap_or(0));
                let time = format!(
                    "{}:{:02},{:03}",
                    at / rate / 60,
                    at / rate % 60,
                    at % rate * 1000 / rate
                );
                let place_text = if self.trimmed.is_some() {
                    trf!(
                        "bei {time} (Frame {at} der Datei)",
                        "at {time} (frame {at} of the file)"
                    )
                } else {
                    trf!("bei etwa {time} im Titel", "at about {time} in the track")
                };
                trf!(
                    "{place_text} · {} ms Stille · {}",
                    "{place_text} · {} ms silence · {}",
                    place.gap.frames * 1000 / rate,
                    if place.found_in_content {
                        tr!("am Inhalt erkannt", "detected in the content")
                    } else {
                        tr!("beim Aufnehmen erkannt", "detected while recording")
                    }
                )
            })
            .collect();
        if self.places.len() > LISTED {
            lines.push(trf!(
                "und {} weitere",
                "and {} more",
                self.places.len() - LISTED
            ));
        }
        if !self.complete {
            lines.push(
                tr!(
                    "Die Aufnahme meldet weitere Störungen ohne genaue Stelle",
                    "The recording reports further disturbances without exact position"
                )
                .into(),
            );
        }
        lines
    }
}

/// Reports of this meeting, the most recent last.
#[derive(Debug, Default)]
pub struct GapLog {
    reports: VecDeque<Report>,
    /// The last report belongs to an as yet unspent recording.
    current: bool,
}

impl GapLog {
    /// Report on a recording that is still being issued.
    pub fn open(&mut self, report: Report) {
        self.add(report);
        self.current = true;
    }

    /// Report that no longer changes due to a current issue.
    pub fn add(&mut self, report: Report) {
        if self.reports.len() == KEPT {
            self.reports.pop_front();
        }
        self.reports.push_back(report);
        self.current = false;
    }

    fn current(&mut self) -> Option<&mut Report> {
        self.reports.back_mut().filter(|_| self.current)
    }

    /// Result of the recording that is currently being output.
    pub fn settle(&mut self, outcome: Outcome) {
        if let Some(report) = self.current() {
            report.outcome = outcome;
        }
    }

    /// The output is finished. `trimmed` is the actually removed lead; a still open result
    /// is considered unresolved.
    pub fn close(&mut self, trimmed: u64) {
        if let Some(report) = self.current() {
            report.trimmed = Some(trimmed);
            if report.outcome == Outcome::Open {
                report.outcome = Outcome::Unrepaired(
                    tr!(
                        "Die Aufnahme wird nicht wiederholt",
                        "The recording is not repeated"
                    )
                    .into(),
                );
            }
        }
        self.current = false;
    }

    /// Result of the repetition for the first attempt of the track.
    pub fn settle_first(&mut self, track_id: &str, outcome: Outcome) {
        let before = self.reports.len() - usize::from(self.current);
        let first = self
            .reports
            .iter_mut()
            .take(before)
            .rev()
            .find(|report| report.track_id.as_deref() == Some(track_id) && !report.repeat);
        if let Some(report) = first.filter(|report| !report.outcome.fixed()) {
            report.outcome = outcome;
        }
    }

    /// Reports, the most recent first.
    pub fn newest_first(&self) -> impl Iterator<Item = &Report> {
        self.reports.iter().rev()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: &str, repeat: bool) -> Report {
        Report {
            track_id: Some(id.into()),
            title: id.into(),
            repeat,
            places: vec![Place {
                gap: Gap {
                    start: 6_487_680,
                    frames: 1440,
                },
                found_in_content: false,
            }],
            complete: true,
            trimmed: Some(186_405),
            outcome: Outcome::Open,
        }
    }

    fn outcomes(log: &GapLog) -> Vec<Outcome> {
        log.newest_first().map(|r| r.outcome.clone()).collect()
    }

    #[test]
    fn lines_name_place_length_and_origin() {
        // "God Is a DJ" from 07-12-2026.
        let mut report = report("A", false);
        assert_eq!(
            report.lines(),
            ["at 2:11,276 (frame 6301275 of the file) · 30 ms silence · detected while recording"]
        );
        report.trimmed = None;
        report.places[0].found_in_content = true;
        report.complete = false;
        assert_eq!(
            report.lines(),
            [
                "at about 2:15,160 in the track · 30 ms silence · detected in the content",
                "The recording reports further disturbances without exact position"
            ]
        );
        report.complete = true;
        report.places = vec![report.places[0]; 23];
        assert_eq!(report.lines().last().unwrap(), "and 3 more");
    }

    #[test]
    fn repeat_settles_the_first_take_and_itself() {
        let mut log = GapLog::default();
        log.open(report("A", false));
        log.settle(Outcome::Repeating);
        log.close(100);
        assert_eq!(outcomes(&log), [Outcome::Repeating]);
        assert_eq!(log.newest_first().next().unwrap().trimmed, Some(100));
        log.open(report("A", true));
        log.settle(Outcome::Filled);
        log.settle_first("A", Outcome::Repeated);
        log.close(0);
        assert_eq!(outcomes(&log), [Outcome::Filled, Outcome::Repeated]);
        // After closing, another expense does not change anything.
        log.settle(Outcome::Open);
        log.settle_first("A", Outcome::Repeating);
        log.settle_first("B", Outcome::Repeated);
        assert_eq!(outcomes(&log), [Outcome::Filled, Outcome::Repeated]);
    }

    #[test]
    fn unsettled_report_counts_as_unrepaired_and_old_ones_fall_out() {
        let mut log = GapLog::default();
        log.settle_first("A", Outcome::Repeated);
        log.close(0);
        for _ in 0..KEPT + 5 {
            log.open(report("A", false));
            log.close(0);
        }
        let all = outcomes(&log);
        assert_eq!(all.len(), KEPT);
        assert!(all.iter().all(|outcome| !outcome.fixed()));
        assert_eq!(all[0].text(), "Not fixed: The recording is not repeated");
    }
}
