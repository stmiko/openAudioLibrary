#![forbid(unsafe_code)]

use crate::{tr, trf};
use serde::{Deserialize, Serialize};

/// Track of the web player with the track ID from the page.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Track {
    pub id: String,
    pub title: String,
}

/// Message of the page script to the app, as JSON with the field `type`.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Detected {
        tracks: Vec<Track>,
    },
    Add {
        track: Track,
        /// Length as the page displays it in the line of the track (`m:ss`), if there is
        /// one.
        #[serde(default)]
        duration: Option<String>,
        /// Playlist if the track is a line of the open playlist.
        #[serde(default)]
        playlist: Option<Playlist>,
        /// Artist, album and year from the line of the track, if the page shows it.
        #[serde(default)]
        details: Option<TrackDetails>,
    },
    NowPlaying {
        title: Option<String>,
        /// Artist and album from the media metadata of the site.
        #[serde(default)]
        artist: Option<String>,
        #[serde(default)]
        album: Option<String>,
        /// Address of the image from the media metadata, for diagnosis only.
        #[serde(default)]
        artwork: Option<String>,
    },
    /// Cover image from the media metadata for the reported track text.
    NowPlayingCover {
        title: String,
        bytes: Vec<u8>,
    },
    /// Cover image to a queued track, from its line or from the track page.
    TrackCover {
        track: String,
        bytes: Vec<u8>,
    },
    /// Details from the track page; comes after the cover of the same track.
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
    /// Short description of every media element when there is not exactly one, only for the
    /// log: which elements make the state `multiple_media`.
    MediaElements {
        elements: Vec<String>,
    },
    /// Buffered time ranges of the media element in seconds, only for the log.
    MediaBuffered {
        ranges: Vec<[f64; 2]>,
        position: Option<f64>,
    },
    RecognitionReady,
    AnalysisResult {
        id: u32,
        tracks: Vec<Track>,
        /// Only available for playlist lines; missing for other sites.
        #[serde(default)]
        details: Vec<TrackDetails>,
        /// Only available on an open playlist.
        #[serde(default)]
        playlist: Option<Playlist>,
        /// Counted page structure, only if at most one track was found; goes unchanged in
        /// the log.
        #[serde(default)]
        structure: Option<serde_json::Value>,
    },
    /// Cover image of a track from a page analysis, as JPEG bytes.
    Cover {
        analysis: u32,
        track: String,
        bytes: Vec<u8>,
    },
    OpenAnalysis,
}

/// True, if the message comes from the page of the web player.
pub fn from_webplayer(scheme: Option<&str>, host: Option<&str>) -> bool {
    scheme == Some("https") && host == Some("music.amazon.de")
}

/// Read a message from the page.
pub fn parse(body: &str) -> Result<Message, String> {
    // A cover image up to 1 MiB comes as a list of numbers, i.e. with up to four characters
    // per byte.
    if body.len() > 4_500_000 {
        return Err(tr!("Nachricht ist zu groß", "Message is too large").into());
    }
    serde_json::from_str(body)
        .map_err(|error| trf!("Ungültige Nachricht: {error}", "Invalid message: {error}"))
}

/// Playlist in which a track is queued.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Playlist {
    /// ID from the address `/user-playlists/<ID>` or `/albums/<ID>`.
    pub id: String,
    /// Name, as far as the page shows it; origin in `source`.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// Track IDs of the lines; only in the page analysis.
    #[serde(default)]
    pub tracks: Vec<String>,
}

impl Playlist {
    /// Name for the subfolder: the shown name, otherwise the ID. `None` if both are
    /// unusable.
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

/// Additional information of a playlist line for the track selection.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct TrackDetails {
    pub id: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration: Option<String>,
    /// Release year from the header of an album page, four digits.
    #[serde(default)]
    pub year: Option<String>,
}

impl TrackDetails {
    /// Rejects an invalid ID entirely and individual information that is too long, contains
    /// control characters or does not have the form `M:SS`, `MM:SS` or `H:MM:SS` for the
    /// duration.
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

/// Seconds from a duration of the form `M:SS`, `MM:SS` or `H:MM:SS`.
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

/// Media event that triggered an interruption; times in seconds.
#[derive(Clone, Debug, Deserialize)]
pub struct InterruptionTrigger {
    pub event: String,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    /// Whether the media element was paused, and whether the page still showed the same
    /// track; only for the log.
    pub paused: Option<bool>,
    pub same_track: Option<bool>,
}

/// Limit of a track that reports the page script.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackBoundary {
    Start,
    End,
    Interrupted,
}

/// Reason the page script reports for an interruption.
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

impl InterruptionReason {
    /// German text for the advertisement.
    pub fn description(self) -> &'static str {
        match self {
            Self::ElementRemoved => tr!(
                "Player wurde von der Seite entfernt",
                "player was removed from the page"
            ),
            Self::MultipleMedia => tr!(
                "mehrere Player auf der Seite, Zuordnung unklar",
                "several players on the page, assignment unclear"
            ),
            Self::Seeking => tr!("im Titel gesprungen", "jumped within the track"),
            Self::Loop => tr!("Wiederholung ist eingeschaltet", "repeat is switched on"),
            Self::PlaybackRate => tr!(
                "Wiedergabegeschwindigkeit ist nicht normal",
                "playback speed is not normal"
            ),
            Self::InvalidTimes => tr!(
                "Player meldet keine gültige Zeit",
                "player reports no valid time"
            ),
            Self::Emptied => tr!(
                "Titel wurde aus dem Player entladen",
                "track was unloaded from the player"
            ),
            Self::Error => tr!(
                "Player meldet einen Wiedergabefehler",
                "player reports a playback error"
            ),
            Self::Loadstart => tr!("Player hat neu geladen", "player reloaded"),
            Self::Waiting => tr!("Wiedergabe wartete auf Daten", "playback waited for data"),
            Self::Stalled => tr!("Laden ist ins Stocken geraten", "loading stalled"),
            Self::ClockRegression => tr!(
                "Zeitmessung lief rückwärts",
                "time measurement ran backwards"
            ),
            Self::BackwardProgress => {
                tr!("Wiedergabe ist zurückgesprungen", "playback jumped back")
            }
            Self::ForwardProgress => tr!("Wiedergabe ist vorgesprungen", "playback jumped forward"),
            Self::ClockMismatch => tr!(
                "Wiedergabe lief nicht gleichmäßig",
                "playback did not run evenly"
            ),
            Self::DurationChanged => tr!(
                "gemeldete Titellänge hat sich geändert",
                "reported track length changed"
            ),
            Self::EndUnconfirmed => tr!(
                "Titelende ließ sich nicht sicher zuordnen",
                "track end could not be assigned reliably"
            ),
            Self::TrackChanged => tr!("anderer Titel wurde angezeigt", "another track was shown"),
            Self::SourceChanged => tr!(
                "Player hat die Quelle gewechselt",
                "player changed the source"
            ),
            Self::Paused => tr!("Wiedergabe angehalten", "Playback paused"),
        }
    }
}

/// Events of the media element reporting the page for the log. Unknown names reject
/// deserialization.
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

impl MediaEventKind {
    /// Name of the event as in the browser.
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

/// State of the player as the page script reports it.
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

impl PlaybackState {
    /// German text for the advertisement.
    pub fn description(self) -> &'static str {
        match self {
            Self::NoMedia => tr!("Kein Titel geladen", "No track loaded"),
            Self::MultipleMedia => tr!(
                "Mehrere Player auf der Seite, Zuordnung unklar",
                "Several players on the page, assignment unclear"
            ),
            Self::Loading => tr!("Titel wird geladen", "Track loading"),
            Self::DurationUnavailable => tr!(
                "Titellänge noch nicht bekannt",
                "Track length not known yet"
            ),
            Self::Seeking => tr!(
                "Springt zu einer anderen Stelle",
                "Jumping to another position"
            ),
            Self::Ended => tr!("Titel zu Ende gespielt", "Track played to the end"),
            Self::Paused => tr!("Wiedergabe angehalten", "Playback paused"),
            Self::Playing => tr!("Wiedergabe läuft", "Playing"),
        }
    }
}

impl Track {
    /// Track ID from 1 to 64 ASCII letters or digits; track not empty, maximum 1024 bytes,
    /// without control characters.
    pub fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 64
            && self.id.chars().all(|c| c.is_ascii_alphanumeric())
            && !self.title.trim().is_empty()
            && self.title.len() <= 1024
            && !self.title.chars().any(char::is_control)
    }
}

/// Hangs a valid track if its ID is still missing; `true` if it was attached.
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
            playlist(Some(" Summer "), id).folder_name().as_deref(),
            Some("Summer")
        );
        assert_eq!(playlist(None, id).folder_name().as_deref(), Some(id));
        assert_eq!(playlist(Some("  "), id).folder_name().as_deref(), Some(id));
        assert_eq!(playlist(None, "../x").folder_name(), None);
        let message: Message = serde_json::from_str(
            r#"{"type":"add","track":{"id":"B0A","title":"T"},"duration":null,"playlist":{"id":"abc","name":"List","source":"tile"}}"#,
        )
        .unwrap();
        let Message::Add { playlist, .. } = message else {
            panic!("Add expected");
        };
        assert_eq!(
            playlist.and_then(|p| p.folder_name()).as_deref(),
            Some("List")
        );
    }

    #[test]
    fn analysis_result_carries_checked_details_and_covers() {
        let message: Message = serde_json::from_str(
            r#"{"type":"analysis_result","id":3,"tracks":[{"id":"B0A","title":"One"}],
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
            panic!("wrong message type");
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
        // Older messages without details remain valid.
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
            title: "Test track".into(),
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
        let message = r#"{"type":"media_buffered","ranges":[[0,12.5],[30,40.25]],"position":2.1}"#;
        assert!(matches!(
            serde_json::from_str::<Message>(message),
            Ok(Message::MediaBuffered { ranges, position: Some(_) })
                if ranges == [[0.0, 12.5], [30.0, 40.25]]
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
        assert_eq!(year("04 MAY 2012"), None);
    }
}
