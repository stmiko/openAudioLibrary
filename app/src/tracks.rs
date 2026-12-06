use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Track {
    pub id: String,
    pub title: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Detected {
        tracks: Vec<Track>,
    },
    Add {
        track: Track,
    },
    NowPlaying {
        title: Option<String>,
    },
    CurrentTrack {
        track: Option<Track>,
    },
    Playback {
        state: Option<PlaybackState>,
    },
    MediaPosition {
        track: Track,
        position: f64,
        #[serde(skip)]
        received_at: Option<u64>,
    },
    TrackBoundary {
        boundary: TrackBoundary,
        track: Track,
        position: f64,
        duration: f64,
        reason: Option<InterruptionReason>,
        trigger: Option<InterruptionTrigger>,
        #[serde(skip)]
        received_at: Option<u64>,
    },
    MediaEvent {
        event: MediaEventKind,
        position: Option<f64>,
        duration: Option<f64>,
        paused: bool,
        track: Option<Track>,
    },
    RecognitionReady,
    AnalysisResult {
        id: u32,
        tracks: Vec<Track>,
        /// Nur für Playlist-Zeilen vorhanden; fehlt bei anderen Seiten.
        #[serde(default)]
        details: Vec<TrackDetails>,
    },
    /// Coverbild eines Titels aus einer Seitenanalyse, als JPEG-Bytes.
    Cover {
        analysis: u32,
        track: String,
        bytes: Vec<u8>,
    },
    OpenAnalysis,
}

/// Zusatzangaben einer Playlist-Zeile für die Titelauswahl.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct TrackDetails {
    pub id: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration: Option<String>,
}

impl TrackDetails {
    /// Verwirft eine ungültige ID ganz und einzelne Angaben, die zu lang
    /// sind, Steuerzeichen enthalten oder bei der Dauer nicht die Form
    /// `M:SS`, `MM:SS` oder `H:MM:SS` haben.
    pub fn checked(self) -> Option<Self> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 64
            && self.id.chars().all(|c| c.is_ascii_alphanumeric());
        if !id_ok {
            return None;
        }
        let text = |value: Option<String>| {
            value
                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|value| {
                    !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
                })
        };
        let duration = self.duration.filter(|value| duration_form(value));
        Some(Self {
            id: self.id,
            artist: text(self.artist),
            album: text(self.album),
            duration,
        })
    }
}

/// Sekunden aus einer Dauer der Form `M:SS`, `MM:SS` oder `H:MM:SS`.
pub fn duration_seconds(value: &str) -> Option<f64> {
    if !duration_form(value) {
        return None;
    }
    let seconds = value.split(':').try_fold(0_u32, |total, part| {
        Some(total * 60 + part.parse::<u32>().ok()?)
    })?;
    (seconds > 0).then_some(f64::from(seconds))
}

fn duration_form(value: &str) -> bool {
    let parts: Vec<&str> = value.split(':').collect();
    let digits = |part: &str, min: usize, max: usize| {
        (min..=max).contains(&part.len()) && part.chars().all(|c| c.is_ascii_digit())
    };
    match parts.as_slice() {
        [minutes, seconds] => digits(minutes, 1, 2) && digits(seconds, 2, 2),
        [hours, minutes, seconds] => {
            digits(hours, 1, 2) && digits(minutes, 2, 2) && digits(seconds, 2, 2)
        }
        _ => false,
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct InterruptionTrigger {
    pub event: String,
    pub position: Option<f64>,
    pub duration: Option<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackBoundary {
    Start,
    End,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InterruptionReason {
    ElementRemoved,
    MultipleMedia,
    Seeking,
    Loop,
    PlaybackRate,
    InvalidTimes,
    Emptied,
    Error,
    Loadstart,
    Waiting,
    Stalled,
    ClockRegression,
    BackwardProgress,
    ForwardProgress,
    ClockMismatch,
    DurationChanged,
    EndUnconfirmed,
    TrackChanged,
    SourceChanged,
    Paused,
}

#[cfg(target_os = "windows")]
impl InterruptionReason {
    pub fn description(self) -> &'static str {
        match self {
            Self::ElementRemoved => "Medienelement entfernt",
            Self::MultipleMedia => "mehrere Medienelemente",
            Self::Seeking => "Positionssuche",
            Self::Loop => "Wiederholung aktiv",
            Self::PlaybackRate => "abweichende Wiedergabegeschwindigkeit",
            Self::InvalidTimes => "ungültige Medienzeit",
            Self::Emptied => "Medienelement geleert",
            Self::Error => "Medienfehler",
            Self::Loadstart => "Medienladevorgang begonnen",
            Self::Waiting => "Warten auf Mediendaten",
            Self::Stalled => "Medienladevorgang stockt",
            Self::ClockRegression => "Beobachtungsuhr rückwärts",
            Self::BackwardProgress => "Medienposition rückwärts",
            Self::ForwardProgress => "Medienposition vorwärts gesprungen",
            Self::ClockMismatch => "Medienfortschritt und Beobachtungszeit weichen ab",
            Self::DurationChanged => "Mediendauer geändert",
            Self::EndUnconfirmed => "Endereignis nicht zuordenbar",
            Self::TrackChanged => "Titelzuordnung geändert",
            Self::SourceChanged => "Medienquelle geändert",
            Self::Paused => "Medienelement pausiert",
        }
    }
}

/// Ereignisse des Medienelements, die die Seite für das Protokoll meldet.
/// Unbekannte Namen weist die Deserialisierung ab.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MediaEventKind {
    Play,
    Playing,
    Pause,
    Ended,
    Seeking,
    Emptied,
    Error,
    Loadstart,
    Timeupdate,
    Durationchange,
    Waiting,
    Stalled,
    Ratechange,
}

#[cfg(target_os = "windows")]
impl MediaEventKind {
    /// Name des Ereignisses wie im Browser.
    pub fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Playing => "playing",
            Self::Pause => "pause",
            Self::Ended => "ended",
            Self::Seeking => "seeking",
            Self::Emptied => "emptied",
            Self::Error => "error",
            Self::Loadstart => "loadstart",
            Self::Timeupdate => "timeupdate",
            Self::Durationchange => "durationchange",
            Self::Waiting => "waiting",
            Self::Stalled => "stalled",
            Self::Ratechange => "ratechange",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    NoMedia,
    MultipleMedia,
    Loading,
    DurationUnavailable,
    Seeking,
    Ended,
    Paused,
    Playing,
}

#[cfg(target_os = "windows")]
impl PlaybackState {
    pub fn description(self) -> &'static str {
        match self {
            Self::NoMedia => "Kein Medienelement",
            Self::MultipleMedia => "Mehrere Medienelemente – nicht eindeutig",
            Self::Loading => "Medienelement lädt",
            Self::DurationUnavailable => "Medienelement meldet keine nutzbare Dauer",
            Self::Seeking => "Medienelement sucht Position",
            Self::Ended => "Medienelement beendet",
            Self::Paused => "Medienelement pausiert",
            Self::Playing => "Medienelement nicht pausiert",
        }
    }
}

impl Track {
    pub fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 64
            && self.id.chars().all(|c| c.is_ascii_alphanumeric())
            && !self.title.trim().is_empty()
            && self.title.len() <= 1024
            && !self.title.chars().any(char::is_control)
    }
}

pub fn add_unique(tasks: &mut Vec<Track>, track: Track) -> bool {
    if !track.valid() || tasks.iter().any(|existing| existing.id == track.id) {
        return false;
    }
    tasks.push(track);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_result_carries_checked_details_and_covers() {
        let message: Message = serde_json::from_str(
            r#"{"type":"analysis_result","id":3,"tracks":[{"id":"B0A","title":"Eins"}],
                "details":[{"id":"B0A","artist":"  Minuit   Machine ","album":"Infrarouge","duration":"04:22"}]}"#,
        )
        .unwrap();
        let Message::AnalysisResult {
            id,
            tracks,
            details,
        } = message
        else {
            panic!("falscher Nachrichtentyp");
        };
        assert_eq!((id, tracks.len()), (3, 1));
        assert_eq!(
            details.into_iter().next().unwrap().checked(),
            Some(TrackDetails {
                id: "B0A".into(),
                artist: Some("Minuit Machine".into()),
                album: Some("Infrarouge".into()),
                duration: Some("04:22".into()),
            })
        );
        // Ältere Meldungen ohne Details bleiben gültig.
        let message: Message =
            serde_json::from_str(r#"{"type":"analysis_result","id":1,"tracks":[]}"#).unwrap();
        assert!(matches!(message, Message::AnalysisResult { details, .. } if details.is_empty()));
        let message: Message = serde_json::from_str(
            r#"{"type":"cover","analysis":3,"track":"B0A","bytes":[255,216,255]}"#,
        )
        .unwrap();
        assert!(
            matches!(message, Message::Cover { analysis: 3, bytes, .. } if bytes == [255, 216, 255])
        );
    }

    #[test]
    fn durations_convert_to_seconds() {
        assert_eq!(duration_seconds("5:00"), Some(300.0));
        assert_eq!(duration_seconds("07:55"), Some(475.0));
        assert_eq!(duration_seconds("1:02:03"), Some(3723.0));
        assert_eq!(duration_seconds("0:00"), None);
        assert_eq!(duration_seconds("5:0"), None);
        assert_eq!(duration_seconds("abc"), None);
    }

    #[test]
    fn details_drop_invalid_parts() {
        let details = |id: &str, duration: &str, album: &str| TrackDetails {
            id: id.into(),
            artist: None,
            album: Some(album.into()),
            duration: Some(duration.into()),
        };
        assert_eq!(details("B0/A", "04:22", "A").checked(), None);
        assert_eq!(details("", "04:22", "A").checked(), None);
        for good in ["4:22", "04:22", "1:02:03"] {
            assert_eq!(
                details("B0A", good, "A")
                    .checked()
                    .unwrap()
                    .duration
                    .as_deref(),
                Some(good)
            );
        }
        for bad in [
            "",
            "4",
            "422",
            "04:2",
            "04:220",
            "x4:22",
            "1:2:03",
            "123:00",
            "1:02:03:04",
        ] {
            assert_eq!(
                details("B0A", bad, "A").checked().unwrap().duration,
                None,
                "{bad}"
            );
        }
        let checked = details("B0A", "04:22", "Al\u{7}bum").checked().unwrap();
        assert_eq!(checked.album, None);
        assert_eq!(
            details("B0A", "04:22", &"x".repeat(513))
                .checked()
                .unwrap()
                .album,
            None
        );
        assert_eq!(
            details("B0A", "04:22", "   ").checked().unwrap().album,
            None
        );
    }

    #[test]
    fn validates_and_deduplicates_tasks() {
        let track = Track {
            id: "B123".into(),
            title: "Testtitel".into(),
        };
        let mut tasks = Vec::new();
        assert!(add_unique(&mut tasks, track.clone()));
        assert!(!add_unique(&mut tasks, track));
        assert!(!add_unique(
            &mut tasks,
            Track {
                id: "../bad".into(),
                title: "Test".into()
            }
        ));
        assert_eq!(tasks.len(), 1);
    }

    #[test]
    fn parses_analysis_button_message() {
        assert!(matches!(
            serde_json::from_str::<Message>(r#"{"type":"open_analysis"}"#),
            Ok(Message::OpenAnalysis)
        ));
        assert!(serde_json::from_str::<Message>(r#"{"type":"unknown_analysis"}"#).is_err());
    }

    #[test]
    fn parses_playback_states_and_rejects_unknown_states() {
        assert!(matches!(
            serde_json::from_str::<Message>(r#"{"type":"playback","state":"seeking"}"#),
            Ok(Message::Playback {
                state: Some(PlaybackState::Seeking)
            })
        ));
        assert!(
            serde_json::from_str::<Message>(r#"{"type":"playback","state":"unrecognized"}"#)
                .is_err()
        );
    }

    #[test]
    fn boundary_receive_time_is_not_taken_from_webplayer_message() {
        let message = r#"{"type":"track_boundary","boundary":"start","track":{"id":"A1","title":"Test"},"position":0.0,"duration":10.0,"received_at":123}"#;
        assert!(matches!(
            serde_json::from_str::<Message>(message),
            Ok(Message::TrackBoundary {
                received_at: None,
                ..
            })
        ));
        let message = r#"{"type":"media_position","track":{"id":"A1","title":"Test"},"position":0.043,"received_at":123}"#;
        assert!(matches!(
            serde_json::from_str::<Message>(message),
            Ok(Message::MediaPosition {
                received_at: None,
                ..
            })
        ));
    }

    #[test]
    fn parses_media_events_and_rejects_unknown_names() {
        let message = r#"{"type":"media_event","event":"durationchange","position":258.223,"duration":262.007,"paused":false,"track":{"id":"A1","title":"Test"}}"#;
        assert!(matches!(
            serde_json::from_str::<Message>(message),
            Ok(Message::MediaEvent {
                event: MediaEventKind::Durationchange,
                position: Some(_),
                duration: Some(_),
                paused: false,
                track: Some(_),
            })
        ));
        let message = r#"{"type":"media_event","event":"loadstart","position":null,"duration":null,"paused":true,"track":null}"#;
        assert!(matches!(
            serde_json::from_str::<Message>(message),
            Ok(Message::MediaEvent {
                event: MediaEventKind::Loadstart,
                position: None,
                duration: None,
                paused: true,
                track: None,
            })
        ));
        assert!(serde_json::from_str::<Message>(&message.replace("loadstart", "click")).is_err());
    }

    #[test]
    fn parses_interruption_reason_and_rejects_unknown_reason() {
        let message = r#"{"type":"track_boundary","boundary":"interrupted","track":{"id":"A1","title":"Test"},"position":1.0,"duration":10.0,"reason":"clock_mismatch"}"#;
        assert!(matches!(
            serde_json::from_str::<Message>(message),
            Ok(Message::TrackBoundary {
                reason: Some(InterruptionReason::ClockMismatch),
                ..
            })
        ));
        assert!(
            serde_json::from_str::<Message>(&message.replace("clock_mismatch", "unknown")).is_err()
        );
    }
}
