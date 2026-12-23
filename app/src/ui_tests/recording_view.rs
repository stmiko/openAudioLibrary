//! Recording card, last take, diagnostics and the observation of track boundaries.

use super::*;

#[test]
fn track_progress_follows_only_the_observed_track() {
    let mut observation = TrackBoundaryObservation {
        track: tracks::Track {
            id: "A1".into(),
            title: "Track".into(),
        },
        start: 0.02,
        end: None,
        duration: 200.0,
        interrupted: false,
        interruption_reason: None,
        interruption_trigger: None,
        capture_started: None,
        start_received_frame: None,
        end_received_frame: None,
        media_origin: None,
    };
    assert_eq!(track_progress(&observation, None), Some((0.02, 200.0)));
    let latest = ("A1".to_owned(), 50.0);
    assert_eq!(
        track_progress(&observation, Some(&latest)),
        Some((50.0, 200.0))
    );
    let other = ("B2".to_owned(), 150.0);
    assert_eq!(
        track_progress(&observation, Some(&other)),
        Some((0.02, 200.0))
    );
    let beyond = ("A1".to_owned(), 250.0);
    assert_eq!(
        track_progress(&observation, Some(&beyond)),
        Some((200.0, 200.0))
    );
    observation.end = Some(199.9);
    assert_eq!(
        track_progress(&observation, Some(&latest)),
        Some((199.9, 200.0))
    );
    observation.duration = f64::NAN;
    assert_eq!(track_progress(&observation, Some(&latest)), None);
    assert_eq!(clock(59.9), "0:59");
    assert_eq!(clock(259.0), "4:19");
    assert_eq!(clock(3_725.0), "1:02:05");
}

#[test]
fn player_diagnostics_are_readable_and_keep_details_for_the_tooltip() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.show_task_diagnostics = true;
    app.slot.playback_state = Some(tracks::PlaybackState::Playing);
    app.slot.current_track = Some(track("A"));
    let has = |texts: &[String], text: &str| texts.iter().any(|shown| shown == text);

    let texts = task_page_texts(&mut app);
    assert!(has(&texts, "State: Playing"), "{texts:?}");
    assert!(
        has(
            &texts,
            "Track in the web player: “Track A” · start not recognised yet"
        ),
        "{texts:?}"
    );

    let mut observation = observed(&track("A"));
    observation.duration = 171.1;
    observation.end = None;
    app.slot.track_boundary = Some(observation);
    let texts = task_page_texts(&mut app);
    assert!(
            has(
                &texts,
                "Observed track: “Track A” · length 2:51 · start detected at 0:00 · End not reached yet"
            ),
            "{texts:?}"
        );
    for technical in ["QPC", "WAV frame", "Track in the web player"] {
        assert!(
            !texts.iter().any(|text| text.contains(technical)),
            "{texts:?}"
        );
    }

    let mut observation = observed(&track("A"));
    let details = observation.technical_details();
    for part in ["Track ID: A", "WAV frame 48000", "WAV frame 528000", "QPC"] {
        assert!(details.contains(part), "{details}");
    }
    assert!(observation.summary("").ends_with("end detected at 0:10"));
    observation.interrupted = true;
    assert!(observation
        .summary("")
        .ends_with("not observed to the end: reason not reported"));
    observation.interruption_reason = Some(tracks::InterruptionReason::Paused);
    observation.interruption_trigger = Some(tracks::InterruptionTrigger {
        event: "pause".into(),
        position: Some(7.0),
        duration: None,
        paused: None,
        same_track: None,
    });
    assert!(observation
        .summary("")
        .ends_with("not observed to the end at 0:07: Playback paused"));
}

#[test]
fn recording_failure_shows_a_warning_in_the_top_bar_of_the_player() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    let shown = |app: &mut AudioLibraryApp| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| app.render_top_bar(ui),
        );
        let texts = shown_texts(&output);
        discard_output(output);
        texts
    };
    app.page = Page::Music;
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.abort_automatic_recording("test abort");
    // The later reporting of the finished recording does not displace the reason.
    app.show_recording_failure("Diagnosis failed: follow-up error");
    assert_eq!(app.page, Page::Music);
    let texts = shown(&mut app);
    assert!(
        texts.iter().any(|t| t == "Recording cancelled: test abort"),
        "{texts:?}"
    );
    // The task list also shows the error and stops.
    app.page = Page::Tasks;
    let texts = shown(&mut app);
    assert!(texts.iter().any(|t| t == "Recording cancelled: test abort"));
    app.show_recording_failure("follow-up error");
    assert_eq!(app.page, Page::Tasks);
    // On other pages, the header remains free.
    app.page = Page::History;
    let texts = shown(&mut app);
    assert!(!texts.iter().any(|t| t.starts_with("Recording cancelled")));
    // From there it goes as before to the attitudes.
    app.recording_warning = None;
    app.show_recording_failure("error");
    assert_eq!(app.page, Page::Settings);
    assert_eq!(app.recording_warning.as_deref(), Some("error"));
}

#[test]
fn rec_led_shows_label() {
    let ctx = egui::Context::default();
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            AudioLibraryApp::render_rec_led(ui);
        });
    });
    let texts = shown_texts(&output);
    discard_output(output);
    assert_eq!(texts, ["REC"]);
}

#[test]
fn rec_led_blinks_every_two_seconds() {
    assert!(rec_led_lit(0.0));
    assert!(rec_led_lit(0.99));
    assert!(!rec_led_lit(1.0));
    assert!(!rec_led_lit(1.99));
    assert!(rec_led_lit(2.0));
    assert!(!rec_led_lit(13.4));
}

#[test]
fn webplayer_recording_button_requires_recording_profile_and_webview() {
    let ctx = egui::Context::default();
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let mut enabled = true;
    discard_output(ctx.run_ui(egui::RawInput::default(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            enabled = app.render_webplayer_recording_button(ui).enabled();
        });
    }));
    assert!(!enabled);
    assert!(app.slot.process_recording.is_none());
}

#[test]
fn playback_observation_can_be_reset() {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.slot
        .track_sender
        .send(Ok(tracks::Message::CurrentTrack {
            track: Some(tracks::Track {
                id: "B123".into(),
                title: "Test track".into(),
            }),
        }))
        .unwrap();
    app.slot
        .track_sender
        .send(Ok(tracks::Message::Playback {
            state: Some(tracks::PlaybackState::Paused),
        }))
        .unwrap();
    app.poll_tracks();
    assert_eq!(app.slot.playback_state, Some(tracks::PlaybackState::Paused));
    assert_eq!(
        app.slot.current_track.as_ref().map(|track| &*track.id),
        Some("B123")
    );
    app.slot
        .track_sender
        .send(Ok(tracks::Message::Playback { state: None }))
        .unwrap();
    app.slot
        .track_sender
        .send(Ok(tracks::Message::CurrentTrack { track: None }))
        .unwrap();
    app.poll_tracks();
    assert_eq!(app.slot.playback_state, None);
    assert!(app.slot.current_track.is_none());
}

#[test]
fn next_track_preserves_previous_boundary_observation() {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.slot.process_recording_started = Some(10_000_000);
    let first = tracks::Track {
        id: "A1".into(),
        title: "Test track A".into(),
    };
    let second = tracks::Track {
        id: "B2".into(),
        title: "Test track B".into(),
    };
    for (boundary, track, position, received_at) in [
        (tracks::TrackBoundary::Start, first.clone(), 0.0, 20_000_000),
        (tracks::TrackBoundary::End, first, 10.0, 120_000_000),
        (tracks::TrackBoundary::Start, second, 0.0, 130_000_000),
    ] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary,
                track,
                position,
                duration: 10.0,
                reason: None,
                trigger: None,
                received_at: Some(received_at),
            }))
            .unwrap();
        app.slot
            .track_sender
            .send(Ok(tracks::Message::CurrentTrack { track: None }))
            .unwrap();
    }
    app.poll_tracks();
    let previous = app.slot.previous_track_boundary.as_ref().unwrap();
    assert_eq!(previous.track.id, "A1");
    assert_eq!(previous.end, Some(10.0));
    assert_eq!(previous.start_received_frame, Some(48_000));
    assert_eq!(previous.end_received_frame, Some(528_000));
    let current = app.slot.track_boundary.as_ref().unwrap();
    assert_eq!(current.track.id, "B2");
    assert_eq!(current.end, None);
}

#[test]
fn completed_observation_uses_final_duration_only_for_matching_track() {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let track = tracks::Track {
        id: "A1".into(),
        title: "Test track".into(),
    };
    for (boundary, id, duration) in [
        (tracks::TrackBoundary::Start, "A1", 262.1),
        (tracks::TrackBoundary::End, "B2", 300.213),
    ] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary,
                track: tracks::Track {
                    id: id.into(),
                    title: track.title.clone(),
                },
                position: 0.0,
                duration,
                reason: None,
                trigger: None,
                received_at: None,
            }))
            .unwrap();
    }
    app.poll_tracks();
    let observation = app.slot.track_boundary.as_ref().unwrap();
    assert_eq!(observation.duration, 262.1);
    assert_eq!(observation.end, None);

    app.slot
        .track_sender
        .send(Ok(tracks::Message::TrackBoundary {
            boundary: tracks::TrackBoundary::End,
            track,
            position: 262.007,
            duration: 262.007,
            reason: None,
            trigger: None,
            received_at: None,
        }))
        .unwrap();
    app.poll_tracks();
    let observation = app.slot.track_boundary.as_ref().unwrap();
    assert_eq!(observation.duration, 262.007);
    assert_eq!(observation.end, Some(262.007));
}

#[test]
fn media_origin_uses_matching_received_positions() {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let track = tracks::Track {
        id: "A1".into(),
        title: "Test track".into(),
    };
    app.slot
        .track_sender
        .send(Ok(tracks::Message::TrackBoundary {
            boundary: tracks::TrackBoundary::Start,
            track: track.clone(),
            position: 0.016,
            duration: 262.1,
            reason: None,
            trigger: None,
            received_at: None,
        }))
        .unwrap();
    // QPC and positions from `timeupdate` events measured in the web player on
    // 04-12-2026.
    for (position, received_at) in [(0.043, 935_309_250), (0.304, 937_919_930)] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::MediaPosition {
                track: track.clone(),
                position,
                received_at: Some(received_at),
            }))
            .unwrap();
    }
    app.slot
        .track_sender
        .send(Ok(tracks::Message::MediaPosition {
            track: tracks::Track {
                id: "B2".into(),
                title: "Other track".into(),
            },
            position: 0.0,
            received_at: Some(1_000),
        }))
        .unwrap();
    app.poll_tracks();
    assert_eq!(
        app.slot.track_boundary.as_ref().unwrap().media_origin,
        Some(MediaOrigin {
            earliest: 934_879_250,
            latest: 934_879_930,
            samples: 2,
        })
    );
    assert!(MediaOrigin::from_observation(f64::NAN, 1_000).is_none());
    assert!(MediaOrigin::from_observation(-1.0, 1_000).is_none());
    assert!(MediaOrigin::from_observation(1.0, 1_000).is_none());
}

#[test]
fn boundary_receive_time_does_not_cross_recordings() {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let track = tracks::Track {
        id: "A1".into(),
        title: "Test track".into(),
    };
    assert_eq!(received_frame(Some(20), Some(19)), None);
    assert_eq!(received_frame(None, Some(20)), None);
    app.slot.process_recording_started = Some(10_000_000);
    app.slot
        .track_sender
        .send(Ok(tracks::Message::TrackBoundary {
            boundary: tracks::TrackBoundary::Start,
            track: track.clone(),
            position: 0.0,
            duration: 10.0,
            reason: None,
            trigger: None,
            received_at: Some(20_000_000),
        }))
        .unwrap();
    app.poll_tracks();
    app.slot.process_recording_started = Some(30_000_000);
    app.slot
        .track_sender
        .send(Ok(tracks::Message::TrackBoundary {
            boundary: tracks::TrackBoundary::End,
            track,
            position: 10.0,
            duration: 10.0,
            reason: None,
            trigger: None,
            received_at: Some(40_000_000),
        }))
        .unwrap();
    app.poll_tracks();
    let observation = app.slot.track_boundary.as_ref().unwrap();
    assert_eq!(observation.start_received_frame, Some(48_000));
    assert_eq!(observation.end_received_frame, None);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Checks all parts of the recording card in one picture"
)]
fn recording_card_shows_title_time_levels_and_gap_above_a_plain_row() {
    let ctx = egui::Context::default();
    let mut levels = level_view::Levels::default();
    let block = u64::from(process_capture::levels::BLOCK_FRAMES);
    levels.add(
        (0..200)
            .map(|index| process_capture::Level {
                start: index * block,
                peak: [0.5, 0.25],
                rms: [0.2, 0.1],
            })
            .collect(),
        std::time::Instant::now(),
    );
    levels.add_gap(process_capture::Gap {
        start: 100 * block,
        frames: 480,
    });
    let card = RecordingCard {
        title: "Track",
        cover: None,
        about: Some("Faithless · Album (2005)"),
        time: Some("0:10 / 0:30".into()),
        status: "33 % · gap".into(),
        status_color: level_view::FAULT,
        hint: Some("gap at 0:05".into()),
        levels: &levels,
        view: level_view::View {
            base: Some(level_view::Timebase {
                start_frame: 0,
                start_seconds: 0.0,
                end_frame: None,
            }),
            hint: "",
            position: 10.0,
            duration: 30.0,
            broken_at: None,
            live: true,
        },
    };
    let track = tracks::Track {
        id: "A".into(),
        title: "Track".into(),
    };
    let mut heights = Vec::new();
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            AudioLibraryApp::render_recording_card(ui, &card);
            for progress in [None, Some((10.0, 30.0))] {
                let row = AudioLibraryApp::render_task_row(
                    ui,
                    &track,
                    None,
                    (Some(30.0), Some("Faithless · Album (2005)")),
                    progress,
                    false,
                );
                heights.push(row.rect.height());
            }
        });
    });
    let texts = shown_texts(&output);
    for text in [
        "RECORDING",
        "Track",
        "Faithless · Album (2005)",
        // Line: Track and muted artist, album and year.
        "TrackFaithless · Album (2005)",
        "0:10 / 0:30",
        "33 % · gap",
        "0:00",
        "0:15",
        "L",
        "R",
        "−6,0",
        "−12,0",
        "Recording 33 %",
    ] {
        assert!(texts.iter().any(|shown| shown == text), "{text}: {texts:?}");
    }
    // The table shows duration only, without elapsed time.
    assert!(
        !texts.iter().any(|shown| shown.contains(" of ")),
        "{texts:?}"
    );
    assert_eq!(texts.iter().filter(|shown| *shown == "0:30").count(), 2);
    // The gap is drawn as a red mark.
    let gap_marks = output
        .shapes
        .iter()
        .filter(|clipped| match &clipped.shape {
            egui::Shape::Path(path) => path.fill == level_view::FAULT,
            _ => false,
        })
        .count();
    // Width of the progress filling and the whole line.
    let mut fills = Vec::new();
    let mut frames = 0;
    for clipped in &output.shapes {
        if let egui::Shape::Vec(shapes) = &clipped.shape {
            frames += shapes
                .iter()
                .filter(|shape| {
                    matches!(shape, egui::Shape::Rect(rect)
                            if rect.stroke.color == TASK_DONE.gamma_multiply(0.55))
                })
                .count();
            let rects: Vec<_> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect) => Some(rect),
                    _ => None,
                })
                .collect();
            if let (Some(row), Some(fill)) = (
                rects.first(),
                rects.iter().find(|rect| rect.fill == TASK_PROGRESS),
            ) {
                fills.push((fill.rect.width(), row.rect.width()));
            }
        }
    }
    discard_output(output);
    assert_eq!(gap_marks, 1);
    // The running line does not fill; it has a frame.
    assert!(fills.is_empty(), "{fills:?}");
    assert_eq!(frames, 1);
    // Running and other lines are the same height: only one line of text.
    assert!((heights[1] - heights[0]).abs() < 0.5, "{heights:?}");
}

#[test]
fn level_card_stays_and_shows_the_last_recorded_title() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks.clear();
    let has = |texts: &[String], text: &str| texts.iter().any(|shown| shown == text);
    let texts = task_page_texts(&mut app);
    assert!(has(&texts, "No recording yet"), "{texts:?}");
    assert!(has(&texts, "No active tasks"));

    app.slot.take = take::Take {
        title: "Last track".into(),
        base: Some(level_view::Timebase {
            start_frame: 0,
            start_seconds: 0.0,
            end_frame: None,
        }),
        position: 65.0,
        duration: 200.0,
        ..Default::default()
    };
    app.slot.take.end = take::End::Saved;
    for tasks in [Vec::new(), vec![track("A")]] {
        app.tasks = tasks;
        let texts = task_page_texts(&mut app);
        for text in ["LAST RECORDED", "Last track", "3:20", "saved"] {
            assert!(has(&texts, text), "{text}: {texts:?}");
        }
        assert!(!has(&texts, "RECORDING"));
    }
    // A gap stays a red mark only; a break shows that nothing was saved, the reason is in
    // the log.
    app.slot.take.levels.add_gap(process_capture::Gap {
        start: 48_000,
        frames: 480,
    });
    let texts = task_page_texts(&mut app);
    assert!(has(&texts, "saved"), "{texts:?}");
    assert!(!has(&texts, "saved · gap"), "{texts:?}");
    app.slot.take.end = take::End::Recording;
    app.slot.take.break_off("playback interrupted");
    let card = app.recording_card();
    assert_eq!(card.status, "not saved");
    assert_eq!(card.hint, None);
    assert_eq!(card.view.broken_at, Some(65.0));
}

#[test]
fn cover_of_the_shown_title_is_found_late_and_stays_until_the_next_title() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    let covers = dir.path().join("covers");
    app.task_covers_dir = Some(covers.clone());
    let mut jpeg = Vec::new();
    image::RgbImage::from_pixel(256, 256, image::Rgb([200, 30, 30]))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    app.slot.take.title = "A".into();
    app.slot.take.track_id = Some("A".into());
    app.update_take_cover(&ctx);
    assert!(app.recording_card().cover.is_none());

    // The web player reports the image only after the track start.
    task_store::save_cover(&covers, "A", &jpeg).unwrap();
    app.update_take_cover(&ctx);
    assert!(app.take_cover.texture.is_none(), "not on every frame");
    app.take_cover.next_check = None;
    app.update_take_cover(&ctx);
    assert!(app.recording_card().cover.is_some());

    // After saving, the task together with the image file disappears.
    task_store::remove_cover(&covers, "A").unwrap();
    app.take_cover.next_check = None;
    app.update_take_cover(&ctx);
    assert!(app.recording_card().cover.is_some());

    // The next track never shows the cover of the previous one.
    app.slot.take.track_id = Some("B".into());
    app.update_take_cover(&ctx);
    assert!(app.recording_card().cover.is_none());

    // After the app launch, the image comes out of the file; a defective one leaves the
    // field empty.
    app.slot.take = take::Take {
        title: "C".into(),
        cover: Some(jpeg),
        ..Default::default()
    };
    app.update_take_cover(&ctx);
    assert!(app.recording_card().cover.is_some());
    app.slot.take = take::Take {
        title: "D".into(),
        cover: Some(vec![0xFF, 0xD8]),
        ..Default::default()
    };
    app.update_take_cover(&ctx);
    assert!(app.recording_card().cover.is_none());
}

#[test]
fn gaps_of_a_lost_recording_stay_in_the_diagnosis() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks.clear();
    app.show_task_diagnostics = true;
    let has = |texts: &[String], part: &str| texts.iter().any(|text| text.contains(part));
    assert!(has(
        &task_page_texts(&mut app),
        "No gap in the music detected."
    ));
    app.slot.take = take::Take {
        title: "Cancelled".into(),
        base: Some(level_view::Timebase {
            start_frame: 48_000,
            start_seconds: 0.0,
            end_frame: None,
        }),
        ..Default::default()
    };
    app.slot.take.levels.add_gap(process_capture::Gap {
        start: 48_000 * 4,
        frames: 480,
    });
    app.slot.process_aborted = true;
    app.finish_process_capture(&ctx, Err("discarded".into()), Some(CAPTURE_START));
    let texts = task_page_texts(&mut app);
    assert!(
        has(&texts, "at about 0:03,000 in the track · 10 ms silence"),
        "{texts:?}"
    );
    assert!(has(&texts, "Not fixed: "));
}

#[test]
fn loaded_take_never_replaces_a_newer_recording() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let loaded = |title: &str| take::Take {
        title: title.into(),
        end: take::End::Saved,
        ..Default::default()
    };
    let deliver = |app: &mut AudioLibraryApp, result| {
        let (sender, receiver) = std::sync::mpsc::channel();
        app.last_take = Some(receiver);
        app.poll_last_take();
        assert!(app.last_take.is_some(), "not read yet");
        sender.send(result).unwrap();
        app.poll_last_take();
        assert!(app.last_take.is_none());
    };
    deliver(&mut app, Err("not readable".into()));
    assert_eq!(app.slot.take.title, "");
    deliver(&mut app, Ok(Some(loaded("from the file"))));
    assert_eq!(app.slot.take.title, "from the file");
    app.slot.take = loaded("just recorded");
    deliver(&mut app, Ok(Some(loaded("from the file"))));
    assert_eq!(app.slot.take.title, "just recorded");
}

#[test]
fn take_keeps_the_recorded_title_when_the_player_moves_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let started = app.slot.process_recording_started;
    assert_eq!(started, None);
    app.slot.process_recording_started = Some(CAPTURE_START);
    app.slot.take.track_id = Some("A".into());
    let mut ended = observed(&track("A"));
    ended.capture_started = Some(CAPTURE_START);
    let mut next = observed(&track("B"));
    next.capture_started = Some(CAPTURE_START);
    // The web player has already started the next track.
    app.slot.previous_track_boundary = Some(ended);
    app.slot.track_boundary = Some(next);
    assert_eq!(app.slot.observed_take().unwrap().track.id, "A");
    // A diagnosis recording follows the running track.
    app.slot.take.track_id = None;
    assert_eq!(app.slot.observed_take().unwrap().track.id, "B");
    // Observations from an earlier recording do not count.
    app.slot.process_recording_started = Some(CAPTURE_START + 1);
    assert!(app.slot.observed_take().is_none());
}

#[test]
fn report_describes_the_recorded_title_when_the_next_one_has_started() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    let mut next = observed(&track("B"));
    next.duration = 214.7;
    next.end = None;
    app.slot.previous_track_boundary = Some(observed(&track("A")));
    app.slot.track_boundary = Some(next);
    let report = app.capture_report(Some(CAPTURE_START));
    assert_eq!(report.track_id.as_deref(), Some("A"));
    assert_eq!(report.duration, Some(10.0));
    assert_eq!(report.end.and_then(|end| end.received_frame), Some(528_000));
    // Without observations for the recorded track, omit boundaries from other tracks.
    app.slot.previous_track_boundary = None;
    let report = app.capture_report(Some(CAPTURE_START));
    assert_eq!(report.track_id.as_deref(), Some("A"));
    assert!(report.start.is_none() && report.duration.is_none());
    // Outside of a run, the running track applies.
    app.slot.automatic_recording = None;
    let report = app.capture_report(Some(CAPTURE_START));
    assert_eq!(report.track_id.as_deref(), Some("B"));
}
