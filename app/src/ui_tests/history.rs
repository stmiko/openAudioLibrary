//! History page and moving entries between history and task list.

use super::*;

#[test]
fn history_days_have_weekday_headings_and_today_is_named() {
    let day = |year, month, day, weekday| output_folder::LocalTime {
        year,
        month,
        day,
        weekday,
        hour: 23,
        minute: 16,
        second: 43,
    };
    let saturday = day(2026, 12, 6, 6);
    let friday = day(2026, 12, 5, 5);
    assert_eq!(
        history_day_heading(Some(friday), Some(saturday)),
        "Friday, 05-12-2026"
    );
    assert_eq!(
        history_day_heading(Some(saturday), Some(saturday)),
        "Today, 06-12-2026"
    );
    assert_eq!(
        history_day_heading(Some(day(2026, 3, 1, 0)), None),
        "Sunday, 01-03-2026"
    );
    assert_eq!(history_day_heading(None, None), "Date unknown");
    // The local time of now matches the date of the subfolders.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let local = output_folder::local_time(now).unwrap();
    assert_eq!(
        format!("{:02}-{:02}-{:04}", local.day, local.month, local.year),
        output_folder::local_day().unwrap()
    );
}

#[test]
fn renamed_file_keeps_its_history_entry_after_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let audio = dir.path().join("Vogue.flac");
    std::fs::write(&audio, b"x").unwrap();
    let other = dir.path().join("Other.flac");
    std::fs::write(&other, b"y").unwrap();
    let entry = |path: &std::path::Path| history_store::Entry {
        path: path.to_path_buf(),
        completed_unix_seconds: 1_796_000_000,
        frames: 48_000,
        sample_rate: 48_000,
        channels: 2,
        title: Some("Vogue".into()),
        started_unix_seconds: None,
        track_id: None,
        artist: None,
        album: None,
        year: None,
        playlist: None,
        note: None,
        file: PathBuf::new(),
    };
    // Stored in other case, as an older entry could have it.
    let stored = dir.path().join("VOGUE.flac");
    history_store::save(&entry(&stored)).unwrap();
    history_store::save(&entry(&other)).unwrap();
    app.refresh_history();

    let renamed = dir.path().join("Vogue - Madonna.flac");
    std::fs::rename(&audio, &renamed).unwrap();
    let mut fields = tag_editor::fields::Fields::default();
    fields.set(tag_editor::fields::Field::Title, Some("Vogue".into()));
    fields.set(tag_editor::fields::Field::Artist, Some("Madonna".into()));
    app.apply_tag_edit(&tag_editor::page::SavedFile {
        path: renamed.clone(),
        fields,
        previous: Some(audio.clone()),
    });

    app.refresh_history();
    let mut paths: Vec<PathBuf> = app.history.iter().map(|entry| entry.path.clone()).collect();
    paths.sort();
    assert_eq!(paths, [other, renamed.clone()]);
    let moved = app
        .history
        .iter()
        .find(|entry| entry.path == renamed)
        .unwrap();
    assert_eq!(moved.artist.as_deref(), Some("Madonna"));
}

#[test]
fn history_entry_can_be_put_back_into_the_task_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks.clear();
    let audio = dir.path().join("Track A.flac");
    std::fs::write(&audio, b"x").unwrap();
    let entry = history_store::Entry {
        path: audio.clone(),
        completed_unix_seconds: 1_796_000_000,
        frames: 48_000,
        sample_rate: 48_000,
        channels: 2,
        title: Some("Track A".into()),
        started_unix_seconds: Some(1_795_999_700),
        track_id: Some("A".into()),
        artist: Some("Band".into()),
        album: Some("Album".into()),
        year: None,
        playlist: Some("The Essential".into()),
        note: None,
        file: PathBuf::new(),
    };
    history_store::save(&entry).unwrap();
    app.refresh_history();
    let file = app.history[0].file.clone();
    app.restore_from_history(&file);
    assert_eq!(app.tasks.len(), 1);
    // The track goes back into the folder of its playlist.
    assert_eq!(
        app.task_playlists.get("A").map(String::as_str),
        Some("The Essential")
    );
    assert_eq!(app.tasks[0].id, "A");
    assert_eq!(app.tasks[0].title, "Track A");
    assert_eq!(
        app.task_tags
            .get("A")
            .and_then(|tags| tags.artist.as_deref()),
        Some("Band")
    );
    assert!(app.history.is_empty());
    assert!(audio.exists(), "the audio file stays");
    // An entry without track ID remains in history.
    let mut manual = entry.clone();
    manual.track_id = None;
    history_store::save(&manual).unwrap();
    app.refresh_history();
    let file = app.history[0].file.clone();
    app.restore_from_history(&file);
    assert_eq!(app.history.len(), 1);
    assert_eq!(app.tasks.len(), 1);
    // The recording log of the same file returns the missing ID.
    app.tasks.clear();
    let reports = output_folder::app_data_dir()
        .unwrap()
        .join(recording_report::FOLDER);
    let report = recording_report::Report {
        track_id: Some("A".into()),
        title: Some("Track A".into()),
        output: Some(audio.clone()),
        ..recording_report::Report::default()
    };
    let report_file = recording_report::save(&reports, "Track A", &report).unwrap();
    app.refresh_history();
    assert_eq!(app.history[0].track_id.as_deref(), Some("A"));
    let file = app.history[0].file.clone();
    app.restore_from_history(&file);
    std::fs::remove_file(report_file).unwrap();
    assert!(app.history.is_empty());
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.tasks[0].id, "A");
}

#[test]
fn history_offers_play_only_for_files_on_disk_and_shows_artist_album_year() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let entry = |title: &str, artist: Option<&str>| history_store::Entry {
        path: dir.path().join(format!("{title}.flac")),
        completed_unix_seconds: 1_796_000_000,
        frames: 48_000,
        sample_rate: 48_000,
        channels: 2,
        title: Some(title.into()),
        started_unix_seconds: Some(1_796_000_000),
        track_id: Some(title.into()),
        artist: artist.map(str::to_owned),
        album: artist.map(|_| "Forever Faithless".to_owned()),
        year: artist.map(|_| "2005".to_owned()),
        playlist: None,
        note: None,
        file: PathBuf::new(),
    };
    std::fs::write(dir.path().join("Da.flac"), b"x").unwrap();
    app.history = vec![entry("Da", Some("Faithless")), entry("Gone", None)];
    app.page = Page::History;
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let input = |events: Vec<egui::Event>| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 900.0),
        )),
        events,
        ..Default::default()
    };
    let output = ctx.run_ui(input(Vec::new()), |ui| app.render_history(ui));
    let texts = shown_texts(&output);
    // Only the existing file gets the button. Without the Windows icon font (macOS) the
    // button shows its name instead of the symbol.
    let play = [TaskAction::Play.symbol(), TaskAction::Play.label()];
    let symbols: Vec<egui::Pos2> = output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if play.contains(&text.galley.text()) => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .collect();
    discard_output(output);
    assert_eq!(symbols.len(), 1, "{texts:?}");
    assert!(texts
        .iter()
        .any(|text| text == "Faithless · Forever Faithless (2005)"));
    assert!(!texts.iter().any(|text| text.starts_with("Artist:")));
    // Click opens the file in the standard player.
    play_file::OPENED.with(|opened| opened.borrow_mut().clear());
    for pressed in [true, false] {
        let pos = symbols[0];
        discard_output(ctx.run_ui(
            input(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ui| app.render_history(ui),
        ));
    }
    assert_eq!(
        play_file::OPENED.with(|opened| opened.borrow().clone()),
        [dir.path().join("Da.flac")]
    );
    // The search also finds artists and album.
    app.search = "faithless".into();
    let output = ctx.run_ui(input(Vec::new()), |ui| app.render_history(ui));
    let texts = shown_texts(&output);
    discard_output(output);
    assert!(texts.iter().any(|text| text == "Da"));
    assert!(!texts.iter().any(|text| text == "Gone"));
}

#[test]
fn history_page_groups_entries_by_day_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let entry = |seconds: u64, title: &str| history_store::Entry {
        path: dir.path().join(format!("{title}.flac")),
        completed_unix_seconds: seconds,
        frames: 48_000,
        sample_rate: 48_000,
        channels: 2,
        title: Some(title.into()),
        started_unix_seconds: Some(seconds - 300),
        track_id: Some(format!("ID{seconds}")),
        artist: None,
        album: None,
        year: None,
        playlist: None,
        note: None,
        file: PathBuf::new(),
    };
    // Two entries 1 minute apart, one two days earlier.
    let base = 1_796_000_000;
    app.history = vec![
        entry(base + 60, "New"),
        entry(base, "Same day"),
        entry(base - 2 * 86_400, "Older"),
    ];
    app.page = Page::History;
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        },
        |ui| app.render_history(ui),
    );
    let texts = shown_texts(&output);
    discard_output(output);
    let headings: Vec<usize> = texts
        .iter()
        .enumerate()
        .filter(|(_, text)| text.contains(", ") && text.matches('-').count() == 2)
        .map(|(index, _)| index)
        .collect();
    let position = |wanted: &str| texts.iter().position(|text| text == wanted).unwrap();
    assert_eq!(headings.len(), 2, "{texts:?}");
    assert!(headings[0] < position("New"));
    assert!(position("New") < position("Same day"));
    assert!(position("Same day") < headings[1]);
    assert!(headings[1] < position("Older"));
    // The start of the order is shown with seconds.
    let time = output_folder::local_time(base + 60 - 300).unwrap();
    let clock = format!("{:02}:{:02}:{:02}", time.hour, time.minute, time.second);
    assert!(texts.contains(&clock), "{texts:?}");

    // A collapsed day shows only its heading.
    let newest = output_folder::local_time(base + 60 - 300).unwrap();
    app.collapsed_history_days
        .insert(Some((newest.year, newest.month, newest.day)));
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        },
        |ui| app.render_history(ui),
    );
    let texts = shown_texts(&output);
    discard_output(output);
    assert_eq!(
        texts
            .iter()
            .filter(|text| text.contains(", ") && text.matches('-').count() == 2)
            .count(),
        2,
        "{texts:?}"
    );
    assert!(!texts.iter().any(|text| text == "New" || text == "Same day"));
    assert!(texts.iter().any(|text| text == "Older"), "{texts:?}");
}
