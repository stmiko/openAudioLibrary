use crate::{
    output_folder,
    tracks::{InterruptionReason, InterruptionTrigger, Track},
};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

pub type Outputs = HashMap<String, PathBuf>;

const NOT_REPORTED: &str = "nicht gemeldet";

/// Letzte Abbruchdiagnose je Titel-ID.
pub type Aborts = HashMap<String, Abort>;

/// Bei einem Abbruch gemeldete Angaben. Medienzeiten sind Sekunden.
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

    pub fn summary(&self) -> &str {
        match self.reason {
            Some(reason) => reason.description(),
            None => self.app_reason.as_deref().unwrap_or(NOT_REPORTED),
        }
    }

    pub fn details(&self, id: &str) -> String {
        let timestamp = self.utc_ms.map_or_else(
            || NOT_REPORTED.to_owned(),
            |ms| {
                let (year, month, day, hour, minute, second, millis) =
                    crate::app_log::utc_parts(ms);
                format!(
                    "{day:02}.{month:02}.{year} {hour:02}:{minute:02}:{second:02}.{millis:03} UTC"
                )
            },
        );
        let seconds = |value: Option<f64>| {
            value.map_or_else(|| NOT_REPORTED.to_owned(), |value| format!("{value:.3} s"))
        };
        let reason = self
            .reason
            .map_or(NOT_REPORTED, InterruptionReason::description);
        let event = self.event.as_deref().unwrap_or(NOT_REPORTED);
        format!(
            "Zeitpunkt: {timestamp}\nTitel-ID: {id}\nGemeldeter Mediengrund: {reason}\nMedienereignis: {event}\nPosition: {}\nDauer: {}",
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

pub fn aborts_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-aborts.json"))
}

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
                    "Ungültige Abbruchdiagnose",
                ));
            }
            Ok(aborts)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Aborts::new()),
        Err(error) => Err(error),
    }
}

pub fn save_aborts(path: &Path, aborts: &Aborts) -> io::Result<()> {
    let bytes = serde_json::to_vec(aborts).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

/// Bekannte Laufzeit je Titel-ID in Sekunden.
pub type Durations = HashMap<String, f64>;

fn valid_duration(id: &str, seconds: f64) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric())
        && seconds.is_finite()
        && seconds > 0.0
        && seconds < 86_400.0
}

pub fn durations_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-durations.json"))
}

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
                    "Ungültige Laufzeit in der Aufgabenliste",
                ));
            }
            Ok(durations)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Durations::new()),
        Err(error) => Err(error),
    }
}

pub fn save_durations(path: &Path, durations: &Durations) -> io::Result<()> {
    if durations
        .iter()
        .any(|(id, seconds)| !valid_duration(id, *seconds))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Ungültige Laufzeit in der Aufgabenliste",
        ));
    }
    let bytes = serde_json::to_vec(durations).map_err(io::Error::other)?;
    output_folder::atomic_write(path, &bytes)
}

pub fn outputs_path() -> io::Result<PathBuf> {
    Ok(output_folder::app_data_dir()?.join("task-outputs.json"))
}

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
            "Ungültiger Status einer Aufgabenausgabe",
        ));
    }
    Ok(())
}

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
            "Ungültige oder doppelte Titel in der Aufgabenliste",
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
            title: "Testtitel".into(),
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
    fn unverified_outputs_survive_restart_and_invalid_data_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outputs.json");
        let output = dir.path().join("Ungeprueft.flac");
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
