//! Permanent information about the task list, one JSON file per type in the app data folder.
//!
//! For all loading functions: If the file is missing, this results in an empty state;
//! invalid content is an error. Track IDs consist of 1 to 64 ASCII letters or digits.
//! Written about [`output_folder::atomic_write`].
#![forbid(unsafe_code)]

use crate::tr;
use crate::{
    output_folder,
    tracks::{InterruptionReason, InterruptionTrigger, Track},
};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Saved output file per track ID; only absolute paths.
pub type Outputs = HashMap<String, PathBuf>;

/// Note for each track ID why an existing output has not been transferred to the history,
/// e.g. Gaps in the recording.
pub type Notes = HashMap<String, String>;

/// Shown for a value the web player did not report.
fn not_reported() -> &'static str {
    crate::tr!("nicht gemeldet", "not reported")
}

/// Last termination diagnosis per track ID.
pub type Aborts = HashMap<String, Abort>;

/// Information reported in case of termination. Media time is seconds.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct Abort {
    utc_ms: Option<u64>,
    reason: Option<InterruptionReason>,
    app_reason: Option<String>,
    event: Option<String>,
    position: Option<f64>,
    duration: Option<f64>,
}

impl Abort {
    /// Discards event names that do not consist of 1 to 32 lowercase letters, and negative
    /// or not finite times.
    pub fn new(
        utc_ms: Option<u64>,
        reason: Option<InterruptionReason>,
        app_reason: Option<&str>,
        trigger: Option<&InterruptionTrigger>,
    ) -> Self {
        Self {
            utc_ms,
            reason,
            app_reason: app_reason.map(str::to_owned),
            event: trigger
                .map(|trigger| &trigger.event)
                .filter(|event| valid_event(event))
                .cloned(),
            position: trigger.and_then(|trigger| media_seconds(trigger.position)),
            duration: trigger.and_then(|trigger| media_seconds(trigger.duration)),
        }
    }

    /// Short reason for the list: the media reason, otherwise the reason of the app,
    /// otherwise “not reported”.
    pub fn summary(&self) -> &str {
        match self.reason {
            Some(reason) => reason.description(),
            None => self.app_reason.as_deref().unwrap_or_else(|| not_reported()),
        }
    }

    /// Multi-line text for the detailed view; time in UTC, times in seconds with three
    /// decimal places.
    pub fn details(&self, id: &str) -> String {
        let timestamp = self.utc_ms.map_or_else(
            || not_reported().to_owned(),
            |ms| {
                let (year, month, day, hour, minute, second, millis) = crate::app_log::utc_parts(ms);
                format!("{day:02}-{month:02}-{year:04} {hour:02}:{minute:02}:{second:02}.{millis:03} UTC")
            },
        );
        let seconds = |value: Option<f64>| {
            value.map_or_else(
                || not_reported().to_owned(),
                |value| format!("{value:.3} s"),
            )
        };
        let reason = self
            .reason
            .map_or_else(not_reported, InterruptionReason::description);
        let event = self.event.as_deref().unwrap_or_else(|| not_reported());
        crate::trf!(
            "Zeitpunkt: {timestamp}\nTitel-ID: {id}\nGemeldeter Mediengrund: {reason}\nMedienereignis: {event}\nPosition: {}\nDauer: {}",
            "Time: {timestamp}\nTrack ID: {id}\nReported media reason: {reason}\nMedia event: {event}\nPosition: {}\nDuration: {}",
            seconds(self.position),
            seconds(self.duration),
        )
    }
}

fn valid_event(event: &str) -> bool {
    !event.is_empty() && event.len() <= 32 && event.bytes().all(|c| c.is_ascii_lowercase())
}

fn media_seconds(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value >= 0.0)
}

/// `task-aborts.json` in the data folder of the app.
pub fn aborts_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-aborts.json"))
}

/// Invites the abortion diagnoses.
pub fn load_aborts(path: &Path) -> io::Result<Aborts> {
    match fs::read(path) {
        Ok(bytes) => {
            let aborts: Aborts = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
            if aborts.iter().any(|(id, abort)| {
                id.is_empty()
                    || id.len() > 64
                    || !id.bytes().all(|c| c.is_ascii_alphanumeric())
                    || abort
                        .event
                        .as_deref()
                        .is_some_and(|event| !valid_event(event))
                    || media_seconds(abort.position) != abort.position
                    || media_seconds(abort.duration) != abort.duration
            }) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!("Ungültige Abbruchdiagnose", "Invalid abort diagnosis"),
                ));
            }
            Ok(aborts)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Aborts::new()),
        Err(error) => Err(error),
    }
}

/// Write the termination diagnoses without re-examination; they only occur over
/// [`Abort::new`] or [`load_aborts`].
pub fn save_aborts(path: &Path, aborts: &Aborts) -> io::Result<()> {
    let bytes = serde_json::to_vec(aborts).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

/// Known runtime per track ID in seconds.
pub type Durations = HashMap<String, f64>;

fn valid_duration(id: &str, seconds: f64) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric())
        && seconds.is_finite()
        && seconds > 0.0
        && seconds < 86_400.0
}

/// `task-durations.json` in the data folder of the app.
pub fn durations_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-durations.json"))
}

/// Loads the maturities. Valid are finite values above 0 and below 24 hours.
pub fn load_durations(path: &Path) -> io::Result<Durations> {
    match fs::read(path) {
        Ok(bytes) => {
            let durations: Durations = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if durations
                .iter()
                .any(|(id, seconds)| !valid_duration(id, *seconds))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!(
                        "Ungültige Laufzeit in der Aufgabenliste",
                        "Invalid duration in the task list"
                    ),
                ));
            }
            Ok(durations)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Durations::new()),
        Err(error) => Err(error),
    }
}

/// Stores the durations according to the same rules as [`load_durations`].
pub fn save_durations(path: &Path, durations: &Durations) -> io::Result<()> {
    if durations
        .iter()
        .any(|(id, seconds)| !valid_duration(id, *seconds))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültige Laufzeit in der Aufgabenliste",
                "Invalid duration in the task list"
            ),
        ));
    }
    let bytes = serde_json::to_vec(durations).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

/// Playlist in which a track has been queued, by track ID; the value is the name under which
/// the subfolder is created.
pub type Playlists = HashMap<String, String>;

fn valid_playlist(id: &str, name: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric())
        && !name.trim().is_empty()
        && name.chars().count() <= 200
        && !name.chars().any(char::is_control)
}

/// `task-playlists.json` in the data folder of the app.
pub fn playlists_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-playlists.json"))
}

/// Load the playlists. Names are not empty, have a maximum of 200 characters and no control
/// characters.
pub fn load_playlists(path: &Path) -> io::Result<Playlists> {
    match fs::read(path) {
        Ok(bytes) => {
            let playlists: Playlists = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if playlists.iter().any(|(id, name)| !valid_playlist(id, name)) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!(
                        "Ungültige Playlist in der Aufgabenliste",
                        "Invalid playlist in the task list"
                    ),
                ));
            }
            Ok(playlists)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Playlists::new()),
        Err(error) => Err(error),
    }
}

/// Saves the playlists according to the same rules as [`load_playlists`].
pub fn save_playlists(path: &Path, playlists: &Playlists) -> io::Result<()> {
    if playlists.iter().any(|(id, name)| !valid_playlist(id, name)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültige Playlist in der Aufgabenliste",
                "Invalid playlist in the task list"
            ),
        ));
    }
    let bytes = serde_json::to_vec(playlists).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

/// Paused track IDs: They remain in the list, but the automatic recording skips them.
pub type Paused = std::collections::BTreeSet<String>;

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// `task-paused.json` in the data folder of the app.
pub fn paused_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-paused.json"))
}

/// Loads the paused track IDs.
pub fn load_paused(path: &Path) -> io::Result<Paused> {
    match fs::read(path) {
        Ok(bytes) => {
            let paused: Paused = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if !paused.iter().all(|id| valid_id(id)) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!(
                        "Ungültige Titel-ID bei den pausierten Aufgaben",
                        "Invalid track ID among the paused tasks"
                    ),
                ));
            }
            Ok(paused)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Paused::new()),
        Err(error) => Err(error),
    }
}

/// Saves the paused track IDs.
pub fn save_paused(path: &Path, paused: &Paused) -> io::Result<()> {
    if !paused.iter().all(|id| valid_id(id)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültige Titel-ID bei den pausierten Aufgaben",
                "Invalid track ID among the paused tasks"
            ),
        ));
    }
    let bytes = serde_json::to_vec(paused).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

/// Artist and album per track ID, as the page analysis showed; they are written as tags when
/// the recording is saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct TrackTags {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
}

/// Track information per track ID.
pub type Tags = HashMap<String, TrackTags>;

fn valid_tag_text(value: Option<&str>) -> bool {
    value.is_none_or(|text| {
        !text.trim().is_empty()
            && text.chars().count() <= 512
            && !text.chars().any(char::is_control)
    })
}

fn valid_tags(id: &str, tags: &TrackTags) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric())
        && valid_tag_text(tags.artist.as_deref())
        && valid_tag_text(tags.album.as_deref())
}

/// `task-tags.json` in the data folder of the app.
pub fn tags_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-tags.json"))
}

/// Loads the track information. Artists and album are not empty, have a maximum of 512
/// characters and no tax characters; the year is not checked.
pub fn load_tags(path: &Path) -> io::Result<Tags> {
    match fs::read(path) {
        Ok(bytes) => {
            let tags: Tags = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if tags.iter().any(|(id, tags)| !valid_tags(id, tags)) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!(
                        "Ungültige Titelangaben in der Aufgabenliste",
                        "Invalid track details in the task list"
                    ),
                ));
            }
            Ok(tags)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Tags::new()),
        Err(error) => Err(error),
    }
}

/// Stores the track specifications according to the same rules as [`load_tags`].
pub fn save_tags(path: &Path, tags: &Tags) -> io::Result<()> {
    if tags.iter().any(|(id, tags)| !valid_tags(id, tags)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültige Titelangaben in der Aufgabenliste",
                "Invalid track details in the task list"
            ),
        ));
    }
    let bytes = serde_json::to_vec(tags).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

/// Largest cover image that is stored; this is how much the page loads at most.
const MAX_COVER_BYTES: usize = 1024 * 1024;

/// Path `<Track-ID>.jpg` in `folder`. Does not check whether the file exists.
///
/// # Errors
///
/// `InvalidInput` for an invalid track ID.
pub fn cover_file(folder: &Path, id: &str) -> io::Result<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!(
                "Ungültige Titel-ID für das Coverbild",
                "Invalid track ID for the cover image"
            ),
        ));
    }
    Ok(folder.join(format!("{id}.jpg")))
}

/// Folder `task-covers` in the data folder of the app.
pub fn covers_dir() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-covers"))
}

/// Saves a JPEG up to 1 MiB and creates `folder` as needed.
pub fn save_cover(folder: &Path, id: &str, jpeg: &[u8]) -> io::Result<()> {
    if jpeg.len() > MAX_COVER_BYTES || !jpeg.starts_with(&[0xFF, 0xD8]) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Coverbild ist kein JPEG oder zu groß",
                "Cover image is not a JPEG or too large"
            ),
        ));
    }
    let path = cover_file(folder, id)?;
    fs::create_dir_all(folder)?;
    output_folder::atomic_write(&path, jpeg)
}

/// Cover image of a track; `None` if none is stored.
pub fn load_cover(folder: &Path, id: &str) -> io::Result<Option<Vec<u8>>> {
    match fs::read(cover_file(folder, id)?) {
        Ok(bytes) if bytes.len() <= MAX_COVER_BYTES => Ok(Some(bytes)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Gespeichertes Coverbild ist zu groß",
                "Stored cover image is too large"
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Remove the cover image; if it is already missing, this is not a mistake.
pub fn remove_cover(folder: &Path, id: &str) -> io::Result<()> {
    match fs::remove_file(cover_file(folder, id)?) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// `task-outputs.json` in the data folder of the app.
pub fn outputs_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-outputs.json"))
}

/// Loads the output files per track ID.
pub fn load_outputs(path: &Path) -> io::Result<Outputs> {
    match fs::read(path) {
        Ok(bytes) => {
            let outputs: Outputs = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            validate_outputs(&outputs)?;
            Ok(outputs)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Outputs::new()),
        Err(error) => Err(error),
    }
}

/// Saves the output files; relative paths are rejected.
pub fn save_outputs(path: &Path, outputs: &Outputs) -> io::Result<()> {
    validate_outputs(outputs)?;
    let bytes = serde_json::to_vec(outputs)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    output_folder::atomic_write(path, &bytes)
}

fn validate_outputs(outputs: &Outputs) -> io::Result<()> {
    if outputs.iter().any(|(id, path)| {
        id.is_empty()
            || id.len() > 64
            || !id.chars().all(|c| c.is_ascii_alphanumeric())
            || !path.is_absolute()
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültiger Status einer Aufgabenausgabe",
                "Invalid status of a task output"
            ),
        ));
    }
    Ok(())
}

/// `task-output-notes.json` in the data folder of the app.
pub fn notes_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-output-notes.json"))
}

/// Invite the clues. A clue has 1 to 2000 bytes.
pub fn load_notes(path: &Path) -> io::Result<Notes> {
    match fs::read(path) {
        Ok(bytes) => {
            let notes: Notes = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            validate_notes(&notes)?;
            Ok(notes)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Notes::new()),
        Err(error) => Err(error),
    }
}

/// Saves the notes according to the same rules as [`load_notes`].
pub fn save_notes(path: &Path, notes: &Notes) -> io::Result<()> {
    validate_notes(notes)?;
    let bytes = serde_json::to_vec(notes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    output_folder::atomic_write(path, &bytes)
}

fn validate_notes(notes: &Notes) -> io::Result<()> {
    if notes.iter().any(|(id, note)| {
        id.is_empty()
            || id.len() > 64
            || !id.chars().all(|c| c.is_ascii_alphanumeric())
            || note.is_empty()
            || note.len() > 2000
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültiger Hinweis zu einer Aufgabenausgabe",
                "Invalid note on a task output"
            ),
        ));
    }
    Ok(())
}

/// Loads the task list from `tasks.json`; invalid or duplicate tracks result in
/// `InvalidData`.
pub fn load() -> io::Result<Vec<Track>> {
    load_from(&output_folder::app_data_dir()?.join("tasks.json"))
}

fn validate(tracks: &[Track]) -> io::Result<()> {
    let mut ids = HashSet::new();
    if tracks
        .iter()
        .any(|track| !track.valid() || !ids.insert(&track.id))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Ungültige oder doppelte Titel in der Aufgabenliste",
                "Invalid or duplicate tracks in the task list"
            ),
        ));
    }
    Ok(())
}

fn load_from(path: &Path) -> io::Result<Vec<Track>> {
    match fs::read(path) {
        Ok(bytes) => {
            let tracks: Vec<Track> = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            validate(&tracks)?;
            Ok(tracks)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Saves the task list; invalid or duplicate tracks are rejected with `InvalidData`.
pub fn save(tracks: &[Track]) -> io::Result<()> {
    save_to(&output_folder::app_data_dir()?.join("tasks.json"), tracks)
}

fn save_to(path: &Path, tracks: &[Track]) -> io::Result<()> {
    validate(tracks)?;
    let bytes = serde_json::to_vec(tracks)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    output_folder::atomic_write(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_tasks_and_rejects_bad_data_without_overwriting() {
        let root = std::env::temp_dir().join(format!("audio-tasks-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("tasks.json");
        assert!(load_from(&path).unwrap().is_empty());
        let track = Track {
            id: "B123".into(),
            title: "Test track".into(),
        };
        save_to(&path, std::slice::from_ref(&track)).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].title, track.title);
        assert!(save_to(&path, &[track.clone(), track]).is_err());
        assert_eq!(load_from(&path).unwrap().len(), 1);
        fs::write(&path, b"not-json").unwrap();
        assert!(load_from(&path).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn durations_survive_restart_and_invalid_values_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("durations.json");
        let mut durations = load_durations(&path).unwrap();
        assert!(durations.is_empty());
        durations.insert("B123".into(), 300.33);
        save_durations(&path, &durations).unwrap();
        assert_eq!(load_durations(&path).unwrap().get("B123"), Some(&300.33));
        for bad in [0.0, -1.0, f64::NAN, 90_000.0] {
            let mut invalid = durations.clone();
            invalid.insert("C1".into(), bad);
            assert!(save_durations(&path, &invalid).is_err(), "{bad}");
        }
        durations.insert("bad/id".into(), 10.0);
        assert!(save_durations(&path, &durations).is_err());
        assert_eq!(load_durations(&path).unwrap().len(), 1);
        fs::write(&path, br#"{"B123":-5}"#).unwrap();
        assert!(load_durations(&path).is_err());
    }

    #[test]
    fn paused_titles_survive_restart_and_bad_ids_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paused.json");
        let mut paused = load_paused(&path).unwrap();
        assert!(paused.is_empty());
        paused.insert("B123".into());
        save_paused(&path, &paused).unwrap();
        assert!(load_paused(&path).unwrap().contains("B123"));
        let mut invalid = paused.clone();
        invalid.insert("bad/id".into());
        assert!(save_paused(&path, &invalid).is_err());
        fs::write(&path, br#"["bad/id"]"#).unwrap();
        assert!(load_paused(&path).is_err());
    }

    #[test]
    fn playlists_survive_restart_and_invalid_values_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("playlists.json");
        let mut playlists = load_playlists(&path).unwrap();
        assert!(playlists.is_empty());
        playlists.insert("B123".into(), "Summer 2026".into());
        save_playlists(&path, &playlists).unwrap();
        assert_eq!(
            load_playlists(&path)
                .unwrap()
                .get("B123")
                .map(String::as_str),
            Some("Summer 2026")
        );
        for bad in [
            "",
            "  ",
            "line
break",
            &"x".repeat(201),
        ] {
            let mut invalid = playlists.clone();
            invalid.insert("C1".into(), bad.to_owned());
            assert!(save_playlists(&path, &invalid).is_err(), "{bad:?}");
        }
        fs::write(&path, br#"{"bad/id":"List"}"#).unwrap();
        assert!(load_playlists(&path).is_err());
    }

    #[test]
    fn tags_and_covers_survive_restart_and_bad_data_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tags.json");
        let mut tags = load_tags(&path).unwrap();
        assert!(tags.is_empty());
        tags.insert(
            "B123".into(),
            TrackTags {
                artist: Some("Artist".into()),
                album: None,
                year: None,
            },
        );
        save_tags(&path, &tags).unwrap();
        assert_eq!(load_tags(&path).unwrap(), tags);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"B123":{"artist":"Artist"}}"#
        );
        let mut bad = tags.clone();
        bad.insert(
            "C1".into(),
            TrackTags {
                artist: Some(
                    "a
b"
                    .into(),
                ),
                album: None,
                year: None,
            },
        );
        assert!(save_tags(&path, &bad).is_err());
        fs::write(&path, br#"{"../x":{}}"#).unwrap();
        assert!(load_tags(&path).is_err());

        let covers = dir.path().join("covers");
        assert_eq!(load_cover(&covers, "B123").unwrap(), None);
        save_cover(&covers, "B123", &[0xFF, 0xD8, 1, 2]).unwrap();
        assert_eq!(
            load_cover(&covers, "B123").unwrap(),
            Some(vec![0xFF, 0xD8, 1, 2])
        );
        assert!(save_cover(&covers, "B123", b"PNG").is_err());
        assert!(save_cover(&covers, "../x", &[0xFF, 0xD8]).is_err());
        remove_cover(&covers, "B123").unwrap();
        remove_cover(&covers, "B123").unwrap();
        assert_eq!(load_cover(&covers, "B123").unwrap(), None);
    }

    #[test]
    fn unverified_outputs_survive_restart_and_invalid_data_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outputs.json");
        let output = dir.path().join("Unverified.flac");
        let mut outputs = load_outputs(&path).unwrap();
        outputs.insert("B123".into(), output.clone());
        save_outputs(&path, &outputs).unwrap();
        assert_eq!(load_outputs(&path).unwrap().get("B123"), Some(&output));
        outputs.insert("bad/id".into(), output);
        assert!(save_outputs(&path, &outputs).is_err());
        assert_eq!(load_outputs(&path).unwrap().len(), 1);
        fs::write(&path, b"not-json").unwrap();
        assert!(load_outputs(&path).is_err());
    }
}
