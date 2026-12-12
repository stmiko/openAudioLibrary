#![forbid(unsafe_code)]

use crate::tracks::Track;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Section of a track in the automatic recording. At `Preroll`, the time is the end of the
/// lead, otherwise the deadline for the section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    StartingCapture,
    Preroll(Instant),
    WaitingForPlayback(Instant),
    Playing(Instant),
    Stopping,
    WaitingForSilence {
        deadline: Instant,
        quiet_since: Option<Instant>,
    },
}

/// Automatic recording of a track list, one track at a time. Each track ID occurs at most
/// once.
pub struct Run {
    current: Track,
    remaining: VecDeque<Track>,
    seen: HashSet<String>,
    phase: Phase,
}

impl Run {
    /// `None` for an empty list or an invalid track.
    pub fn new(tracks: Vec<Track>) -> Option<Self> {
        if tracks.is_empty() || tracks.iter().any(|track| !track.valid()) {
            return None;
        }
        let mut remaining = VecDeque::from(tracks);
        let current = remaining.pop_front()?;
        let seen = std::iter::once(&current)
            .chain(remaining.iter())
            .map(|track| track.id.clone())
            .collect();
        Some(Self {
            current,
            remaining,
            seen,
            phase: Phase::StartingCapture,
        })
    }

    /// Hangs a track; invalid and already known track IDs are passed over.
    pub fn add(&mut self, track: Track) {
        if track.valid() && self.seen.insert(track.id.clone()) {
            self.remaining.push_back(track);
        }
    }

    /// Takes an unstarted track from the queue; the running track remains.
    pub fn forget(&mut self, id: &str) {
        self.remaining.retain(|track| track.id != id);
        if self.current.id != id {
            self.seen.remove(id);
        }
    }

    /// The running track.
    pub fn track(&self) -> &Track {
        &self.current
    }

    /// The current section of the current track.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The recording is running; after 1 s advance, the playback may start. Acts only in
    /// [`Phase::StartingCapture`].
    pub fn capture_started(&mut self, now: Instant) {
        if self.phase == Phase::StartingCapture {
            self.phase = Phase::Preroll(now + Duration::from_secs(1));
        }
    }

    /// `true` when the lead is over and the playback should start now. From then on, the
    /// player has 30 s to report the start.
    pub fn start_playback(&mut self, now: Instant) -> bool {
        match self.phase {
            Phase::Preroll(deadline) if now >= deadline => {
                self.phase = Phase::WaitingForPlayback(now + Duration::from_secs(30));
                true
            }
            _ => false,
        }
    }

    /// The player plays `track`; `duration` is the track length in seconds. The deadline to
    /// the end will be track length plus 30 s. `false` if section or track does not fit or
    /// the length is invalid.
    pub fn playback_started(&mut self, track: &Track, now: Instant, duration: f64) -> bool {
        if matches!(self.phase, Phase::WaitingForPlayback(_)) && self.matches(track) {
            let Some(deadline) = Duration::try_from_secs_f64(duration)
                .ok()
                .and_then(|duration| duration.checked_add(Duration::from_secs(30)))
                .and_then(|duration| now.checked_add(duration))
            else {
                return false;
            };
            self.phase = Phase::Playing(deadline);
            true
        } else {
            false
        }
    }

    /// The track is played at the end; then the recording is finished. `false` when not
    /// playing `track`.
    pub fn playback_ended(&mut self, track: &Track) -> bool {
        if matches!(self.phase, Phase::Playing(_)) && self.matches(track) {
            self.phase = Phase::Stopping;
            true
        } else {
            false
        }
    }

    /// `true` if a reported interruption of `track` affects the running track.
    pub fn interrupted(&self, track: &Track) -> bool {
        matches!(self.phase, Phase::Playing(_)) && self.matches(track)
    }

    /// `true`, if the start or end of the playback has exceeded the deadline.
    pub fn playback_timed_out(&self, now: Instant) -> bool {
        matches!(self.phase, Phase::WaitingForPlayback(deadline) | Phase::Playing(deadline) if now >= deadline)
    }

    /// Takes over the track text for the running track, which the web player reports for the
    /// same ID. Provides the previous text if it has changed; an invalid text does not
    /// change anything.
    pub fn retitle(&mut self, title: &str) -> Option<String> {
        let renamed = Track {
            id: self.current.id.clone(),
            title: title.to_owned(),
        };
        if !renamed.valid() || renamed.title == self.current.title {
            return None;
        }
        Some(std::mem::replace(&mut self.current, renamed).title)
    }

    /// Places the running track at the beginning of the queue; after `advance`, it is
    /// recorded again.
    pub fn repeat_current(&mut self) {
        self.remaining.push_front(self.current.clone());
    }

    /// Switches to the next track after quitting; then the player may need up to 30 seconds
    /// to become silent. `false` when not finishing or no longer following a track.
    pub fn advance(&mut self, now: Instant) -> bool {
        if self.phase != Phase::Stopping {
            return false;
        }
        let Some(next) = self.remaining.pop_front() else {
            return false;
        };
        self.current = next;
        self.phase = Phase::WaitingForSilence {
            deadline: now + Duration::from_secs(30),
            quiet_since: None,
        };
        true
    }

    /// `Ok(true)` as soon as the player is paused for 5 seconds without interruption; then
    /// the recording of the next track begins. `paused` is the last reported state.
    ///
    /// # Errors
    ///
    /// The break did not come within the deadline of 30 s.
    pub fn ready_for_capture(&mut self, now: Instant, paused: bool) -> Result<bool, ()> {
        if let Phase::WaitingForSilence {
            deadline,
            quiet_since,
        } = &mut self.phase
        {
            if now >= *deadline {
                return Err(());
            }
            if paused {
                let since = *quiet_since.get_or_insert(now);
                if now
                    .checked_duration_since(since)
                    .is_some_and(|elapsed| elapsed >= Duration::from_secs(5))
                {
                    self.phase = Phase::StartingCapture;
                    return Ok(true);
                }
            } else {
                *quiet_since = None;
            }
        }
        Ok(false)
    }

    fn matches(&self, track: &Track) -> bool {
        self.track().id == track.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: id.into(),
        }
    }

    #[test]
    fn retitle_takes_the_players_text_for_the_same_id_only_when_valid() {
        let mut run = Run::new(vec![track("A")]).unwrap();
        assert_eq!(run.retitle("A"), None);
        assert_eq!(run.retitle(" "), None);
        assert_eq!(run.retitle("Neu"), Some("A".into()));
        assert_eq!(run.track().title, "Neu");
        assert_eq!(run.track().id, "A");
    }

    #[test]
    fn repeated_title_comes_again_before_the_rest_of_the_queue() {
        let now = Instant::now();
        let mut run = Run::new(vec![track("A"), track("B")]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(now + Duration::from_secs(1)));
        assert!(run.playback_started(&track("A"), now, 10.0));
        assert!(run.playback_ended(&track("A")));
        run.repeat_current();
        assert!(run.advance(now));
        assert_eq!(run.track().id, "A");
        assert!(matches!(run.phase(), Phase::WaitingForSilence { .. }));
        // Then it goes on with the rest.
        assert_eq!(run.remaining.front().map(|t| t.id.as_str()), Some("B"));
    }

    #[test]
    fn requires_preroll_and_matching_start_and_end_before_advancing() {
        let now = Instant::now();
        let mut run = Run::new(vec![track("A"), track("B")]).unwrap();
        assert!(!run.advance(now));
        run.capture_started(now);
        assert!(!run.start_playback(now + Duration::from_millis(999)));
        assert!(run.start_playback(now + Duration::from_secs(1)));
        assert!(!run.playback_started(&track("B"), now, 10.0));
        assert!(!run.playback_ended(&track("A")));
        let renamed = Track {
            id: "A".into(),
            title: "Andere Anzeige".into(),
        };
        assert!(run.playback_started(&renamed, now, 10.0));
        assert!(!run.playback_ended(&track("B")));
        assert!(run.interrupted(&track("A")));
        assert!(run.playback_ended(&track("A")));
        assert!(run.advance(now));
        assert_eq!(run.track().id, "B");
        assert_eq!(run.ready_for_capture(now, false), Ok(false));
        assert_eq!(run.ready_for_capture(now, true), Ok(false));
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(4), true),
            Ok(false)
        );
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(5), true),
            Ok(true)
        );
        assert_eq!(run.phase(), Phase::StartingCapture);
    }

    #[test]
    fn playback_during_silence_wait_restarts_the_quiet_period() {
        let now = Instant::now();
        let mut run = Run::new(vec![track("A"), track("B")]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(now + Duration::from_secs(2)));
        assert!(run.playback_started(&track("A"), now, 10.0));
        assert!(run.playback_ended(&track("A")));
        assert!(run.advance(now));
        assert_eq!(run.ready_for_capture(now, true), Ok(false));
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(2), false),
            Ok(false)
        );
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(3), true),
            Ok(false)
        );
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(7), true),
            Ok(false)
        );
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(8), true),
            Ok(true)
        );
    }

    #[test]
    fn missing_playback_times_out_without_advancing() {
        let now = Instant::now();
        let mut run = Run::new(vec![track("A")]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(now + Duration::from_secs(2)));
        assert!(!run.playback_timed_out(now + Duration::from_secs(31)));
        assert!(run.playback_timed_out(now + Duration::from_secs(32)));
        assert!(!run.advance(now));
    }

    #[test]
    fn new_tasks_join_only_once_and_paused_wait_times_out() {
        let now = Instant::now();
        let mut run = Run::new(vec![track("A")]).unwrap();
        run.add(track("A"));
        run.add(track("B"));
        run.add(track("B"));
        run.capture_started(now);
        assert!(run.start_playback(now + Duration::from_secs(2)));
        assert!(run.playback_started(&track("A"), now, 10.0));
        assert!(run.playback_ended(&track("A")));
        assert!(run.advance(now));
        assert_eq!(run.track().id, "B");
        assert_eq!(
            run.ready_for_capture(now + Duration::from_secs(30), false),
            Err(())
        );
    }

    #[test]
    fn missing_end_times_out_and_never_completes_the_task() {
        let now = Instant::now();
        let mut run = Run::new(vec![track("A")]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(now + Duration::from_secs(2)));
        assert!(run.playback_started(&track("A"), now, 10.0));
        assert!(!run.playback_timed_out(now + Duration::from_secs(39)));
        assert!(run.playback_timed_out(now + Duration::from_secs(40)));
        assert!(!run.advance(now));
    }

    #[test]
    fn forgotten_title_leaves_the_queue_but_not_the_running_one() {
        let mut run = Run::new(vec![track("A"), track("B"), track("C")]).unwrap();
        run.forget("B");
        run.forget("A");
        assert_eq!(run.track().id, "A");
        assert_eq!(
            run.remaining
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["C"]
        );
        // A forgotten track can be re-lined later.
        run.add(track("B"));
        assert_eq!(run.remaining.len(), 2);
    }
}
