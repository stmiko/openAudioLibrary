use crate::{output_folder, tracks::Track};
use std::{collections::HashSet, fs, io, path::Path};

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
}
