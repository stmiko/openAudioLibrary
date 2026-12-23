//! Music page, adding tracks and the tags they bring along.

use super::*;

#[test]
fn music_page_shows_the_player_without_recording_controls() {
    // The removed controls only ever had German labels, so the page is drawn in German.
    crate::i18n::use_for_test(crate::i18n::Language::German);
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.render_music(ui));
        },
    );
    let texts = shown_texts(&output);
    discard_output(output);
    assert!(
        !texts.iter().any(|text| text.starts_with("Platz")),
        "{texts:?}"
    );
    // No more recording is done from here; no luminaire without recording.
    assert!(
        !texts
            .iter()
            .any(|text| text == "Aufnahme" || text == "Stopp" || text == "REC"),
        "{texts:?}"
    );
    crate::i18n::use_for_test(crate::i18n::Language::English);
    assert!(app
        .slot
        .webview_rect
        .is_some_and(|rect| rect.width() > 1000.0));
    app.page = Page::Music;
    assert!(app.slot_shown());
}

#[test]
fn hidden_webview_is_parked_with_the_same_size() {
    let rect = egui::Rect::from_min_size(egui::pos2(10.0, 60.0), egui::vec2(800.0, 500.0));
    let physical = |bounds: wry::Rect| {
        let wry::dpi::Position::Physical(position) = bounds.position else {
            panic!("physical position expected");
        };
        let wry::dpi::Size::Physical(size) = bounds.size else {
            panic!("physical size expected");
        };
        (position.x, position.y, size.width, size.height)
    };
    assert_eq!(
        physical(webview_bounds(rect, 1.5, false)),
        (15, 90, 1200, 750)
    );
    assert_eq!(
        physical(webview_bounds(rect, 1.5, true)),
        (PARKED_X, 90, 1200, 750)
    );
}

#[test]
fn artist_album_and_year_of_an_added_row_become_task_tags() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.task_tags.clear();
    app.task_tags_path = Some(dir.path().join("task-tags.json"));
    let details = |id: &str, artist: &str| tracks::TrackDetails {
        id: id.into(),
        artist: Some(artist.into()),
        album: Some("Forever Faithless".into()),
        duration: None,
        year: Some("2005".into()),
    };
    // Information about another ID is not taken over.
    for (id, row) in [
        ("A", details("A", "Faithless")),
        ("B", details("X", "Other")),
    ] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::Add {
                track: track(id),
                duration: None,
                playlist: None,
                details: Some(row),
            }))
            .unwrap();
    }
    app.poll_tracks();
    assert_eq!(
        track_about(app.task_tags.get("A")).as_deref(),
        Some("Faithless · Forever Faithless (2005)")
    );
    assert!(!app.task_tags.contains_key("B"));
    let saved = std::fs::read_to_string(dir.path().join("task-tags.json")).unwrap();
    assert!(saved.contains("Faithless"), "{saved}");
}

#[test]
fn artist_and_album_of_the_player_fill_missing_tags_of_the_running_title() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.task_tags.clear();
    app.task_tags_path = Some(dir.path().join("task-tags.json"));
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    let now_playing = |title: &str| tracks::Message::NowPlaying {
        title: Some(title.into()),
        artist: Some("Faithless".into()),
        album: Some("Sunday 8PM".into()),
        artwork: None,
    };
    // Metadata for another track text: nothing taken over.
    app.slot
        .track_sender
        .send(Ok(now_playing("Track B")))
        .unwrap();
    app.slot
        .track_sender
        .send(Ok(tracks::Message::CurrentTrack {
            track: Some(track("A")),
        }))
        .unwrap();
    app.poll_tracks();
    assert!(app.task_tags.is_empty());
    // The bar and metadata show the running track: information is added, an existing
    // year remains.
    app.task_tags.insert(
        "A".into(),
        task_store::TrackTags {
            artist: None,
            album: None,
            year: Some("1998".into()),
        },
    );
    app.slot
        .track_sender
        .send(Ok(now_playing("Track A")))
        .unwrap();
    app.poll_tracks();
    assert_eq!(
        track_about(app.task_tags.get("A")).as_deref(),
        Some("Faithless · Sunday 8PM (1998)")
    );
    let saved = std::fs::read_to_string(dir.path().join("task-tags.json")).unwrap();
    assert!(saved.contains("Sunday 8PM"), "{saved}");

    // Cover from the media metadata: only to the track text of the run; an equally large
    // one does not replace the existing one, a larger one already.
    let covers = dir.path().join("covers");
    app.task_covers_dir = Some(covers.clone());
    let sized = |side: u32, shade: u8| {
        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(side, side, image::Rgb([shade; 3]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        bytes
    };
    let jpeg = |shade: u8| sized(2, shade);
    for (title, shade) in [("Track B", 1), ("Track A", 2), ("Track A", 3)] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::NowPlayingCover {
                title: title.into(),
                bytes: jpeg(shade),
            }))
            .unwrap();
        app.poll_tracks();
    }
    assert_eq!(task_store::load_cover(&covers, "A").unwrap(), Some(jpeg(2)));
    for side in [1000, 64] {
        app.take_cover.key = "A".into();
        app.remember_cover("A", &sized(side, 5), "Test");
        assert_eq!(
            task_store::load_cover(&covers, "A").unwrap(),
            Some(sized(1000, 5))
        );
        // Only a new image is loaded into the map.
        assert_eq!(app.take_cover.key.is_empty(), side == 1000);
    }
    // So it also comes in the tags of the file and in the display.
    let tags = app.tags_for(&track("A"));
    let cover = decode_cover(&tags.cover.unwrap()).unwrap();
    assert_eq!(cover.resolution(), [1000, 1000]);
    // Cover from the line of a queued track; unknown IDs not.
    app.tasks.push(track("C"));
    for id in ["C", "X"] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackCover {
                track: id.into(),
                bytes: jpeg(4),
            }))
            .unwrap();
    }
    app.poll_tracks();
    assert_eq!(task_store::load_cover(&covers, "C").unwrap(), Some(jpeg(4)));
    assert_eq!(task_store::load_cover(&covers, "X").unwrap(), None);
}

#[test]
fn title_page_fills_only_what_is_missing_and_everything_reaches_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.task_tags.clear();
    app.task_tags_path = Some(dir.path().join("task-tags.json"));
    app.task_covers_dir = Some(dir.path().join("covers"));
    // As if from a tile of search: without any indication.
    app.tasks = vec![track("A")];
    assert!(app.details_missing("A"));
    let page = |id: &str, artist: &str| {
        Ok(tracks::Message::TrackDetails {
            details: tracks::TrackDetails {
                id: id.into(),
                artist: Some(artist.into()),
                album: Some("Oceanborn".into()),
                duration: None,
                year: Some("1998".into()),
            },
        })
    };
    // Unquestioned, an answer does not count.
    app.slot.track_sender.send(page("A", "Other")).unwrap();
    app.poll_tracks();
    assert!(!app.task_tags.contains_key("A"));

    let now = std::time::Instant::now();
    let asked = app.details_queue.next(["A"].into_iter(), |_| true, now);
    assert_eq!(asked.as_deref(), Some("A"));
    let mut jpeg = Vec::new();
    image::RgbImage::from_pixel(1000, 1000, image::Rgb([9; 3]))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    app.slot
        .track_sender
        .send(Ok(tracks::Message::TrackCover {
            track: "A".into(),
            bytes: jpeg.clone(),
        }))
        .unwrap();
    app.slot.track_sender.send(page("A", "Nightwish")).unwrap();
    app.poll_tracks();
    assert!(!app.details_missing("A"));
    assert!(!app.details_queue.waiting());
    let tags = app.tags_for(&track("A"));
    assert_eq!(tags.artist.as_deref(), Some("Nightwish"));
    assert_eq!(tags.album.as_deref(), Some("Oceanborn"));
    assert_eq!(tags.year.as_deref(), Some("1998"));
    assert_eq!(tags.cover, Some(jpeg));

    // A path with less information does not delete any known ones, and the track page
    // does not replace any.
    app.store_tags(
        "A",
        &tracks::TrackDetails {
            id: "A".into(),
            artist: Some("Other spelling".into()),
            album: None,
            duration: None,
            year: None,
        },
    );
    app.details_queue.forget(&["A".into()]);
    app.details_queue.next(["A"].into_iter(), |_| true, now);
    app.slot.track_sender.send(page("A", "Nightwish")).unwrap();
    app.poll_tracks();
    assert_eq!(
        track_about(app.task_tags.get("A")).as_deref(),
        Some("Other spelling · Oceanborn (1998)")
    );
}

#[test]
fn details_from_the_selection_end_up_as_tags_in_the_saved_wav() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let tags_path = dir.path().join("task-tags.json");
    app.task_tags.clear();
    app.task_tags_path = Some(tags_path.clone());
    app.task_covers_dir = Some(dir.path().join("covers"));
    app.tasks = vec![track("A")];
    app.selection_details.insert(
        "A".into(),
        tracks::TrackDetails {
            id: "A".into(),
            artist: Some("Minuit Machine".into()),
            album: Some("Infrarouge".into()),
            year: None,
            duration: Some("4:22".into()),
        },
    );
    let mut cover = Vec::new();
    image::RgbImage::from_pixel(2, 2, image::Rgb([9, 9, 9]))
        .write_to(
            &mut std::io::Cursor::new(&mut cover),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    app.selection_cover_bytes.insert("A".into(), cover.clone());
    app.remember_selection_tags(&["A".to_owned()]);
    assert_eq!(
        task_store::load_tags(&tags_path).unwrap().get("A"),
        Some(&task_store::TrackTags {
            artist: Some("Minuit Machine".into()),
            album: Some("Infrarouge".into()),
            year: None,
        })
    );
    let tags = app.tags_for(&track("A"));
    assert_eq!(tags.title.as_deref(), Some("Track A"));
    assert_eq!(tags.cover.as_deref(), Some(cover.as_slice()));

    // Saved WAV of the automatic recording.
    let path = dir.path().join("Track A.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for sample in [1_i16, -1, 2, -2] {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    // The tags come into the as yet unpublished file.
    let wav = sealed_at(&path);
    let summary = process_loopback::RecordingSummary {
        info: process_loopback::RecordingInfo {
            path: wav.temp_path().to_path_buf(),
            sample_rate: 48_000,
            channels: 2,
        },
        frames: 2,
    };
    app.finish_capture(&egui::Context::default(), Ok((summary, wav)), None, None);
    let bytes = std::fs::read(&path).unwrap();
    for expected in [
        b"Track A\0".as_slice(),
        b"Minuit Machine\0",
        b"Infrarouge\0",
        b"APIC",
    ] {
        assert!(
            bytes.windows(expected.len()).any(|w| w == expected),
            "{}",
            String::from_utf8_lossy(expected)
        );
    }
    assert_eq!(wav_samples(&path), [1, -1, 2, -2]);
    // With the task, information and cover disappear.
    app.remove_tasks(&["A".to_owned()], false);
    assert!(app.task_tags.is_empty());
    assert!(!dir.path().join("covers").join("A.jpg").exists());
}

#[test]
fn adding_shows_a_short_notice_in_the_top_bar() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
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
            |ui| app.render_top_bar(ui),
        );
        let texts = shown_texts(&output);
        discard_output(output);
        texts
    };
    app.tasks.clear();
    assert!(app.add_tracks([track("A")]));
    assert_eq!(app.notice.as_ref().map(|n| n.1), Some(NoticeKind::Success));
    let texts = shown(&mut app);
    assert!(texts.iter().any(|t| t == "Added: Track A"), "{texts:?}");
    assert!(app.add_tracks([track("A")]));
    assert_eq!(
        app.notice.as_ref().map(|n| n.1),
        Some(NoticeKind::Unchanged)
    );
    assert!(app.add_tracks([track("B"), track("C")]));
    assert_eq!(
        app.notice.as_ref().map(|n| n.0.as_str()),
        Some("2 track(s) added")
    );
    app.tasks_load_error = Some("broken".into());
    assert!(!app.add_tracks([track("D")]));
    assert_eq!(app.notice.as_ref().map(|n| n.1), Some(NoticeKind::Failure));
    let texts = shown(&mut app);
    assert!(
        texts.iter().any(|t| t == "Not added: task list not loaded"),
        "{texts:?}"
    );
    // After expiration, the message disappears.
    if let Some(notice) = &mut app.notice {
        notice.2 -= std::time::Duration::from_secs(NOTICE_SECONDS);
    }
    let texts = shown(&mut app);
    assert!(
        !texts.iter().any(|t| t.starts_with("Not added")),
        "{texts:?}"
    );
    assert!(app.notice.is_none());
}

#[test]
fn recognition_button_toggles_directly_and_ignores_stale_detection() {
    let ctx = egui::Context::default();
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let mut rect = egui::Rect::NOTHING;
    let frame = |app: &mut AudioLibraryApp, events: Vec<egui::Event>, rect: &mut egui::Rect| {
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
                *rect = app.render_recognition_toggle(ui).rect;
            });
        }));
    };
    frame(&mut app, vec![], &mut rect);
    assert!(app.recognition_enabled);
    for enabled in [false, true, false] {
        let pos = rect.center();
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
                &mut rect,
            );
        }
        assert_eq!(app.recognition_enabled, enabled);
        assert!(app.slot.recognition_needs_sync);
        assert!(!app.selection_open);
        app.slot.recognition_needs_sync = false;
        if enabled {
            app.detected_tracks.push(tracks::Track {
                id: "A1".into(),
                title: "Test track".into(),
            });
        } else {
            assert!(app.detected_tracks.is_empty());
        }
    }
    app.slot
        .track_sender
        .send(Ok(tracks::Message::Detected {
            tracks: vec![tracks::Track {
                id: "A1".into(),
                title: "Test track".into(),
            }],
        }))
        .unwrap();
    app.poll_tracks();
    assert!(app.detected_tracks.is_empty());
}

#[test]
fn track_about_joins_artist_album_and_year_that_are_known() {
    let tags =
        |artist: Option<&str>, album: Option<&str>, year: Option<&str>| task_store::TrackTags {
            artist: artist.map(str::to_owned),
            album: album.map(str::to_owned),
            year: year.map(str::to_owned),
        };
    assert_eq!(
        track_about(Some(&tags(
            Some("Faithless"),
            Some("Forever Faithless"),
            Some("2005")
        ))),
        Some("Faithless · Forever Faithless (2005)".into())
    );
    assert_eq!(
        track_about(Some(&tags(Some("Faithless"), None, Some("2005")))),
        Some("Faithless · 2005".into())
    );
    assert_eq!(
        track_about(Some(&tags(None, Some("Album"), None))),
        Some("Album".into())
    );
    assert_eq!(track_about(Some(&tags(Some(" "), None, None))), None);
    assert_eq!(track_about(None), None);
}

#[test]
fn music_layout_keeps_dark_theme_and_space_for_webplayer() {
    for size in [[1400.0, 980.0], [800.0, 600.0]] {
        let ctx = egui::Context::default();
        AudioLibraryApp::configure_style(&ctx);
        let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0], size[1]),
            )),
            system_theme: Some(egui::Theme::Light),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            app.render_sidebar(ui);
            app.render_top_bar(ui);
            app.render_content(ui);
        });
        let texts = shown_texts(&output);
        discard_output(output);

        for label in ["Music", "Recordings", "History", "Settings"] {
            assert!(texts.iter().any(|text| text == label), "{label} missing");
        }
        let rect = app.slot.webview_rect.expect("Webplayer area");
        assert!(ctx.global_style().visuals.dark_mode);
        assert_eq!(
            ctx.global_style().visuals.widgets.inactive.weak_bg_fill,
            SURFACE
        );
        assert!(rect.top() < 130.0, "toolbar used too much height: {rect:?}");
        assert!(rect.height() > size[1] - 140.0, "webplayer area: {rect:?}");
        assert!(rect.width() > size[0] - 200.0, "webplayer area: {rect:?}");
    }
}
