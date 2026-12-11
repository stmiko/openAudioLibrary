#![forbid(unsafe_code)]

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
        /// Länge, wie die Seite sie in der Zeile des Titels anzeigt (`m:ss`),
        /// falls dort eine steht.
        #[serde(default)]
        duration: Option<String>,
        /// Playlist, wenn der Titel eine Zeile der geöffneten Playlist ist.
        #[serde(default)]
        playlist: Option<Playlist>,
        /// Künstler, Album und Jahr aus der Zeile des Titels, falls die
        /// Seite sie zeigt.
        #[serde(default)]
        details: Option<TrackDetails>,
    },
    NowPlaying {
        title: Option<String>,
        /// Künstler und Album aus den Medien-Metadaten der Seite.
        #[serde(default)]
        artist: Option<String>,
        #[serde(default)]
        album: Option<String>,
        /// Adresse des Bildes aus den Medien-Metadaten, nur zur Diagnose.
        #[serde(default)]
        artwork: Option<String>,
    },
    /// Coverbild aus den Medien-Metadaten zum gemeldeten Titeltext.
    NowPlayingCover {
        title: String,
        bytes: Vec<u8>,
    },
    /// Coverbild zu einem vorgemerkten Titel, aus seiner Zeile oder von der
    /// Titelseite.
    TrackCover {
        track: String,
        bytes: Vec<u8>,
    },
    /// Angaben von der Titelseite; kommt nach dem Cover desselben Titels.
    TrackDetails {
        details: TrackDetails,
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
        /// Nur auf einer geöffneten Playlist vorhanden.
        #[serde(default)]
        playlist: Option<Playlist>,
        /// Gezählter Seitenaufbau, nur wenn höchstens ein Titel gefunden
        /// wurde; geht unverändert ins Protokoll.
        #[serde(default)]
        structure: Option<serde_json::Value>,
    },
    /// Coverbild eines Titels aus einer Seitenanalyse, als JPEG-Bytes.
    Cover {
        analysis: u32,
        track: String,
        bytes: Vec<u8>,
    },
    OpenAnalysis,
}

/// Wahr, wenn die Nachricht von der Seite des Webplayers stammt.
pub fn from_webplayer(scheme: Option<&str>, host: Option<&str>) -> bool {
    scheme == Some("https") && host == Some("music.amazon.de")
}

/// Liest eine Nachricht der Seite.
pub fn parse(body: &str) -> Result<Message, String> {
    // Ein Coverbild bis 1 MiB kommt als Zahlenliste, also mit bis zu vier
    // Zeichen je Byte.
    if body.len() > 4_500_000 {
        return Err("Nachricht ist zu groß".into());
    }
    serde_json::from_str(body).map_err(|error| format!("Ungültige Nachricht: {error}"))
}

/// Playlist, in der ein Titel vorgemerkt wird.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Playlist {
    /// ID aus der Adresse `/user-playlists/<ID>` oder `/albums/<ID>`.
    pub id: String,
    /// Name, soweit die Seite ihn zeigt; Herkunft in `source`.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Titel-IDs der Zeilen; nur in der Seitenanalyse.
    #[serde(default)]
    pub tracks: Vec<String>,
}

impl Playlist {
    /// Name für den Unterordner: der gezeigte Name, sonst die ID. `None`,
    /// wenn beides unbrauchbar ist.
    pub fn folder_name(&self) -> Option<String> {
        let usable = |text: &str| {
            !text.trim().is_empty()
                && text.chars().count() <= 200
                && !text.chars().any(char::is_control)
        };
        let id_valid = self.id.len() <= 64
            && self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-');
        match self.name.as_deref().map(str::trim) {
            Some(name) if usable(name) => Some(name.to_owned()),
            _ if id_valid && usable(&self.id) => Some(self.id.clone()),
            _ => None,
        }
    }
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
    /// Erscheinungsjahr aus dem Kopf einer Album-Seite, vier Ziffern.
    #[serde(default)]
    pub year: Option<String>,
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
        let year = self
            .year
            .filter(|value| value.len() == 4 && value.chars().all(|c| c.is_ascii_digit()));
        Some(Self {
            id: self.id,
            artist: text(self.artist),
            album: text(self.album),
            duration,
            year,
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
            Self::ElementRemoved => "Player wurde von der Seite entfernt",
            Self::MultipleMedia => "mehrere Player auf der Seite, Zuordnung unklar",
            Self::Seeking => "im Titel gesprungen",
            Self::Loop => "Wiederholung ist eingeschaltet",
            Self::PlaybackRate => "Wiedergabegeschwindigkeit ist nicht normal",
            Self::InvalidTimes => "Player meldet keine gültige Zeit",
            Self::Emptied => "Titel wurde aus dem Player entladen",
            Self::Error => "Player meldet einen Wiedergabefehler",
            Self::Loadstart => "Player hat neu geladen",
            Self::Waiting => "Wiedergabe wartete auf Daten",
            Self::Stalled => "Laden ist ins Stocken geraten",
            Self::ClockRegression => "Zeitmessung lief rückwärts",
            Self::BackwardProgress => "Wiedergabe ist zurückgesprungen",
            Self::ForwardProgress => "Wiedergabe ist vorgesprungen",
            Self::ClockMismatch => "Wiedergabe lief nicht gleichmäßig",
            Self::DurationChanged => "gemeldete Titellänge hat sich geändert",
            Self::EndUnconfirmed => "Titelende ließ sich nicht sicher zuordnen",
            Self::TrackChanged => "anderer Titel wurde angezeigt",
            Self::SourceChanged => "Player hat die Quelle gewechselt",
            Self::Paused => "Wiedergabe angehalten",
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
            Self::NoMedia => "Kein Titel geladen",
            Self::MultipleMedia => "Mehrere Player auf der Seite, Zuordnung unklar",
            Self::Loading => "Titel wird geladen",
            Self::DurationUnavailable => "Titellänge noch nicht bekannt",
            Self::Seeking => "Springt zu einer anderen Stelle",
            Self::Ended => "Titel zu Ende gespielt",
            Self::Paused => "Wiedergabe angehalten",
            Self::Playing => "Wiedergabe läuft",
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
    fn playlist_folder_name_prefers_the_shown_name() {
        let playlist = |name: Option<&str>, id: &str| Playlist {
            id: id.into(),
            name: name.map(str::to_owned),
            ..Default::default()
        };
        let id = "340a73f0-6e69-4e35-9b46-a214242451ac";
        assert_eq!(
            playlist(Some(" Sommer "), id).folder_name().as_deref(),
            Some("Sommer")
        );
        assert_eq!(playlist(None, id).folder_name().as_deref(), Some(id));
        assert_eq!(playlist(Some("  "), id).folder_name().as_deref(), Some(id));
        assert_eq!(playlist(None, "../x").folder_name(), None);
        let message: Message = serde_json::from_str(
            r#"{"type":"add","track":{"id":"B0A","title":"T"},"duration":null,"playlist":{"id":"abc","name":"Liste","source":"Kachel"}}"#,
        )
        .unwrap();
        let Message::Add { playlist, .. } = message else {
            panic!("Add erwartet");
        };
        assert_eq!(
            playlist.and_then(|p| p.folder_name()).as_deref(),
            Some("Liste")
        );
    }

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
            ..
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
                year: None,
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
            year: None,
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

    #[test]
    fn release_year_is_kept_only_as_four_digits() {
        let year = |value: &str| {
            serde_json::from_str::<TrackDetails>(&format!(r#"{{"id":"B0A","year":"{value}"}}"#))
                .unwrap()
                .checked()
                .unwrap()
                .year
        };
        assert_eq!(year("2012"), Some("2012".into()));
        assert_eq!(year("12"), None);
        assert_eq!(year("20x2"), None);
        assert_eq!(year("04. MAI 2012"), None);
    }
}
