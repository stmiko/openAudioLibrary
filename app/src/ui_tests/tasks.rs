//! Tasks page: rows, groups, buttons, pausing and stored task data.

use super::*;

#[test]
fn task_diagnostics_appear_only_when_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let shown = |app: &mut AudioLibraryApp| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        texts
    };
    let texts = shown(&mut app);
    assert!(
        texts.iter().any(|text| text == "Show diagnostics"),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "State: No report yet"),
        "{texts:?}"
    );
    app.show_task_diagnostics = true;
    let texts = shown(&mut app);
    assert!(
        texts.iter().any(|text| text == "State: No report yet"),
        "{texts:?}"
    );
}

#[test]
fn tasks_are_grouped_by_album_and_groups_collapse() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A"), track("B"), track("C")];
    app.task_playlists.clear();
    for id in ["A", "B"] {
        app.task_playlists.insert(id.into(), "Album X".into());
    }
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let shown = |app: &mut AudioLibraryApp| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
            },
        );
        let texts = shown_texts(&output);
        discard_output(output);
        texts
    };
    let has = |texts: &[String], wanted: &str| texts.iter().any(|text| text == wanted);
    // Line number: the last indication “<n>.” before the track; it is at the front of
    // the line, just behind the box.
    let number = |texts: &[String], title: &str| {
        let at = texts.iter().position(|text| text == title)?;
        texts[..at]
            .iter()
            .rev()
            .find(|text| {
                text.strip_suffix('.')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .cloned()
    };
    // Each group counts from 1.
    let texts = shown(&mut app);
    assert!(has(&texts, "Album X (2)"), "{texts:?}");
    assert!(has(&texts, "Without album or playlist (1)"), "{texts:?}");
    assert_eq!(
        number(&texts, "Track A").as_deref(),
        Some("1."),
        "{texts:?}"
    );
    assert_eq!(
        number(&texts, "Track B").as_deref(),
        Some("2."),
        "{texts:?}"
    );
    assert_eq!(
        number(&texts, "Track C").as_deref(),
        Some("1."),
        "{texts:?}"
    );
    app.collapsed_task_groups.insert("Album X".into());
    let texts = shown(&mut app);
    assert!(has(&texts, "Album X (2)"), "{texts:?}");
    assert!(
        !has(&texts, "Track A") && !has(&texts, "Track B"),
        "{texts:?}"
    );
    assert_eq!(
        number(&texts, "Track C").as_deref(),
        Some("1."),
        "{texts:?}"
    );
    // Without any assignment, the list remains without headings and counts through.
    app.task_playlists.clear();
    let texts = shown(&mut app);
    assert!(
        !texts.iter().any(|text| text.contains("Without album")),
        "{texts:?}"
    );
    assert_eq!(
        number(&texts, "Track A").as_deref(),
        Some("1."),
        "{texts:?}"
    );
    assert_eq!(
        number(&texts, "Track C").as_deref(),
        Some("3."),
        "{texts:?}"
    );
}

#[test]
fn fold_arrow_points_right_when_collapsed_and_down_when_open() {
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(12.0, 12.0));
    let [_, tip, _] = fold_arrow(rect, true);
    assert_eq!(tip, egui::pos2(10.0, 6.0));
    let [_, _, tip] = fold_arrow(rect, false);
    assert_eq!(tip, egui::pos2(6.0, 10.0));
}

#[test]
fn waiting_titles_can_be_paused_and_removed_during_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);

    // The running track cannot be paused or removed.
    app.toggle_pause("A");
    assert!(!app.task_paused.contains("A"));
    app.remove_tasks(&["A".into()], false);
    assert_eq!(app.tasks.len(), 4);

    // Pausing is stored and skips B.
    app.toggle_pause("B");
    assert!(app.task_paused.contains("B"));
    assert_eq!(
        app.next_unclaimed_task().map(|track| track.id),
        Some("C".into())
    );
    let path = app.task_paused_path.clone().unwrap();
    assert!(task_store::load_paused(&path).unwrap().contains("B"));

    // Removal during the run: all except the running track.
    app.remove_tasks(&["A".into(), "C".into(), "D".into()], false);
    let left: Vec<_> = app.tasks.iter().map(|track| track.id.as_str()).collect();
    assert_eq!(left, ["A", "B"]);
    assert!(app.slot.automatic_recording.is_some());
    assert!(
        app.track_status.contains("the running track stays"),
        "{}",
        app.track_status
    );

    // Continue making B back to the next track.
    app.toggle_pause("B");
    assert!(!app.task_paused.contains("B"));
    assert_eq!(
        app.next_unclaimed_task().map(|track| track.id),
        Some("B".into())
    );
}

#[test]
fn task_buttons_are_tinted_by_their_action() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A"), track("B")];
    app.task_paused.insert("A".into());
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
        },
    );
    fn collect(shape: &egui::Shape, found: &mut Vec<(String, egui::Color32)>) {
        match shape {
            egui::Shape::Text(text) => {
                if let Some(section) = text.galley.job.sections.first() {
                    found.push((text.galley.text().to_owned(), section.format.color));
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut found);
    }
    discard_output(output);
    let colors = |label: &str| -> Vec<egui::Color32> {
        found
            .iter()
            .filter(|(text, _)| text == label)
            .map(|(_, color)| *color)
            .collect()
    };
    // Without symbol font (as here in the test), the name is on the button. "Paused" and
    // "Noted" are also in the row as a state.
    assert!(colors("Paused").contains(&TaskAction::Paused.colors().0));
    assert!(colors("Queued").contains(&TaskAction::Queued.colors().0));
    assert_eq!(
        colors("Record"),
        [TaskAction::Record.colors().0, TaskAction::Record.colors().0]
    );
    assert_eq!(
        colors("Remove"),
        [TaskAction::Remove.colors().0, TaskAction::Remove.colors().0]
    );
    assert_eq!(TaskAction::Paused.colors().0, GAP_COLOR);
    assert_eq!(TaskAction::Queued.colors().0, TASK_DONE);
}

#[test]
#[cfg(target_os = "windows")]
fn task_buttons_show_symbols_when_the_windows_icon_font_is_there() {
    let fonts = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
    let available = ["SegoeIcons.ttf", "segmdl2.ttf"]
        .iter()
        .any(|name| fonts.join(name).is_file());
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        ..Default::default()
    };
    // The font is valid from the second image.
    discard_output(ctx.run_ui(input(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
    }));
    let output = ctx.run_ui(input(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
    });
    let texts = shown_texts(&output);
    discard_output(output);
    if available {
        // The row also displays the queued status as text, so check only the icon.
        assert!(texts.iter().any(|text| text == TaskAction::Queued.symbol()));
        for action in [TaskAction::Record, TaskAction::Remove] {
            assert!(
                texts.iter().any(|text| text == action.symbol()),
                "{action:?}"
            );
            assert!(
                !texts.iter().any(|text| text == action.label()),
                "{action:?}"
            );
        }
    } else {
        assert!(texts.iter().any(|text| text == "Queued"));
    }
    assert_eq!(
        TaskAction::Remove.hint("Explanation"),
        "Remove
Explanation"
    );
}

#[test]
fn length_shown_next_to_an_added_title_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.task_durations.clear();
    {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Add {
                track: track("A"),
                duration: Some("5:00".into()),
                playlist: None,
                details: None,
            }))
            .unwrap();
        app.poll_tracks();
    }
    assert_eq!(app.task_durations.get(&track("A").id), Some(&300.0));
}

#[test]
fn length_played_before_adding_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.task_durations.clear();
    {
        // First played (not yet queued), then added; the page shows an additional 5:00.
        for message in [
            tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::Start,
                track: track("A"),
                position: 0.0,
                duration: 300.327,
                reason: None,
                trigger: None,
                received_at: None,
            },
            tracks::Message::Add {
                track: track("A"),
                duration: Some("5:00".into()),
                playlist: None,
                details: None,
            },
        ] {
            app.slot.track_sender.send(Ok(message)).unwrap();
        }
        app.poll_tracks();
    }
    assert_eq!(app.task_durations.get(&track("A").id), Some(&300.327));

    // The playback provided only one excerpt: The display of the page applies.
    let mut app = test_app(dir.path());
    app.task_durations.clear();
    {
        for message in [
            tracks::Message::TrackBoundary {
                boundary: tracks::TrackBoundary::Start,
                track: track("B"),
                position: 0.0,
                duration: 30.0,
                reason: None,
                trigger: None,
                received_at: None,
            },
            tracks::Message::Add {
                track: track("B"),
                duration: Some("5:00".into()),
                playlist: None,
                details: None,
            },
        ] {
            app.slot.track_sender.send(Ok(message)).unwrap();
        }
        app.poll_tracks();
    }
    assert_eq!(app.task_durations.get(&track("B").id), Some(&300.0));
}

#[test]
fn playlist_of_an_added_title_is_kept_and_removed_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let path = dir.path().join("task-playlists.json");
    app.task_playlists.clear();
    app.task_playlists_path = Some(path.clone());
    let playlist = |name: Option<&str>| tracks::Playlist {
        id: "340a73f0-6e69-4e35-9b46-a214242451ac".into(),
        name: name.map(str::to_owned),
        source: Some("heading".into()),
        tracks: Vec::new(),
    };
    for (id, list) in [("A", Some(playlist(Some("Summer")))), ("B", None)] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Add {
                track: track(id),
                duration: None,
                playlist: list,
                details: None,
            }))
            .unwrap();
    }
    app.poll_tracks();
    assert_eq!(app.tasks.len(), 2);
    assert_eq!(
        app.task_playlists.get("A").map(String::as_str),
        Some("Summer")
    );
    assert!(!app.task_playlists.contains_key("B"));
    assert_eq!(
        task_store::load_playlists(&path)
            .unwrap()
            .get("A")
            .map(String::as_str),
        Some("Summer")
    );
    // Without a displayed name, the playlist ID applies.
    app.remember_playlist(["B".to_owned()], &playlist(None));
    assert_eq!(
        app.task_playlists.get("B").map(String::as_str),
        Some("340a73f0-6e69-4e35-9b46-a214242451ac")
    );
    app.remove_tasks(&["A".to_owned()], false);
    assert!(!app.task_playlists.contains_key("A"));
    assert!(!task_store::load_playlists(&path).unwrap().contains_key("A"));
}

#[test]
fn speaker_button_toggles_listening() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let ctx = egui::Context::default();
    let rect = std::cell::Cell::new(egui::Rect::NOTHING);
    let frame = |app: &mut AudioLibraryApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            events,
            ..Default::default()
        };
        discard_output(ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let before = ui.cursor().min;
                app.render_listen_button(ui);
                rect.set(egui::Rect::from_min_size(before, egui::vec2(32.0, 22.0)));
            });
        }));
    };
    frame(&mut app, Vec::new());
    // Even without running, the listening can be switched on.
    for (listening, running) in [(true, false), (false, true), (true, true)] {
        app.slot.automatic_recording = running
            .then(|| automatic_recording::Run::new(vec![track("A")]))
            .flatten();
        let pos = rect.get().center();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.listening, listening);
    }
}

#[test]
fn pausing_one_by_one_counts_all_paused_titles() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B", "C"].map(track).to_vec();
    app.toggle_pause("A");
    assert_eq!(
        app.track_status,
        "“Track A” paused; automatic recording skips it."
    );
    app.toggle_pause("B");
    assert_eq!(
        app.track_status,
        "2 tracks paused; automatic recording skips them."
    );
    app.toggle_pause("C");
    assert_eq!(
        app.track_status,
        "3 tracks paused; automatic recording skips them."
    );
}

#[test]
fn selected_titles_are_paused_and_resumed_together() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let path = dir.path().join("paused.json");
    app.task_paused_path = Some(path.clone());
    app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.task_paused = ["D".to_owned()].into();
    let all = ["A", "B", "C", "D"].map(str::to_owned);

    // The running track A remains, D was already paused.
    app.task_selection = ["B", "C", "D"].map(str::to_owned).into();
    let texts = task_page_texts(&mut app);
    for label in ["Pause selection (2)", "Resume selection (1)"] {
        assert!(texts.iter().any(|text| text == label), "{texts:?}");
    }
    app.set_paused(&all, true);
    assert_eq!(app.task_paused, ["B", "C", "D"].map(str::to_owned).into());
    assert_eq!(task_store::load_paused(&path).unwrap(), app.task_paused);
    // D was paused before; the status counts every paused track of the list.
    assert_eq!(
        app.track_status,
        "3 tracks paused; automatic recording skips them."
    );
    assert!(app.next_unclaimed_task().is_none());

    app.set_paused(&all, false);
    assert!(app.task_paused.is_empty());
    assert!(task_store::load_paused(&path).unwrap().is_empty());
    assert_eq!(app.track_status, "3 tracks queued again.");
    assert_eq!(
        app.next_unclaimed_task().map(|track| track.id),
        Some("B".into())
    );
}

#[test]
fn failed_saving_leaves_every_title_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    // A folder in the location of the file makes saving fail.
    app.task_paused_path = Some(dir.path().to_path_buf());
    app.tasks = ["A", "B"].map(track).to_vec();
    app.task_paused = ["B".to_owned()].into();
    app.set_paused(&["A".to_owned()], true);
    app.set_paused(&["B".to_owned()], false);
    assert_eq!(app.task_paused, ["B".to_owned()].into());
    assert!(app.track_status.starts_with("Pause could not be saved"));
}

#[test]
fn unpausing_without_a_run_says_that_nothing_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.task_paused_path = Some(dir.path().join("paused.json"));
    app.tasks = vec![track("A")];
    app.task_paused = ["A".to_owned()].into();
    app.toggle_pause("A");
    assert!(app.track_status.contains("No recording is running"));
    app.toggle_pause("A");
    app.automatic_session = true;
    app.toggle_pause("A");
    assert!(app.track_status.ends_with("queued again."));
}

#[test]
fn reset_returns_a_task_to_pending_and_keeps_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("Track.wav");
    std::fs::write(&output, b"x").unwrap();
    let track = tracks::Track {
        id: "A1".into(),
        title: "Track".into(),
    };
    let failed = tracks::Track {
        id: "B2".into(),
        title: "Other".into(),
    };
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.tasks = vec![track.clone(), failed.clone()];
    app.task_outputs.clear();
    app.task_outputs.insert(track.id.clone(), output.clone());
    app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
    app.task_errors.insert(
        failed.id.clone(),
        task_store::TaskError::now("Playback was not paused"),
    );

    // The running track remains as it is.
    app.slot.automatic_recording = automatic_recording::Run::new(app.tasks.clone());
    app.reset_task(&track.id);
    assert!(app.task_outputs.contains_key(&track.id));
    assert!(app.track_status.contains("being recorded"));

    // Any other track can also be reset during the run.
    app.slot.automatic_recording = automatic_recording::Run::new(vec![failed.clone()]);
    app.task_output_notes.insert(track.id.clone(), "gap".into());
    app.reset_task(&track.id);
    assert!(!app.task_outputs.contains_key(&track.id));
    assert!(!app.task_output_notes.contains_key(&track.id));
    app.slot.automatic_recording = None;
    assert!(output.is_file());
    assert!(dir.path().join("task-outputs.json").is_file());
    app.reset_task(&failed.id);
    assert!(app.task_errors.is_empty());
    assert_eq!(app.tasks.len(), 2);
}

#[test]
fn tasks_use_full_width_single_line_rows() {
    for width in [500.0, 1200.0] {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 400.0),
            )),
            ..Default::default()
        };
        let track = tracks::Track {
            id: "A1".into(),
            title: "Long title ".repeat(80),
        };
        discard_output(ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let available = ui.available_width();
                let first = AudioLibraryApp::render_task_row(
                    ui,
                    &track,
                    None,
                    (Some(300.0), None),
                    None,
                    false,
                )
                .rect;
                let second = AudioLibraryApp::render_task_row(
                    ui,
                    &track,
                    None,
                    (None, None),
                    Some((83.0, 475.88)),
                    false,
                )
                .rect;
                assert!((first.width() - available).abs() < 1.0, "{first:?}");
                assert!((second.width() - available).abs() < 1.0, "{second:?}");
                assert!(first.height() < 50.0, "{first:?}");
                assert!(second.top() >= first.bottom(), "{first:?} {second:?}");
            });
        }));
    }
}

#[test]
fn durations_are_kept_only_for_queued_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("task-durations.json");
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.tasks.clear();
    app.task_durations.clear();
    app.task_durations_path = Some(path.clone());
    app.selection_details.insert(
        "A1".into(),
        tracks::TrackDetails {
            id: "A1".into(),
            artist: None,
            album: None,
            year: None,
            duration: Some("5:00".into()),
        },
    );
    let track = |id: &str| tracks::Track {
        id: id.into(),
        title: format!("Track {id}"),
    };
    // The task list itself is not stored here.
    app.tasks = vec![track("A1"), track("B2")];
    app.remember_durations([
        ("A1".to_owned(), 300.0),
        ("C3".to_owned(), 120.0),
        ("B2".to_owned(), f64::NAN),
    ]);
    assert_eq!(app.task_durations.get("A1"), Some(&300.0));
    assert_eq!(app.task_durations.len(), 1);
    app.remember_durations([("B2".to_owned(), 475.88)]);
    let saved = task_store::load_durations(&path).unwrap();
    assert_eq!(saved.get("B2"), Some(&475.88));
    assert_eq!(saved.len(), 2);
}

#[test]
fn task_row_diagnosis_stays_inside_the_row() {
    // As in the task list: checkmarks and buttons are on the left in a horizontal line,
    // the task row fills the rest. The reason for discontinuation is on the right of the
    // same line.
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 400.0),
        )),
        ..Default::default()
    };
    let track = tracks::Track {
        id: "A1".into(),
        title: "God Is a DJ".into(),
    };
    let output = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let right = ui.max_rect().right();
            ui.horizontal(|ui| {
                let _ = ui.button("Remove");
                let row = AudioLibraryApp::render_task_row(
                    ui,
                    &track,
                    None,
                    (Some(300.0), None),
                    None,
                    true,
                )
                .rect;
                assert!(row.right() <= right + 1.0, "{row:?} right of {right}");
                assert!(row.height() < 50.0, "abort reason in a second row: {row:?}");
            });
            ui.horizontal(|ui| {
                let _ = ui.button("Remove");
                let row = AudioLibraryApp::render_task_row(
                    ui,
                    &track,
                    None,
                    (Some(300.0), None),
                    Some((14.0, 300.0)),
                    false,
                )
                .rect;
                assert!(row.right() <= right + 1.0, "{row:?} right of {right}");
            });
        });
    });
    let texts = shown_texts(&output);
    discard_output(output);
    assert!(texts.iter().any(|text| text == "Paused"), "{texts:?}");
}
