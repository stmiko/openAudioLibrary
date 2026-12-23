//! Automatic run through the task list: order, start, abort, restart and end.

use super::*;

#[test]
fn next_task_skips_recorded_running_and_aborted_titles() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
    app.task_outputs
        .insert("A".into(), dir.path().join("A.wav"));
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
    app.session_skipped.insert("C".into());
    assert_eq!(
        app.next_unclaimed_task().map(|track| track.id),
        Some("D".into())
    );
    app.session_skipped.insert("D".into());
    assert!(app.next_unclaimed_task().is_none());
}

#[test]
fn group_recording_takes_only_open_titles_of_that_group() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B", "C", "D"].map(track).to_vec();
    app.task_playlists.clear();
    for id in ["A", "B"] {
        app.task_playlists.insert(id.into(), "Album X".into());
    }
    app.task_playlists.insert("D".into(), "Album Y".into());
    app.task_outputs
        .insert("A".into(), dir.path().join("A.flac"));
    let next = |app: &AudioLibraryApp| app.next_unclaimed_task().map(|track| track.id);
    app.session_group = Some(Some("Album X".into()));
    assert_eq!(next(&app), Some("B".into()));
    app.session_group = Some(Some("Album Y".into()));
    assert_eq!(next(&app), Some("D".into()));
    app.session_group = Some(None);
    assert_eq!(next(&app), Some("C".into()));
    app.task_paused.insert("C".into());
    assert_eq!(next(&app), None);
    app.session_group = None;
    assert_eq!(next(&app), Some("B".into()));
    // If the group cannot start, the whole list applies again.
    app.start_group_recording(Some("Album X".into()));
    assert!(!app.automatic_active());
    assert_eq!(app.session_group, None);
}

#[test]
fn finished_list_counts_down_before_the_power_action() {
    power_action::PERFORMED.with(|performed| performed.borrow_mut().clear());
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks.clear();
    // Without an election, nothing happens according to the list.
    app.automatic_session = true;
    app.distribute_tasks();
    assert!(app.power_countdown.is_none());
    // The countdown begins with election; the election is valid only once.
    app.after_run = power_action::AfterRun::Shutdown;
    app.automatic_session = true;
    app.distribute_tasks();
    let (action, due) = app.power_countdown.unwrap();
    assert_eq!(action, power_action::AfterRun::Shutdown);
    assert!(due > std::time::Instant::now() + std::time::Duration::from_secs(50));
    assert_eq!(app.after_run, power_action::AfterRun::Nothing);
    // Aborting does not do anything.
    app.cancel_power_countdown();
    app.run_power_action();
    assert!(power_action::PERFORMED.with(|performed| performed.borrow().is_empty()));
    // Expired: The action is executed.
    app.power_countdown = Some((power_action::AfterRun::Hibernate, std::time::Instant::now()));
    app.render_power_dialog(&egui::Context::default());
    assert!(app.power_countdown.is_none());
    assert_eq!(
        power_action::PERFORMED.with(|performed| performed.borrow().clone()),
        [power_action::AfterRun::Hibernate]
    );
    // Even with a broken track, the list is processed afterwards; the countdown begins.
    app.after_run = power_action::AfterRun::Shutdown;
    app.tasks = vec![track("A")];
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.abort_automatic_recording("test abort");
    app.distribute_tasks();
    assert!(!app.automatic_active());
    assert!(app
        .power_countdown
        .is_some_and(|(action, _)| action == power_action::AfterRun::Shutdown));
    // Anyone who finishes the entire recording does not get a countdown.
    app.power_countdown = None;
    app.after_run = power_action::AfterRun::Shutdown;
    app.automatic_session = true;
    app.session_skipped.clear();
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.abort_all_automatic("test abort");
    app.distribute_tasks();
    assert!(app.power_countdown.is_none());
}

#[test]
fn without_audio_output_no_recording_starts_and_a_new_device_frees_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    output_mute::MISSING_DEVICE
        .with(|missing| *missing.borrow_mut() = Some("No default output device".into()));
    app.audio_output_checked = std::time::Instant::now()
        .checked_sub(AUDIO_OUTPUT_CHECK)
        .unwrap();
    app.update_audio_output();
    assert!(app.audio_output_error.is_some());
    assert!(!app.webplayer_recording_can_start());
    assert_eq!(app.slot_not_ready(), Some(no_audio_output()));
    // Process list: not started, with reason.
    app.start_automatic_recording(None);
    assert!(!app.automatic_active());
    assert!(app.track_status.contains(no_audio_output()));
    // Manual recording: locked, no recording.
    app.start_process_recording(false);
    assert!(app.slot.process_recording.is_none());
    assert!(app.slot.recording_status.contains(no_audio_output()));
    // The task page shows the hint.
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
            egui::CentralPanel::default().show(ui, |ui| app.render_tasks(ui));
        },
    );
    let texts = shown_texts(&output);
    discard_output(output);
    assert!(texts.iter().any(|text| text == no_audio_output()));
    // A device is added: free again after the next test.
    output_mute::MISSING_DEVICE.with(|missing| *missing.borrow_mut() = None);
    app.update_audio_output();
    assert!(
        app.audio_output_error.is_some(),
        "only after the check interval"
    );
    app.audio_output_checked = std::time::Instant::now()
        .checked_sub(AUDIO_OUTPUT_CHECK)
        .unwrap();
    app.update_audio_output();
    assert!(app.audio_output_error.is_none());
    assert_ne!(app.slot_not_ready(), Some(no_audio_output()));
}

#[test]
fn diagnosis_without_audio_output_records_unmuted_and_stops_when_a_device_appears() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    output_mute::MISSING_DEVICE
        .with(|missing| *missing.borrow_mut() = Some("No default output device".into()));
    app.audio_output_checked = std::time::Instant::now()
        .checked_sub(AUDIO_OUTPUT_CHECK)
        .unwrap();
    app.update_audio_output();
    assert!(app.audio_output_blocks());
    // With the diagnostic switch, the missing device no longer locks.
    app.record_without_output = true;
    assert!(!app.audio_output_blocks());
    assert_ne!(app.slot_not_ready(), Some(no_audio_output()));
    // During the run, nothing is muted and nothing is aborted.
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.update_output_mute(&egui::Context::default());
    assert!(app.output_mute.is_none());
    assert!(!app.output_mute_failed);
    assert!(app.automatic_active());
    // If a device appears, the run ends because the playback would be audible.
    output_mute::MISSING_DEVICE.with(|missing| *missing.borrow_mut() = None);
    app.output_mute_checked = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(2))
            .unwrap(),
    );
    app.update_output_mute(&egui::Context::default());
    assert!(app.audio_output_error.is_none());
    assert!(!app.automatic_active());
}

#[test]
fn keep_awake_holds_only_while_recording_and_only_when_chosen() {
    keep_awake::REQUESTED.with(|requested| requested.borrow_mut().clear());
    let requested = || keep_awake::REQUESTED.with(|requested| requested.borrow().clone());
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.keep_awake = false;
    // Option from: Windows is not requested even during recording.
    app.automatic_session = true;
    app.update_keep_awake();
    assert_eq!(requested(), Vec::<bool>::new());
    // Option to: Request once, not again for every image.
    app.keep_awake = true;
    app.update_keep_awake();
    app.update_keep_awake();
    assert_eq!(requested(), [true]);
    // End of session releases Windows again.
    app.automatic_session = false;
    app.update_keep_awake();
    assert_eq!(requested(), [true, false]);
    // Without recording, it remains free even if the option is on.
    app.update_keep_awake();
    assert_eq!(requested(), [true, false]);
    // Turning off the option while recording audio immediately releases.
    app.automatic_session = true;
    app.update_keep_awake();
    app.keep_awake = false;
    app.update_keep_awake();
    assert_eq!(requested(), [true, false, true, false]);
}

#[test]
fn abort_skips_the_title_and_the_session_goes_on_with_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B"].map(track).to_vec();
    app.automatic_session = true;
    app.page = Page::Tasks;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.abort_automatic_recording("test abort");
    assert!(app.slot.automatic_recording.is_none());
    assert!(app.session_skipped.contains("A"));
    assert!(app.automatic_active());
    assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
    assert_eq!(app.page, Page::Tasks);
    assert_eq!(
        app.recording_warning.as_deref(),
        Some("Recording cancelled: test abort")
    );
    assert!(
        app.track_status
            .starts_with("Automatic recording cancelled: test abort"),
        "{}",
        app.track_status
    );
    // Without ready web player B waits; the session remains.
    app.distribute_tasks();
    assert!(app.slot.automatic_recording.is_none());
    assert!(app.automatic_active());
    // If all the other tracks are also canceled, it ends.
    app.session_skipped.insert("B".into());
    app.distribute_tasks();
    assert!(!app.automatic_active());
}

#[test]
fn running_title_can_be_cancelled_and_removed_and_the_session_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B"].map(track).to_vec();
    app.automatic_session = true;
    app.page = Page::Tasks;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    // A track other than the current one is not canceled.
    app.cancel_running_task("B");
    assert_eq!(app.running_task_id(), Some("A"));
    assert_eq!(app.tasks.len(), 2);
    app.cancel_running_task("A");
    assert!(app.slot.automatic_recording.is_none());
    assert_eq!(
        app.tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["B"]
    );
    assert!(app.automatic_active());
    assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
    assert!(
        app.track_status.contains("cancelled and removed"),
        "{}",
        app.track_status
    );
    // No mistake: The user himself has canceled.
    assert!(app.recording_warning.is_none());
    assert!(app.task_aborts.is_empty());
    assert_eq!(app.page, Page::Tasks);
    // A request for a track that is no longer running expires.
    app.cancel_request = Some("A".into());
    let ctx = egui::Context::default();
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_cancel_dialog(ui.ctx());
    });
    discard_output(output);
    assert!(app.cancel_request.is_none());
}

#[test]
fn running_title_can_be_restarted_and_comes_before_all_others() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B", "C"].map(track).to_vec();
    app.automatic_session = true;
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
    // A track other than the current one does not change anything.
    app.restart_running_task("A");
    assert_eq!(app.running_task_id(), Some("B"));
    assert!(app.restart_next.is_none());

    app.restart_running_task("B");
    assert!(app.slot.automatic_recording.is_none());
    assert_eq!(app.tasks.len(), 3);
    assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
    assert!(app.track_status.contains("from the start"));
    assert!(app.recording_warning.is_none());
    assert!(app.task_aborts.is_empty());
    // As long as the web player is not ready, the session remains open.
    app.distribute_tasks();
    assert!(app.automatic_active());
    assert_eq!(app.restart_next.as_deref(), Some("B"));
    // If the user pauses the track in the meantime, it continues normally.
    app.set_paused(&["B".into()], true);
    assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("A".into()));
    app.task_paused.clear();

    // “Recording” also starts a paused track; it also starts over, even if nothing else
    // is open.
    app.task_paused = ["A", "B", "C"].map(String::from).into();
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
    app.restart_running_task("B");
    app.distribute_tasks();
    assert!(app.automatic_active());
    assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("B".into()));
    app.task_paused.clear();
    app.end_automatic_session("Test");
    assert!(app.restart_next.is_none());
    // Without a session, the track does not start again; it continues.
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("B")]);
    app.restart_running_task("B");
    assert_eq!(app.running_task_id(), Some("B"));
}

#[test]
fn restart_during_a_gap_repeat_keeps_the_first_file_and_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let first = dir.path().join("first recording.wav");
    std::fs::write(&first, b"first attempt").unwrap();
    app.tasks = vec![track("A")];
    app.automatic_session = true;
    app.task_outputs.insert("A".into(), first.clone());
    app.gap_retries.insert(
        "A".into(),
        FirstTake {
            path: first.clone(),
            takes: 1,
            gaps: None,
            silences: Vec::new(),
        },
    );
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.restart_running_task("A");
    // The existing output does not end the session.
    app.distribute_tasks();
    assert!(app.automatic_active());
    assert_eq!(app.next_unclaimed_task().map(|t| t.id), Some("A".into()));
    assert!(app.gap_retries.contains_key("A"));
    assert_eq!(std::fs::read(&first).unwrap(), b"first attempt");
}

#[test]
fn aborted_capture_on_the_task_page_keeps_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Track.wav");
    capture_wav(&path, 1, 2);
    let mut app = test_app(dir.path());
    app.page = Page::Tasks;
    app.slot.process_aborted = true;
    app.slot.recording_stopping = true;
    app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
    assert_eq!(app.page, Page::Tasks);
    assert!(!path.exists());
    app.page = Page::History;
    app.show_recording_failure("error");
    assert_eq!(app.page, Page::Settings);
}

#[test]
fn page_is_locked_while_an_automatic_run_lasts() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    // Without a run, the page is free; this is passed once.
    let (locked, script) = app.page_lock_change().unwrap();
    assert!(!locked && script.ends_with("(false);"), "{script}");
    app.slot.page_lock_sent = Some(false);
    assert!(app.page_lock_change().is_none());
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    let (locked, script) = app.page_lock_change().unwrap();
    assert!(locked && script.ends_with("(true);"), "{script}");
    app.slot.page_lock_sent = Some(true);
    assert!(app.page_lock_change().is_none());
    // A new document does not know the block and gets it again.
    app.slot
        .track_sender
        .send(Ok(tracks::Message::RecognitionReady))
        .unwrap();
    app.poll_tracks();
    assert_eq!(app.page_lock_change().map(|change| change.0), Some(true));
    app.slot.page_lock_sent = Some(true);
    app.slot.automatic_recording = None;
    assert_eq!(app.page_lock_change().map(|change| change.0), Some(false));
}

#[test]
fn page_load_while_playing_aborts_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.automatic_session = true;
    let mut run = automatic_recording::Run::new(vec![track("A")]).unwrap();
    let now = std::time::Instant::now();
    run.capture_started(now.checked_sub(std::time::Duration::from_secs(2)).unwrap());
    assert!(run.start_playback(now));
    assert!(run.playback_started(&track("A"), now, 200.0));
    app.slot.automatic_recording = Some(run);
    app.slot
        .track_sender
        .send(Ok(tracks::Message::Playback { state: None }))
        .unwrap();
    app.poll_tracks();
    assert!(app.slot.automatic_recording.is_none());
    assert!(
        app.track_status.contains("reloaded or left"),
        "{}",
        app.track_status
    );
}

#[test]
fn own_navigation_before_playback_keeps_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    let mut run = automatic_recording::Run::new(vec![track("A")]).unwrap();
    let now = std::time::Instant::now();
    run.capture_started(now.checked_sub(std::time::Duration::from_secs(2)).unwrap());
    assert!(run.start_playback(now));
    app.slot.automatic_recording = Some(run);
    app.slot
        .track_sender
        .send(Ok(tracks::Message::Playback { state: None }))
        .unwrap();
    app.poll_tracks();
    assert!(app.slot.automatic_recording.is_some());
}

#[test]
fn session_waits_for_the_player_and_ends_when_nothing_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    // Open track, but not a web player in tests: The session is waiting.
    app.automatic_session = true;
    app.distribute_tasks();
    assert!(app.automatic_session);
    assert!(app.slot.automatic_recording.is_none());
    app.task_outputs
        .insert("A".into(), dir.path().join("A.wav"));
    app.distribute_tasks();
    assert!(!app.automatic_session);
}

#[test]
fn mute_ends_only_when_the_player_is_paused_or_after_the_limit() {
    use tracks::PlaybackState;
    let now = std::time::Instant::now();
    let mut hold = None;
    // If the web player is still running (or starts the next track), the device remains
    // muted.
    for state in [
        Some(PlaybackState::Playing),
        Some(PlaybackState::Ended),
        Some(PlaybackState::NoMedia),
        Some(PlaybackState::Loading),
        None,
    ] {
        assert!(!may_unmute(state, &mut hold, now), "{state:?}");
    }
    assert_eq!(hold, Some(now + UNMUTE_HOLD));
    // Shortly before the border not yet, “paused” immediately.
    assert!(!may_unmute(
        Some(PlaybackState::Playing),
        &mut hold,
        (now + UNMUTE_HOLD)
            .checked_sub(std::time::Duration::from_millis(1))
            .unwrap()
    ));
    assert!(may_unmute(Some(PlaybackState::Paused), &mut hold, now));
    assert_eq!(hold, None);
    // Without pause, the muting ends after the limit.
    assert!(!may_unmute(Some(PlaybackState::Playing), &mut hold, now));
    assert!(may_unmute(
        Some(PlaybackState::Playing),
        &mut hold,
        now + UNMUTE_HOLD
    ));
    assert_eq!(hold, None);
}

#[test]
fn clock_mismatch_leaves_the_title_open_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B"].map(track).to_vec();
    app.automatic_session = true;
    app.page = Page::Tasks;
    let abort = |app: &mut AudioLibraryApp, reason| {
        // As in `start_slot_run`, starting the run clears the queued status.
        app.restart_next = None;
        app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
        app.abort_automatic_recording_with_media(
            "Playback was interrupted before the end of the track",
            Some((Some(reason), None)),
        );
        app.next_unclaimed_task().map(|track| track.id)
    };
    let mismatch = tracks::InterruptionReason::ClockMismatch;
    assert_eq!(abort(&mut app, mismatch), Some("A".into()));
    assert!(app.track_status.contains("recorded once more"));
    assert!(app.automatic_active());
    // The second abort skips the track like any other.
    assert_eq!(abort(&mut app, mismatch), Some("B".into()));
    assert!(!app.track_status.contains("recorded once more"));
    // Other reasons do not repeat.
    app.session_skipped.clear();
    app.clock_retries.clear();
    assert_eq!(
        abort(&mut app, tracks::InterruptionReason::Paused),
        Some("B".into())
    );
    // Without a session or with an existing edition also not.
    app.session_skipped.clear();
    app.automatic_session = false;
    assert_eq!(abort(&mut app, mismatch), Some("B".into()));
    app.session_skipped.clear();
    app.automatic_session = true;
    app.task_outputs
        .insert("A".into(), dir.path().join("A.wav"));
    assert_eq!(abort(&mut app, mismatch), Some("B".into()));
    assert!(app.clock_retries.is_empty());
}

#[test]
fn pending_start_waits_for_the_pause_and_gives_up_after_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let ctx = egui::Context::default();
    app.tasks = vec![track("A")];
    app.session_group = Some(Some("Album X".into()));
    app.slot.playback_state = Some(tracks::PlaybackState::Playing);
    // Within the deadline, the start waits, the group remains selected.
    app.pending_start = Some(PendingStart {
        preferred: Some("A".into()),
        until: std::time::Instant::now() + PAUSE_BEFORE_START,
    });
    app.drive_pending_start(&ctx);
    assert!(app.pending_start.is_some());
    assert_eq!(app.session_group, Some(Some("Album X".into())));
    // After the period without pause: abandoned, with reason.
    app.pending_start.as_mut().unwrap().until = std::time::Instant::now();
    app.drive_pending_start(&ctx);
    assert!(app.pending_start.is_none());
    assert_eq!(app.session_group, None);
    assert!(!app.automatic_active());
    assert!(app.track_status.contains("did not pause within 5 s"));
}

#[test]
fn webplayer_is_paused_after_the_last_task_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test track.wav");
    capture_wav(&path, 7, 5);
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.automatic_session = true;
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    // Measured: The web player plays the next track of his list after the end.
    app.slot.playback_state = Some(tracks::PlaybackState::Playing);
    PAUSE_REQUESTS.with(|count| count.set(0));
    app.finish_process_capture(&ctx, Ok(capture(&path, 12).unwrap()), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    take_reports();
    assert!(app.tasks.is_empty());
    assert!(app.slot.automatic_recording.is_none());
    assert!(app.track_status.starts_with("Tasks done."));
    assert_eq!(PAUSE_REQUESTS.with(std::cell::Cell::get), 1);
}

#[test]
fn finished_title_is_followed_by_the_next_open_title() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("A.wav");
    std::fs::write(&output, b"A").unwrap();
    let summary = |path: &std::path::Path| {
        Ok(process_loopback::RecordingSummary {
            info: process_loopback::RecordingInfo {
                path: path.to_path_buf(),
                sample_rate: 48_000,
                channels: 2,
            },
            frames: 2,
        })
    };
    let mut app = test_app(dir.path());
    app.tasks = ["A", "B"].map(track).to_vec();
    app.automatic_session = true;
    app.page = Page::Tasks;
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.conversion_warning = Some("Not checked".into());
    app.finish_recording(&summary(&output));
    assert_eq!(app.task_outputs.get("A"), Some(&output));
    let run = app.slot.automatic_recording.as_ref().unwrap();
    assert_eq!(run.track().id, "B");
    assert!(matches!(
        run.phase(),
        automatic_recording::Phase::WaitingForSilence { .. }
    ));
    // The recording does not change sides.
    assert_eq!(app.page, Page::Tasks);
    // Without another open track, the run ends, then the session.
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.automatic_session = true;
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.conversion_warning = Some("Not checked".into());
    app.finish_recording(&summary(&output));
    assert!(app.slot.automatic_recording.is_none());
    app.distribute_tasks();
    assert!(!app.automatic_active());
}

#[test]
fn added_title_without_a_loaded_player_is_not_started() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.output_folder = Some(dir.path().to_path_buf());
    app.output_format = Some(output_folder::OutputFormat::Wav);
    app.recognition_enabled = true;
    app.tasks = vec![track("A")];
    app.page = Page::Tasks;
    app.start_automatic_recording(Some("A"));
    assert!(app.slot.automatic_recording.is_none());
    assert!(!app.automatic_session);
    assert!(
        app.track_status
            .starts_with("Automatic recording not started: Web player"),
        "{}",
        app.track_status
    );
    assert_eq!(app.page, Page::Tasks);
}

/// Values from the user tests: Excerpt `30.000 s`, full track `300.327 s` at 5:00 on the
/// page.
#[test]
fn excerpt_aborts_the_run_and_keeps_the_known_length() {
    let dir = tempfile::tempdir().unwrap();
    // Measured preview length was 30.000 s. Full tracks measured 300.327 s and 518.322 s
    // despite displayed durations of 5:00 and 8:42.
    for (known, reported, aborted) in [
        (300.0, 30.0, true),
        (300.0, 300.327, false),
        (522.0, 518.322, false),
    ] {
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.task_durations.insert(track("A").id, known);
        {
            app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
            app.slot
                .track_sender
                .send(Ok(tracks::Message::TrackBoundary {
                    boundary: tracks::TrackBoundary::Start,
                    track: track("A"),
                    position: 0.0,
                    duration: reported,
                    reason: None,
                    trigger: None,
                    received_at: None,
                }))
                .unwrap();
            app.poll_tracks();
            assert_eq!(
                app.slot.automatic_recording.is_none(),
                aborted,
                "{reported}"
            );
        }
        let kept = app.task_durations.get(&track("A").id).copied().unwrap();
        if aborted {
            assert_eq!(kept, known);
            assert!(app.session_skipped.contains(&track("A").id));
        } else {
            // The stored value remains below 0.5 s deviation, otherwise the length from
            // the web player applies.
            let expected = if (reported - known).abs() < 0.5 {
                known
            } else {
                reported
            };
            assert_eq!(kept, expected, "{reported}");
            assert!(!app.session_skipped.contains(&track("A").id));
        }
    }
}

#[test]
fn listening_stays_on_across_titles_until_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    let a = track("A");
    let b = track("B");
    let now = std::time::Instant::now();
    let later = now + std::time::Duration::from_secs(2);
    assert!(!app.mute_wanted());
    let mut run = automatic_recording::Run::new(vec![a.clone()]).unwrap();
    run.add(b.clone());
    app.slot.automatic_recording = Some(run);
    assert!(app.mute_wanted());
    app.listening = true;
    // Before the start of your own track, it remains mute.
    assert!(app.mute_wanted());
    let run = app.slot.automatic_recording.as_mut().unwrap();
    run.capture_started(now);
    assert!(app.mute_wanted());
    let run = app.slot.automatic_recording.as_mut().unwrap();
    assert!(run.start_playback(later));
    assert!(!app.mute_wanted());
    let run = app.slot.automatic_recording.as_mut().unwrap();
    assert!(run.playback_started(&a, later, 10.0));
    assert!(!app.mute_wanted());
    // Track end and change to the next track: mute, but the listening remains on.
    let run = app.slot.automatic_recording.as_mut().unwrap();
    assert!(run.playback_ended(&a));
    assert!(app.mute_wanted());
    let run = app.slot.automatic_recording.as_mut().unwrap();
    assert!(run.advance(later));
    assert!(app.mute_wanted());
    assert!(app.listening);
    // The next own track can be heard again.
    app.slot.automatic_recording = Some(finished_run(&b));
    assert!(app.mute_wanted());
    let mut run = automatic_recording::Run::new(vec![b.clone()]).unwrap();
    run.capture_started(now);
    assert!(run.start_playback(later));
    assert!(run.playback_started(&b, later, 10.0));
    app.slot.automatic_recording = Some(run);
    assert!(!app.mute_wanted());
    // Run to the end: nothing silent, the listening remains on.
    app.slot.automatic_recording = None;
    assert!(!app.mute_wanted());
    assert!(!app.listening_now());
    assert!(app.listening);
    // Turned off: the playing track is mute again.
    let mut run = automatic_recording::Run::new(vec![a.clone()]).unwrap();
    run.capture_started(now);
    assert!(run.start_playback(later));
    assert!(run.playback_started(&a, later, 10.0));
    app.slot.automatic_recording = Some(run);
    assert!(!app.mute_wanted());
    app.listening = false;
    assert!(app.mute_wanted());
}

#[test]
fn second_start_while_recording_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app(dir.path());
    app.output_folder = Some(dir.path().to_path_buf());
    app.output_format = Some(output_folder::OutputFormat::Wav);
    app.recognition_enabled = true;
    app.tasks = vec![track("A"), track("B")];
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    app.start_automatic_recording(Some("B"));
    assert!(
        app.track_status.contains(slot_busy()),
        "{}",
        app.track_status
    );
}

#[test]
fn automatic_abort_keeps_the_reported_media_diagnosis_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("task-aborts.json");
    let track = tracks::Track {
        id: "A1".into(),
        title: "Test track".into(),
    };
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.task_aborts_path = Some(path.clone());
    app.task_aborts.clear();

    // The web player observer reports “paused” or “clock_mismatch” regardless of the
    // triggering event.
    for (reason, event, duration) in [
        ("paused", "pause", "10.0"),
        ("clock_mismatch", "timeupdate", "null"),
    ] {
        let now = std::time::Instant::now();
        let mut run = automatic_recording::Run::new(vec![track.clone()]).unwrap();
        run.capture_started(now);
        assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
        assert!(run.playback_started(&track, now, 10.0));
        app.slot.automatic_recording = Some(run);
        let json = format!(
            r#"{{"type":"track_boundary","boundary":"interrupted","track":{{"id":"A1","title":"Test track"}},"position":5.0,"duration":10.0,"reason":"{reason}","trigger":{{"event":"{event}","position":5.125,"duration":{duration}}}}}"#
        );
        app.slot
            .track_sender
            .send(Ok(serde_json::from_str(&json).unwrap()))
            .unwrap();
        app.poll_tracks();
        assert!(app.slot.automatic_recording.is_none());
        assert!(app.task_aborts_error.is_none());

        let restored = task_store::load_aborts(&path).unwrap();
        assert!(restored.contains_key(&track.id));
    }

    app.reset_task(&track.id);
    assert!(task_store::load_aborts(&path).unwrap().is_empty());
}

#[test]
fn new_recording_of_a_track_drops_its_earlier_abort_and_dates_a_new_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("task-aborts.json");
    let mut app = test_app(dir.path());
    app.output_folder = Some(dir.path().to_path_buf());
    app.output_format = Some(output_folder::OutputFormat::Wav);
    app.recognition_enabled = true;
    app.tasks = vec![track("A"), track("B")];
    app.task_aborts_path = Some(path.clone());
    for id in ["A", "B"] {
        app.task_aborts.insert(
            id.into(),
            task_store::Abort::new(Some(1_798_720_496_789), None, Some("earlier"), None),
        );
    }
    app.save_task_aborts();

    let before = task_store::now_utc_ms().unwrap();
    // Without a web player the capture cannot start; that error is new and has its time.
    assert!(!app.start_slot_run(track("A")));
    let error = app.task_errors.get("A").unwrap();
    assert!(error.utc_ms.unwrap() >= before, "{error:?}");
    let saved = task_store::load_aborts(&path).unwrap();
    assert!(!saved.contains_key("A"));
    assert!(saved.contains_key("B"));
}

#[test]
fn interrupted_track_cannot_be_completed_by_a_late_end_event() {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let track = tracks::Track {
        id: "A1".into(),
        title: "Test track".into(),
    };
    for (boundary, position) in [
        (tracks::TrackBoundary::Start, 0.0),
        (tracks::TrackBoundary::Interrupted, 5.0),
        (tracks::TrackBoundary::End, 10.0),
    ] {
        app.slot
            .track_sender
            .send(Ok(tracks::Message::TrackBoundary {
                boundary,
                track: track.clone(),
                position,
                duration: 10.0,
                reason: (matches!(boundary, tracks::TrackBoundary::Interrupted))
                    .then_some(tracks::InterruptionReason::ClockMismatch),
                trigger: (matches!(boundary, tracks::TrackBoundary::Interrupted)).then_some(
                    tracks::InterruptionTrigger {
                        event: "timeupdate".into(),
                        position: Some(5.1),
                        duration: Some(11.0),
                        paused: Some(false),
                        same_track: Some(true),
                    },
                ),
                received_at: None,
            }))
            .unwrap();
    }

    app.poll_tracks();
    let observation = app.slot.track_boundary.as_ref().unwrap();
    assert!(observation.interrupted);
    assert_eq!(
        observation.interruption_reason,
        Some(tracks::InterruptionReason::ClockMismatch)
    );
    let trigger = observation.interruption_trigger.as_ref().unwrap();
    assert_eq!(trigger.event, "timeupdate");
    assert_eq!(trigger.position, Some(5.1));
    assert_eq!(trigger.duration, Some(11.0));
    assert_eq!(observation.end, None);

    app.slot
        .track_sender
        .send(Ok(tracks::Message::TrackBoundary {
            boundary: tracks::TrackBoundary::Interrupted,
            track,
            position: 5.0,
            duration: 10.0,
            reason: Some(tracks::InterruptionReason::ClockMismatch),
            trigger: Some(tracks::InterruptionTrigger {
                event: "invalid event".into(),
                position: Some(5.0),
                duration: Some(10.0),
                paused: None,
                same_track: None,
            }),
            received_at: None,
        }))
        .unwrap();
    app.poll_tracks();
    assert!(app
        .slot
        .track_boundary
        .as_ref()
        .unwrap()
        .interruption_trigger
        .is_none());
    assert!(app.track_status.contains("Invalid diagnosis"));
}
