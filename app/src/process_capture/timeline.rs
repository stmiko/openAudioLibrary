//! Derive the timeline from packet timestamps without I/O.
//!
//! Principles: - The WAV position of a packet follows from its timestamp relative to the
//! recording start. The device position is not suitable for this: measured, the process
//! loopback always reports 0 as position, but the time stamps in the 10 ms grid. - Gaps
//! between packets are filled with zero frames and counted. - What cannot be classified
//! without contradiction is an error.

#![forbid(unsafe_code)]

use crate::{tr, trf};

/// Timestamps in 100ns units (such as `IAudioCaptureClient::GetBuffer`).
const TICKS_PER_SECOND: u128 = 10_000_000;

/// Labels that WASAPI reports on a packet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    /// `AUDCLNT_BUFFERFLAGS_SILENT`: the packet is to be treated as silence.
    pub silent: bool,
    /// `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`: data is missing before the packet.
    pub discontinuity: bool,
    /// `AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR`: the time stamp is invalid.
    pub timestamp_error: bool,
}

/// A packet from the recording buffer together with time specifications.
#[derive(Debug, Clone)]
pub struct Packet {
    /// device position of the first frame, in frames.
    pub position: u64,
    /// Time of the first frame, 100 ns, same base as the start.
    pub time: u64,
    /// Number of frames in the packet.
    pub frames: u32,
    /// Markings reported by the apparatus.
    pub flags: Flags,
    /// Nested stereo samples; empty at `silent`.
    pub samples: Vec<i16>,
}

/// Reason why a packet cannot be classified. `position` is the device position, `at` and
/// `written` are frames of the file, `time` is the timestamp in 100-ns units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineError {
    /// Windows reported `AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR`.
    TimestampError { position: u64 },
    /// timestamp zero or before the recording start.
    InvalidTime { time: u64 },
    /// The packet would be before already written frames.
    Overlap {
        position: u64,
        at: u64,
        written: u64,
    },
    /// Sample number does not match the reported frame number.
    SampleCount { frames: u32, samples: usize },
    /// At the beginning or end, data is missing that no packet confirms.
    Unconfirmed { at_end: bool, frames: u64 },
}

impl std::fmt::Display for TimelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TimelineError::TimestampError { position } => {
                write!(
                    f,
                    "{}",
                    trf!(
                        "Zeitstempelfehler bei Position {position}",
                        "timestamp error at position {position}"
                    )
                )
            }
            TimelineError::InvalidTime { time } => write!(
                f,
                "{}",
                trf!("ungültiger Zeitstempel {time}", "invalid timestamp {time}")
            ),
            TimelineError::Overlap {
                position,
                at,
                written,
            } => write!(
                f,
                "{}",
                trf!(
                    "Paket bei Position {position} überlappt (Ziel {at}, geschrieben {written})",
                    "packet at position {position} overlaps (target {at}, written {written})"
                )
            ),
            TimelineError::SampleCount { frames, samples } => {
                write!(
                    f,
                    "{}",
                    trf!(
                        "{samples} Samples für {frames} Frames",
                        "{samples} samples for {frames} frames"
                    )
                )
            }
            TimelineError::Unconfirmed { at_end, frames } => write!(
                f,
                "{}",
                trf!(
                    "{frames} Frames {} ohne bestätigende Pakete",
                    "{frames} frames {} without confirming packets",
                    if *at_end {
                        tr!("am Ende", "at the end")
                    } else {
                        tr!("am Anfang", "at the start")
                    }
                )
            ),
        }
    }
}

/// So many gaps [`Report::gap_list`] holds individually.
pub const LISTED_GAPS: usize = 8;

/// A single supplemented gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    /// First zero frame inserted, as a WAV frame.
    pub start: u64,
    /// Number of zero frames inserted.
    pub frames: u64,
}

/// What was added or noticed in the classification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// Zero frames before the first packet.
    pub leading: u64,
    /// Packet timestamps adapted within the jitter window.
    pub adjusted_packets: u64,
    /// Largest adjustment of an earlier or later timestamp in frames.
    pub earliest_adjustment: u64,
    pub latest_adjustment: u64,
    /// Gaps between packets and the supplemented zero frames.
    pub gaps: u32,
    pub gap_frames: u64,
    /// Range from the first to the end of the last gap, in WAV frames.
    pub gap_span: Option<(u64, u64)>,
    /// Properties of the immediately adjacent packets of the first gap.
    pub first_gap: Option<GapPackets>,
    /// The first [`LISTED_GAPS`] gaps in the order of their occurrence.
    pub gap_list: [Option<Gap>; LISTED_GAPS],
    pub discontinuities: u32,
    /// Zero frames after the last packet to the end.
    pub trailing: u64,
}

/// Characteristics of a packet, without the samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketEvidence {
    /// Number of frames in the packet.
    pub frames: u32,
    /// The device has marked the packet as silence.
    pub silent: bool,
    /// Largest amount of a sample.
    pub peak: u16,
}

impl PacketEvidence {
    fn from_packet(packet: &Packet) -> Self {
        Self {
            frames: packet.frames,
            silent: packet.flags.silent,
            peak: if packet.flags.silent {
                0
            } else {
                packet
                    .samples
                    .iter()
                    .map(|sample| sample.unsigned_abs())
                    .max()
                    .unwrap_or(0)
            },
        }
    }
}

/// The packets immediately before and after the first gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapPackets {
    pub before: PacketEvidence,
    pub after: PacketEvidence,
}

/// What goes into the file: Zero frames (number of frames) or nested stereo samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Zeros(u64),
    Samples(Vec<i16>),
}

/// Arranges the packets of a recording according to their timestamp.
pub struct Timeline {
    rate: u64,
    start: u64,
    /// Whether a packet has already been arranged.
    started: bool,
    written: u64,
    report: Report,
    previous_packet: Option<PacketEvidence>,
    /// Since the last `take_new_gaps` supplemented gaps, maximum [`NEW_GAPS_LIMIT`].
    new_gaps: Vec<Gap>,
}

/// So many new gaps keeps [`Timeline`] until picked up; more only counts the [`Report`].
pub const NEW_GAPS_LIMIT: usize = 256;

impl Timeline {
    /// `rate` in Hz; `start` is the timestamp of the recording start in 100ns units.
    pub fn new(rate: u32, start: u64) -> Self {
        Timeline {
            rate: u64::from(rate),
            start,
            started: false,
            written: 0,
            report: Report::default(),
            previous_packet: None,
            new_gaps: Vec::new(),
        }
    }

    /// Gaps since the last call, in the order of their occurrence.
    pub fn take_new_gaps(&mut self) -> Vec<Gap> {
        std::mem::take(&mut self.new_gaps)
    }

    /// A packet up to 2 ms next to the expected space is considered subsequent (rounding and
    /// timestamping noise).
    fn jitter(&self) -> u64 {
        self.rate * 2 / 1000
    }

    /// The status of the report so far.
    pub fn report(&self) -> Report {
        self.report
    }

    /// Allowed deviation: 50 ms plus 200 ppm clock deviation.
    pub fn tolerance(&self, frame: u64) -> u64 {
        self.rate * 50 / 1000 + frame / 5000
    }

    fn by_clock(&self, time: u64) -> Result<u64, TimelineError> {
        if time == 0 || time < self.start {
            return Err(TimelineError::InvalidTime { time });
        }
        let ticks = u128::from(time - self.start) * u128::from(self.rate);
        Ok(u64::try_from((ticks + TICKS_PER_SECOND / 2) / TICKS_PER_SECOND).unwrap_or(u64::MAX))
    }

    /// Arranges a packet and delivers what to write: for a gap, first zero frames, then the
    /// samples.
    ///
    /// # Errors
    ///
    /// See [`TimelineError`]; after that, the recording is no longer reliable.
    pub fn place(&mut self, packet: Packet) -> Result<Vec<Write>, TimelineError> {
        if packet.flags.timestamp_error {
            return Err(TimelineError::TimestampError {
                position: packet.position,
            });
        }
        let expected_samples = packet.frames as usize * 2;
        if !packet.flags.silent && packet.samples.len() != expected_samples {
            return Err(TimelineError::SampleCount {
                frames: packet.frames,
                samples: packet.samples.len(),
            });
        }
        let by_clock = self.by_clock(packet.time)?;
        let evidence = PacketEvidence::from_packet(&packet);
        let first = !self.started;
        let at = if !first && by_clock.abs_diff(self.written) <= self.jitter() {
            if by_clock != self.written {
                self.report.adjusted_packets += 1;
                self.report.earliest_adjustment = self
                    .report
                    .earliest_adjustment
                    .max(self.written.saturating_sub(by_clock));
                self.report.latest_adjustment = self
                    .report
                    .latest_adjustment
                    .max(by_clock.saturating_sub(self.written));
            }
            self.written
        } else {
            by_clock
        };
        if at < self.written {
            return Err(TimelineError::Overlap {
                position: packet.position,
                at,
                written: self.written,
            });
        }
        self.started = true;
        if packet.flags.discontinuity {
            self.report.discontinuities += 1;
        }
        let mut out = Vec::new();
        let missing = at - self.written;
        if first {
            if missing > self.tolerance(at) {
                return Err(TimelineError::Unconfirmed {
                    at_end: false,
                    frames: missing,
                });
            }
            self.report.leading = missing;
        } else if missing > 0 {
            let gap = Gap {
                start: self.written,
                frames: missing,
            };
            if let Some(slot) = self.report.gap_list.iter_mut().find(|gap| gap.is_none()) {
                *slot = Some(gap);
            }
            if self.new_gaps.len() < NEW_GAPS_LIMIT {
                self.new_gaps.push(gap);
            }
            self.report.gaps += 1;
            self.report.gap_frames += missing;
            self.report.gap_span = Some((
                self.report
                    .gap_span
                    .map_or(self.written, |(start, _)| start),
                at,
            ));
            if let (None, Some(before)) = (self.report.first_gap, self.previous_packet) {
                self.report.first_gap = Some(GapPackets {
                    before,
                    after: evidence,
                });
            }
        }
        if missing > 0 {
            out.push(Write::Zeros(missing));
        }
        out.push(if packet.flags.silent {
            Write::Zeros(u64::from(packet.frames))
        } else {
            Write::Samples(packet.samples)
        });
        self.written = at + u64::from(packet.frames);
        self.previous_packet = Some(evidence);
        Ok(out)
    }

    /// Completed until the end date. If more than the tolerance is missing, the end is not
    /// confirmed by packets.
    pub fn finish(&mut self, end: u64) -> Result<Vec<Write>, TimelineError> {
        let end = self.by_clock(end)?;
        let missing = end.saturating_sub(self.written);
        if missing > self.tolerance(end) {
            return Err(TimelineError::Unconfirmed {
                at_end: true,
                frames: missing,
            });
        }
        self.report.trailing = missing;
        self.written += missing;
        Ok(if missing > 0 {
            vec![Write::Zeros(missing)]
        } else {
            Vec::new()
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Testsignale und Messwerte mit im Test festgelegten Wertebereichen; Hilfsfunktionen stehen bei ihrer Verwendung"
)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    /// 100 ns per frame at 48 kHz: 10 000 000 / 48 000.
    fn ticks(frames: u64) -> u64 {
        frames * 10_000_000 / u64::from(RATE)
    }
    const START: u64 = 1_000_000_000;

    fn packet(offset_frames: u64, frames: u32) -> Packet {
        Packet {
            position: 0,
            time: START + ticks(offset_frames),
            frames,
            flags: Flags::default(),
            samples: vec![7; frames as usize * 2],
        }
    }

    fn total(writes: &[Write]) -> u64 {
        writes
            .iter()
            .map(|w| match w {
                Write::Zeros(n) => *n,
                Write::Samples(s) => s.len() as u64 / 2,
            })
            .sum()
    }

    /// An episode without gaps.
    #[test]
    fn contiguous_packets_keep_length() {
        let mut t = Timeline::new(RATE, START);
        let mut all = Vec::new();
        for i in 0..100u64 {
            all.extend(t.place(packet(96 + i * 480, 480)).unwrap());
        }
        all.extend(t.finish(START + ticks(96 + 100 * 480 + 50)).unwrap());
        let report = t.report();
        assert_eq!(report.leading, 96);
        assert_eq!((report.gaps, report.gap_frames), (0, 0));
        assert_eq!(report.trailing, 50);
        assert_eq!(total(&all), 96 + 48_000 + 50);
        assert_eq!(t.written, total(&all));
    }

    #[test]
    fn gap_is_filled_and_counted() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        let writes = t.place(packet(480 + 4800, 480)).unwrap();
        assert_eq!(writes[0], Write::Zeros(4800));
        assert_eq!(t.report().gaps, 1);
        assert_eq!(t.report().gap_frames, 4800);
        assert_eq!(t.report().gap_span, Some((480, 5280)));
        assert_eq!(t.written, 480 + 4800 + 480);
    }

    #[test]
    fn gap_span_covers_first_through_last_gap_without_counting_audio_between_them() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        t.place(packet(480 + 1241, 480)).unwrap();
        t.place(packet(480 + 1241 + 480 + 240, 480)).unwrap();
        let report = t.report();
        assert_eq!(report.gaps, 2);
        assert_eq!(report.gap_frames, 1481);
        assert_eq!(report.gap_span, Some((480, 2441)));
        assert_eq!(
            report.gap_list[..3],
            [
                Some(Gap {
                    start: 480,
                    frames: 1241
                }),
                Some(Gap {
                    start: 2201,
                    frames: 240
                }),
                None
            ]
        );
    }

    #[test]
    fn new_gaps_are_handed_out_once() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        assert_eq!(t.take_new_gaps(), Vec::<Gap>::new());
        t.place(packet(480 + 240, 480)).unwrap();
        assert_eq!(
            t.take_new_gaps(),
            vec![Gap {
                start: 480,
                frames: 240
            }]
        );
        assert_eq!(t.take_new_gaps(), Vec::<Gap>::new());
    }

    #[test]
    fn gap_list_keeps_the_first_gaps_and_still_counts_all() {
        let mut t = Timeline::new(RATE, START);
        let mut at = 0;
        t.place(packet(at, 480)).unwrap();
        for _ in 0..LISTED_GAPS + 2 {
            at += 480 + 240;
            t.place(packet(at, 480)).unwrap();
        }
        let report = t.report();
        assert_eq!(report.gaps, u32::try_from(LISTED_GAPS).unwrap() + 2);
        assert!(report.gap_list.iter().all(Option::is_some));
        assert_eq!(
            report.gap_list[LISTED_GAPS - 1],
            Some(Gap {
                start: 480 * 8 + 240 * 7,
                frames: 240
            })
        );
    }

    #[test]
    fn first_gap_records_adjacent_packet_evidence_without_replacing_it() {
        let mut t = Timeline::new(RATE, START);
        let mut first = packet(0, 480);
        first.samples[0] = i16::MIN;
        t.place(first).unwrap();
        let mut second = packet(480 + 1094, 480);
        second.flags.silent = true;
        second.samples.clear();
        t.place(second).unwrap();
        let expected = GapPackets {
            before: PacketEvidence {
                frames: 480,
                silent: false,
                peak: 32768,
            },
            after: PacketEvidence {
                frames: 480,
                silent: true,
                peak: 0,
            },
        };
        assert_eq!(t.report().first_gap, Some(expected));
        t.place(packet(480 + 1094 + 480 + 240, 480)).unwrap();
        assert_eq!(t.report().first_gap, Some(expected));
    }

    #[test]
    fn silent_packets_become_zeros_of_their_length() {
        let mut t = Timeline::new(RATE, START);
        let mut p = packet(0, 480);
        p.flags.silent = true;
        p.samples.clear();
        assert_eq!(t.place(p).unwrap(), [Write::Zeros(480)]);
        assert_eq!(t.written, 480);
    }

    #[test]
    fn discontinuity_is_counted_and_gap_taken_from_timestamp() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        let mut p = packet(480 + 960, 480);
        p.flags.discontinuity = true;
        let writes = t.place(p).unwrap();
        assert_eq!(writes[0], Write::Zeros(960));
        assert_eq!(t.report().discontinuities, 1);
        // Discontinuity without jump in position: only counted.
        let mut p = packet(1920, 480);
        p.flags.discontinuity = true;
        assert_eq!(t.place(p).unwrap().len(), 1);
        assert_eq!(t.report().discontinuities, 2);
    }

    #[test]
    fn overlap_is_an_error() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        let result = t.place(packet(100, 480));
        assert!(
            matches!(result, Err(TimelineError::Overlap { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn invalid_or_flagged_timestamps_are_errors() {
        let mut t = Timeline::new(RATE, START);
        let mut p = packet(0, 480);
        p.flags.timestamp_error = true;
        assert!(matches!(
            t.place(p),
            Err(TimelineError::TimestampError { .. })
        ));
        for time in [0, START - 1] {
            let mut p = packet(0, 480);
            p.time = time;
            assert!(matches!(t.place(p), Err(TimelineError::InvalidTime { .. })));
        }
        assert!(matches!(
            t.finish(START - 1),
            Err(TimelineError::InvalidTime { .. })
        ));
    }

    #[test]
    fn late_first_packet_or_missing_end_are_errors() {
        let mut t = Timeline::new(RATE, START);
        let result = t.place(packet(48_000, 480));
        assert!(
            matches!(
                result,
                Err(TimelineError::Unconfirmed { at_end: false, .. })
            ),
            "{result:?}"
        );
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        let result = t.finish(START + ticks(48_000));
        assert!(
            matches!(result, Err(TimelineError::Unconfirmed { at_end: true, .. })),
            "{result:?}"
        );
        // Completely without packets: above the tolerance an error, below it empty.
        let mut t = Timeline::new(RATE, START);
        assert!(t.finish(START + ticks(48_000)).is_err());
        let mut t = Timeline::new(RATE, START);
        assert_eq!(total(&t.finish(START + ticks(100)).unwrap()), 100);
    }

    #[test]
    fn packets_after_the_end_time_are_kept() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 4800)).unwrap();
        assert_eq!(t.finish(START + ticks(1000)).unwrap(), Vec::<Write>::new());
        assert_eq!(t.written, 4800);
        assert_eq!(t.report().trailing, 0);
    }

    #[test]
    fn wrong_sample_count_is_an_error() {
        let mut t = Timeline::new(RATE, START);
        let mut p = packet(0, 480);
        p.samples.pop();
        assert!(matches!(t.place(p), Err(TimelineError::SampleCount { .. })));
    }

    /// As with the real process loopback: position always 0, timestamp with noise.
    #[test]
    fn packets_follow_timestamps() {
        let mut t = Timeline::new(RATE, START);
        let mut all = Vec::new();
        for i in 0..100u64 {
            // ±1 ms noise is counted as subsequent.
            let noise = [0, 48, 0, 0, 40][i as usize % 5];
            all.extend(t.place(packet(100 + i * 480 + noise, 480)).unwrap());
        }
        assert_eq!(t.report().leading, 100);
        assert_eq!(t.report().gaps, 0);
        assert_eq!(total(&all), 100 + 48_000);
        // Missing packets: Gap by timestamp.
        let writes = t.place(packet(100 + 48_000 + 4800, 480)).unwrap();
        assert_eq!(writes[0], Write::Zeros(4800));
        assert_eq!((t.report().gaps, t.report().gap_frames), (1, 4800));
    }

    #[test]
    fn reports_adjustments_without_treating_them_as_proven_gaps() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        t.place(packet(480 - 96, 480)).unwrap();
        t.place(packet(960 + 48, 480)).unwrap();
        t.place(packet(1440, 480)).unwrap();
        let report = t.report();
        assert_eq!(report.adjusted_packets, 2);
        assert_eq!(report.earliest_adjustment, 96);
        assert_eq!(report.latest_adjustment, 48);
        assert_eq!(report.gaps, 0);
    }

    #[test]
    fn overlap_and_flagged_timestamps_are_errors() {
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        let result = t.place(packet(200, 480));
        assert!(
            matches!(result, Err(TimelineError::Overlap { .. })),
            "{result:?}"
        );
        let mut t = Timeline::new(RATE, START);
        t.place(packet(0, 480)).unwrap();
        let mut p = packet(480, 480);
        p.flags.timestamp_error = true;
        assert!(matches!(
            t.place(p),
            Err(TimelineError::TimestampError { .. })
        ));
    }
}
