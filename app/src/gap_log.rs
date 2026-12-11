//! Lücken der Aufnahmen dieser Sitzung für die Diagnose auf der
//! Aufgabenseite: wo sie liegen und ob sie behoben wurden.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use crate::process_capture::{Gap, SAMPLE_RATE};

/// So viele Aufnahmen mit Lücken bleiben in der Liste.
const KEPT: usize = 50;

/// Was aus den Lücken einer Aufnahme wurde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Die Aufnahme ist noch nicht ausgegeben.
    Open,
    /// Der Titel wird wegen der Lücken neu aufgenommen.
    Repeating,
    /// Aus der ersten Aufnahme gefüllt.
    Filled,
    /// Eine spätere Aufnahme des Titels ist vollständig.
    Repeated,
    /// Die Stille liegt in beiden Aufnahmen gleich und gehört zum Titel.
    PartOfTitle,
    /// Nicht behoben, mit Grund.
    Unrepaired(String),
}

impl Outcome {
    /// Wahr, wenn eine vollständige Datei vorliegt.
    pub fn fixed(&self) -> bool {
        matches!(self, Self::Filled | Self::Repeated | Self::PartOfTitle)
    }

    pub fn text(&self) -> String {
        match self {
            Self::Open => "Noch offen: wird nach dem Titel geprüft".into(),
            Self::Repeating => "Noch nicht behoben: Der Titel wird neu aufgenommen".into(),
            Self::Filled => "Behoben: aus der ersten Aufnahme gefüllt".into(),
            Self::Repeated => {
                "Behoben: Die Wiederholung ist vollständig; diese Datei behält die Lücke".into()
            }
            Self::PartOfTitle => {
                "Kein Fehler: Die Wiederholung hat dieselbe Stille, sie gehört zum Titel".into()
            }
            Self::Unrepaired(reason) => {
                format!("Nicht behoben: {}", reason.trim_end_matches('.'))
            }
        }
    }
}

/// Eine Lücke in Frames der Rohaufnahme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub gap: Gap,
    /// Nur am Inhalt erkannt, von Windows nicht gemeldet.
    pub found_in_content: bool,
}

/// Lücken einer Aufnahme.
#[derive(Debug, Clone)]
pub struct Report {
    pub track_id: Option<String>,
    pub title: String,
    /// Automatische Wiederholung nach einer Lücke.
    pub repeat: bool,
    pub places: Vec<Place>,
    /// `false`, wenn es weitere Störungen ohne bekannte Stelle gibt.
    pub complete: bool,
    /// Am Anfang abgeschnittene Frames; `None`, wenn die Stellen nur aus der
    /// Titelposition geschätzt sind.
    pub trimmed: Option<u64>,
    pub outcome: Outcome,
}

impl Report {
    /// Je Lücke eine Zeile mit Stelle, Länge und Herkunft.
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
                    format!("bei {time} (Frame {at} der Datei)")
                } else {
                    format!("bei etwa {time} im Titel")
                };
                format!(
                    "{place_text} · {} ms Stille · {}",
                    place.gap.frames * 1000 / rate,
                    if place.found_in_content {
                        "am Inhalt erkannt"
                    } else {
                        "beim Aufnehmen erkannt"
                    }
                )
            })
            .collect();
        if self.places.len() > LISTED {
            lines.push(format!("und {} weitere", self.places.len() - LISTED));
        }
        if !self.complete {
            lines.push("Die Aufnahme meldet weitere Störungen ohne genaue Stelle".into());
        }
        lines
    }
}

/// Berichte dieser Sitzung, der jüngste zuletzt.
#[derive(Debug, Default)]
pub struct GapLog {
    reports: VecDeque<Report>,
    /// Der letzte Bericht gehört zu einer noch nicht ausgegebenen Aufnahme.
    current: bool,
}

impl GapLog {
    /// Bericht zu einer Aufnahme, die noch ausgegeben wird.
    pub fn open(&mut self, report: Report) {
        self.add(report);
        self.current = true;
    }

    /// Bericht, der sich nicht mehr durch eine laufende Ausgabe ändert.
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

    /// Ergebnis der Aufnahme, die gerade ausgegeben wird.
    pub fn settle(&mut self, outcome: Outcome) {
        if let Some(report) = self.current() {
            report.outcome = outcome;
        }
    }

    /// Die Ausgabe ist beendet. `trimmed` ist der tatsächlich entfernte
    /// Vorlauf; ein noch offenes Ergebnis gilt als nicht behoben.
    pub fn close(&mut self, trimmed: u64) {
        if let Some(report) = self.current() {
            report.trimmed = Some(trimmed);
            if report.outcome == Outcome::Open {
                report.outcome = Outcome::Unrepaired("Die Aufnahme wird nicht wiederholt".into());
            }
        }
        self.current = false;
    }

    /// Ergebnis der Wiederholung für den ersten Versuch des Titels.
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

    /// Berichte, der jüngste zuerst.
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
        // „God Is a DJ“ vom 07-12-2026.
        let mut report = report("A", false);
        assert_eq!(
            report.lines(),
            ["bei 2:11,276 (Frame 6301275 der Datei) · 30 ms Stille · beim Aufnehmen erkannt"]
        );
        report.trimmed = None;
        report.places[0].found_in_content = true;
        report.complete = false;
        assert_eq!(
            report.lines(),
            [
                "bei etwa 2:15,160 im Titel · 30 ms Stille · am Inhalt erkannt",
                "Die Aufnahme meldet weitere Störungen ohne genaue Stelle"
            ]
        );
        report.complete = true;
        report.places = vec![report.places[0]; 23];
        assert_eq!(report.lines().last().unwrap(), "und 3 weitere");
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
        // Nach dem Abschluss ändert eine weitere Ausgabe nichts mehr.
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
        assert_eq!(
            all[0].text(),
            "Nicht behoben: Die Aufnahme wird nicht wiederholt"
        );
    }
}
