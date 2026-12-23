//! Finishing a capture: gaps, repeats, silence, trimming, output and reports.

use super::*;

#[test]
fn recording_with_capture_gaps_stays_in_the_task_list() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test track.wav");
    capture_wav(&path, 7, 5);
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    let mut result = capture(&path, 12).unwrap();
    result.warning = Some("The process recording contains an interruption".into());
    app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.task_outputs.get("A"), Some(&path));
    assert!(app.history.iter().all(|entry| entry.path != path));
    assert!(!app.slot.capture_problem);
}

#[test]
fn gaps_only_in_the_cut_off_silence_still_finish_the_task() {
    for (gaps_end, finished) in [(Some(7), true), (Some(8), false), (None, false)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Test track.wav");
        // Seven frames of silence before the track are cut off.
        capture_wav(&path, 7, 5);
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        let mut result = capture(&path, 12).unwrap();
        result.warning = Some("The process recording contains an interruption".into());
        result.gaps_end = gaps_end;
        app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        assert_eq!(app.tasks.is_empty(), finished, "gaps up to {gaps_end:?}");
        assert_eq!(
            app.history.iter().any(|entry| entry.path == path),
            finished,
            "gaps up to {gaps_end:?}"
        );
        let reports = take_reports();
        if finished {
            // Only in the log: no reference in the history, no warning above.
            let entry = app.history.iter().find(|entry| entry.path == path).unwrap();
            assert!(entry.note.is_none());
            assert!(app.recording_warning.is_none());
            assert!(reports
                .iter()
                .any(|text| text
                    .contains("Warning: Only in the cut-off lead-in: The process recording")));
        }
    }
}

#[test]
fn gap_note_names_count_duration_and_place_in_the_track() {
    // Measured on 07-12-2026: "God Is a DJ" and "Empty Shell".
    let god = gap_note(1, 1440, Some(6_489_120), Some(186_405), 48_000);
    assert!(
        god.starts_with("The raw recording has 1 gap with 30 ms of silence in total"),
        "{god}"
    );
    assert!(
        god.contains("the last one ends at 2:11 in the track"),
        "{god}"
    );
    let shell = gap_note(2, 2340, Some(5_264_100), Some(215_665), 48_000);
    assert!(
        shell.starts_with("The raw recording has 2 gaps with 48 ms of silence in total"),
        "{shell}"
    );
    assert!(shell.contains("at 1:45 in the track"), "{shell}");
    // Without advance, the position counts from the start of recording, with
    // Discontinuity it is unknown.
    assert!(gap_note(1, 480, Some(96_000), None, 48_000).contains("at 0:02 of the recording"));
    let unknown = gap_note(0, 0, None, Some(10), 48_000);
    assert!(unknown.starts_with("The recording reports a disturbance (discontinuity)"));
    assert!(unknown.contains("the spot is not known"));
}

#[test]
fn recording_with_a_gap_in_the_music_explains_itself_in_the_task_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test track.wav");
    capture_wav(&path, 7, 5);
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    let mut result = capture(&path, 12).unwrap();
    result.warning = Some("The process recording contains an interruption".into());
    // The gap ends after the cut-off lead of 7 frames.
    result.gaps_end = Some(9);
    result.gaps = 1;
    result.gap_frames = 2;
    app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    take_reports();
    assert_eq!(app.tasks.len(), 1, "stays for checking");
    let note = app.task_output_notes.get("A").unwrap().clone();
    assert!(note.starts_with("The raw recording has 1 gap"), "{note}");
    // Saved: back there after loading.
    let path = task_store::notes_path().unwrap();
    assert_eq!(task_store::load_notes(&path).unwrap().get("A"), Some(&note));
    // The line shows only the state; the gap is in the log.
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
    assert!(texts.iter().any(|text| text == "Recorded"), "{texts:?}");
    assert!(
        !texts
            .iter()
            .any(|text| text.starts_with("Gap –") || text.contains("do not go to the history")),
        "{texts:?}"
    );
    // Without output, the note is omitted during storage.
    app.task_outputs.clear();
    app.save_task_output_notes();
    assert!(task_store::load_notes(&path).unwrap().is_empty());
}

#[test]
fn gap_in_the_music_is_recorded_once_more_without_touching_the_first_file() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    let gap_result = |path: &std::path::Path| {
        let mut result = capture(path, 12).unwrap();
        result.warning = Some("The process recording contains an interruption".into());
        result.gaps_end = Some(9);
        result.gaps = 1;
        result.gap_frames = 2;
        result
    };
    // First attempt with gap: same track again.
    let raw = dir.path().join("first.wav");
    capture_wav(&raw, 7, 5);
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    app.finish_process_capture(&ctx, Ok(gap_result(&raw)), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    take_reports();
    let first = app.task_outputs.get("A").unwrap().clone();
    let first_bytes = std::fs::read(&first).unwrap();
    let run = app
        .slot
        .automatic_recording
        .as_ref()
        .expect("run continues");
    assert_eq!(run.track().id, "A");
    assert!(matches!(
        run.phase(),
        automatic_recording::Phase::WaitingForSilence { .. }
    ));
    assert_eq!(
        app.gap_retries.get("A").map(|take| &take.path),
        Some(&first)
    );
    assert!(app.track_status.contains("recorded once more"));
    // Every further attempt with a gap is repeated until the last one (the second, on
    // macOS the third); each gets its own file and the first one stays as it was.
    let mut outputs = vec![first.clone()];
    for take in 2..=GAP_TAKES {
        let raw = dir.path().join(format!("take {take}.wav"));
        capture_wav(&raw, 7, 5);
        app.slot.automatic_recording = Some(finished_run(&track("A")));
        app.slot.track_boundary = Some(observed(&track("A")));
        app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
        app.finish_process_capture(&ctx, Ok(gap_result(&raw)), Some(CAPTURE_START));
        wait_for_output(&mut app, &ctx);
        take_reports();
        let output = app.task_outputs.get("A").unwrap().clone();
        assert!(!outputs.contains(&output), "take {take}");
        assert!(output.exists());
        outputs.push(output);
        let last = take == GAP_TAKES;
        assert_eq!(app.slot.automatic_recording.is_none(), last, "take {take}");
        if !last {
            assert_eq!(
                app.gap_retries.get("A").map(|first| first.takes),
                Some(take)
            );
            assert_eq!(
                app.gap_retries.get("A").map(|first| &first.path),
                Some(&first)
            );
        }
    }
    assert_eq!(std::fs::read(&first).unwrap(), first_bytes);
    assert!(app.gap_retries.is_empty());
    assert_eq!(app.tasks.len(), 1, "stays for checking");
    let note = app.task_output_notes.get("A").unwrap();
    assert!(note.contains(&format!("the first recording is at {}", first.display())));
}

#[test]
fn gap_in_the_music_shows_in_the_running_row_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.slot.automatic_recording = automatic_recording::Run::new(vec![track("A")]);
    let mut observation = observed(&track("A"));
    observation.end = None;
    observation.end_received_frame = None;
    app.slot.track_boundary = Some(observation);
    let note = |app: &mut AudioLibraryApp, start: u64, frames: u64| {
        AudioLibraryApp::note_live_gap(
            &mut app.slot.live_gaps,
            app.slot.automatic_recording.as_ref(),
            app.slot.track_boundary.as_ref(),
            process_capture::Gap { start, frames },
        );
    };
    // Before the received start (frame 48 000): Forward, no display.
    note(&mut app, 47_999, 480);
    assert_eq!(app.slot.live_gaps, None);
    // 131 s after the start: in the music.
    note(&mut app, 48_000 + 131 * 48_000, 480);
    assert_eq!(
        app.slot.live_gaps,
        Some(LiveGaps {
            count: 1,
            frames: 480,
            last_at: 0.01 + 131.0
        })
    );
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                AudioLibraryApp::render_task_row(
                    ui,
                    &track("A"),
                    None,
                    (None, None),
                    Some((131.0, 270.0)),
                    false,
                );
            });
        },
    );
    let texts = shown_texts(&output);
    discard_output(output);
    // The row shows only the progress; the gap is in the log.
    assert!(
        texts.iter().any(|text| text == "Recording 49 %"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|text| text.contains("gap")), "{texts:?}");
    // The message appears as a WARN in the log and appears orange there.
    assert_eq!(log_color(app_log::Level::Warn), GAP_COLOR);
    // After the received end, a gap no longer counts.
    app.slot.track_boundary.as_mut().unwrap().end_received_frame = Some(48_000 + 200 * 48_000);
    note(&mut app, 48_000 + 201 * 48_000, 480);
    assert_eq!(app.slot.live_gaps.unwrap().count, 1);
}

#[test]
fn player_title_names_the_file_the_history_and_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    let raw = dir.path().join("Track A.wav");
    capture_wav(&raw, 7, 5);
    // The list showed “Track A”, the web player reports a different text at the start of
    // the same ID.
    let mut run = finished_run(&track("A"));
    assert_eq!(
        run.retitle("Title according to the web player"),
        Some("Track A".into())
    );
    app.slot.automatic_recording = Some(run);
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    app.apply_player_title("A", "Track A", "Title according to the web player");
    assert_eq!(app.tasks[0].title, "Title according to the web player");
    assert_eq!(
        task_store::load().unwrap()[0].title,
        "Title according to the web player"
    );
    app.finish_process_capture(&ctx, Ok(capture(&raw, 12).unwrap()), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    take_reports();
    let entry = app
        .history
        .iter()
        .find(|entry| entry.track_id.as_deref() == Some("A"))
        .expect("in the history");
    assert_eq!(
        entry.title.as_deref(),
        Some("Title according to the web player")
    );
    assert_eq!(
        entry.path,
        dir.path().join("Title according to the web player.wav"),
        "file name follows the web player"
    );
    assert!(entry.path.is_file());
    assert!(!raw.exists());
    assert!(!app.slot.retitled);
}

/// Two recordings of the same track with gaps in different places: the repetition is
/// filled from the first and is finished with it.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "One sequence from the first recording to the repaired file"
)]
fn gap_of_the_repeat_is_filled_from_the_first_take() {
    for format in [
        output_folder::OutputFormat::Wav,
        output_folder::OutputFormat::Flac,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let history_count = app.history.len();
        // Noise with a fixed starting value as music, before silent lead.
        let mut state = 88_172_645_463_325_252_u64;
        let music: Vec<i16> = (0..60_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 51) as i16 + 100
            })
            .collect();
        let record = |app: &mut AudioLibraryApp, lead: usize, start: usize| {
            let mut samples = vec![0_i16; lead * 2];
            samples.extend(&music);
            let gap = process_capture::Gap {
                start: (lead + start) as u64,
                frames: 480,
            };
            let at = (lead + start) * 2;
            samples[at..at + 960].fill(0);
            for index in 0..128 {
                samples[at + 960 + index] = music[start * 2 + index];
            }
            let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            let mut bytes =
                process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
            bytes.extend(data);
            let path = dir.path().join(format!("Run {lead}.wav"));
            std::fs::write(&path, bytes).unwrap();
            let mut result = capture(&path, (samples.len() / 2) as u64).unwrap();
            result.warning = Some("The process recording contains an interruption".into());
            result.gaps_end = Some(gap.start + gap.frames);
            result.gaps = 1;
            result.gap_frames = gap.frames;
            result.gap_list = Some(vec![gap]);
            app.slot.automatic_recording = Some(finished_run(&track("A")));
            app.slot.track_boundary = Some(observed(&track("A")));
            app.slot.recording_format = Some(format);
            app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
            wait_for_output(app, &ctx);
            take_reports()
        };
        record(&mut app, 700, 8_000);
        let first = app.gap_retries.get("A").unwrap().clone();
        assert_eq!(
            first.gaps.as_deref(),
            Some(
                [process_capture::Gap {
                    start: 8_000,
                    frames: 480
                }]
                .as_slice()
            )
        );
        let first_bytes = std::fs::read(&first.path).unwrap();
        app.recording_warning = None;

        let reports = record(&mut app, 300, 20_000);
        assert!(app.tasks.is_empty(), "finished, in the history");
        assert_eq!(app.history.len(), history_count + 1);
        assert!(app.task_output_notes.is_empty());
        assert!(app.gap_retries.is_empty());
        assert!(app.recording_warning.is_none());
        let outcomes: Vec<_> = app
            .gap_log
            .newest_first()
            .map(|report| (report.repeat, report.outcome.clone()))
            .collect();
        assert_eq!(
            outcomes,
            [
                (true, gap_log::Outcome::Filled),
                (false, gap_log::Outcome::Repeated)
            ]
        );
        assert!(reports
            .iter()
            .any(|report| report.contains("filled from the first recording: 1 place, 544 frames")));
        assert_eq!(std::fs::read(&first.path).unwrap(), first_bytes);
        let output = app
            .history
            .iter()
            .map(|entry| entry.path.clone())
            .find(|path| path.starts_with(dir.path()))
            .unwrap();
        assert_ne!(output, first.path);
        let stored: Vec<i16> = if format == output_folder::OutputFormat::Flac {
            claxon::FlacReader::open(&output)
                .unwrap()
                .samples()
                .map(|sample| i16::try_from(sample.unwrap()).unwrap())
                .collect()
        } else {
            wav_samples(&output)
        };
        assert_eq!(stored, music, "every sample of the track");
    }
}

#[test]
fn gap_free_repeat_moves_the_title_to_the_history_and_keeps_the_first_file() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    let history_count = app.history.len();
    let first = dir.path().join("first recording.wav");
    std::fs::write(&first, b"first attempt").unwrap();
    app.gap_retries.insert(
        "A".into(),
        FirstTake {
            path: first.clone(),
            takes: 1,
            gaps: None,
            silences: Vec::new(),
        },
    );
    app.task_output_notes.insert("A".into(), "gap".into());
    let raw = dir.path().join("second.wav");
    capture_wav(&raw, 7, 5);
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    app.finish_process_capture(&ctx, Ok(capture(&raw, 12).unwrap()), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    take_reports();
    assert!(app.tasks.is_empty(), "finished, in the history");
    assert_eq!(app.history.len(), history_count + 1);
    assert!(!app.task_output_notes.contains_key("A"));
    assert!(app.gap_retries.is_empty());
    assert_eq!(std::fs::read(&first).unwrap(), b"first attempt");
}

#[test]
fn automatic_wav_loses_its_leading_silence_and_gets_a_report() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test track.wav");
    let samples = capture_wav(&path, 7, 5);
    take_reports();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    app.finish_process_capture(&ctx, capture(&path, 12), Some(CAPTURE_START));
    assert!(app.slot.conversion.is_some());
    wait_for_output(&mut app, &ctx);
    assert_eq!(wav_samples(&path), samples[14..]);
    // The finished task is now in history, no longer in the list.
    assert!(app.tasks.is_empty());
    assert!(app.task_outputs.is_empty());
    assert!(app
        .history
        .iter()
        .any(|entry| entry.path == path && entry.title.as_deref() == Some("Track A")));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    let reports = take_reports();
    let [report] = reports.as_slice() else {
        panic!("{reports:?}");
    };
    for expected in [
        "Track ID: A",
        "Title: Track A",
        "Length of the recording: 12 frames",
        "Track start: position 0.010 s, received at frame 48000 (1.000 s)",
        "Media time 0 by back-calculation: frame 3 to 6",
        "First signal in the recording: frame 7 (0.000 s)",
        "Removed at the start: 7 frames (0.000 s)",
        "Track end: position 10.000 s, received at frame 528000 (11.000 s)",
        "Interruption: none",
    ] {
        assert!(report.contains(expected), "{expected}\n{report}");
    }
    assert!(
        report.contains(&format!("File: {}", path.display())),
        "{report}"
    );
}

#[test]
fn automatic_flac_starts_at_the_first_signal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Test track.wav");
    let samples = capture_wav(&path, 4, 3);
    take_reports();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.tasks = vec![track("A")];
    app.slot.automatic_recording = Some(finished_run(&track("A")));
    app.slot.track_boundary = Some(observed(&track("A")));
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    app.finish_process_capture(&ctx, capture(&path, 7), Some(CAPTURE_START));
    wait_for_output(&mut app, &ctx);
    let flac = path.with_extension("flac");
    assert!(app.tasks.is_empty());
    assert!(app.history.iter().any(|entry| entry.path == flac));
    let mut reader = claxon::FlacReader::open(&flac).unwrap();
    let decoded: Vec<i16> = reader
        .samples()
        .map(|sample| i16::try_from(sample.unwrap()).unwrap())
        .collect();
    assert_eq!(decoded, samples[8..]);
    let reports = take_reports();
    assert_eq!(reports.len(), 1);
    assert!(
        reports[0].contains("Removed at the start: 4 frames"),
        "{}",
        reports[0]
    );
}

#[test]
fn manual_capture_keeps_its_silence_but_gets_a_report() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Web-player-recording.wav");
    let samples = capture_wav(&path, 5, 2);
    take_reports();
    let ctx = egui::Context::default();
    let mut app = test_app(dir.path());
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    app.finish_process_capture(&ctx, capture(&path, 7), Some(CAPTURE_START));
    assert!(app.slot.conversion.is_none());
    assert_eq!(wav_samples(&path), samples);
    let reports = take_reports();
    assert_eq!(reports.len(), 1);
    for expected in [
        "Track ID: not reported",
        "First signal in the recording: not known",
        "Removed at the start: nothing",
    ] {
        assert!(reports[0].contains(expected), "{expected}\n{}", reports[0]);
    }
}

#[test]
fn failed_process_capture_does_not_finish_a_task_or_publish_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("capture.wav");
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.tasks = vec![tracks::Track {
        id: "B123".into(),
        title: "Test track".into(),
    }];
    app.slot.process_recording =
        Some(process_loopback::ProcessRecording::start(0, path.clone()).unwrap());
    app.slot.output_target = Some(path.clone());
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.slot.process_recording.is_some() && std::time::Instant::now() < deadline {
        app.poll_recording(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        app.slot.process_recording.is_none(),
        "recording worker did not answer: {}",
        app.slot.recording_status
    );
    assert!(
        app.slot.recording_status.contains("failed"),
        "{}",
        app.slot.recording_status
    );
    assert!(app.slot.conversion.is_none());
    assert_eq!(app.tasks.len(), 1);
    assert!(!path.exists());
    assert!(!path.with_extension("flac").exists());
}

#[test]
fn diagnostic_capture_never_starts_conversion_or_completes_a_task() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("capture.wav");
    capture_wav(&path, 1, 2);
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.tasks = vec![tracks::Track {
        id: "B123".into(),
        title: "Test track".into(),
    }];
    let history_count = app.history.len();
    app.slot.process_diagnostic = true;
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    app.slot.recording_stopping = true;
    app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
    assert!(app.slot.recording_status.contains("No FLAC, no history"));
    // The diagnostic WAV has started and ended by the user himself.
    assert!(path.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(!app.slot.process_diagnostic);
    assert!(!app.slot.recording_stopping);
    assert!(app.slot.conversion.is_none());
    assert!(app.slot.recording_format.is_none());
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.history.len(), history_count);
    assert!(!path.with_extension("flac").exists());
    app.slot.process_diagnostic = true;
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    app.finish_process_capture(&egui::Context::default(), Err("gap".into()), None);
    assert!(app.slot.recording_status.contains("Diagnosis failed: gap"));
    assert!(app.slot.recording_format.is_none());
    assert!(app.slot.conversion.is_none());
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.history.len(), history_count);
}

#[test]
fn aborted_capture_is_removed_without_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Track.wav");
    capture_wav(&path, 1, 2);
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let history_count = app.history.len();
    app.slot.process_aborted = true;
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    app.slot.recording_stopping = true;
    app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
    assert!(app.slot.recording_status.starts_with("Recording cancelled"));
    assert!(app.slot.recording_status.contains("the file was removed"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(!app.slot.process_aborted);
    assert!(app.slot.recording_format.is_none());
    assert!(app.slot.conversion.is_none());
    assert_eq!(app.history.len(), history_count);
}

#[test]
fn capture_aborted_just_before_the_end_is_kept_under_a_marked_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Track.wav");
    capture_wav(&path, 1, 2);
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let history_count = app.history.len();
    app.slot.process_aborted = true;
    app.slot.keep_cancelled = true;
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    app.slot.recording_stopping = true;
    app.finish_process_capture(&egui::Context::default(), capture(&path, 3), None);
    assert!(
        app.slot.recording_status.contains("kept for checking"),
        "{}",
        app.slot.recording_status
    );
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["Track (cancelled).wav".to_owned()]);
    assert!(!app.slot.process_aborted);
    assert!(!app.slot.keep_cancelled);
    assert_eq!(app.history.len(), history_count);
}

#[test]
fn interrupted_process_capture_converts_with_warning_without_completing_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Unverified-Web-player-recording.wav");
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for sample in 0..960 {
        writer
            .write_sample(if sample == 0 { 10i16 } else { 0 })
            .unwrap();
    }
    writer.finalize().unwrap();
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.tasks = vec![tracks::Track {
        id: "B123".into(),
        title: "Test track".into(),
    }];
    let history_count = app.history.len();
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    let ctx = egui::Context::default();
    let captured = process_loopback::checked_summary(process_capture::Captured {
        summary: process_capture::Summary {
            frames: 480,
            reason: process_capture::EndReason::Stopped,
            timeline: process_capture::Report {
                gaps: 1,
                gap_frames: 120,
                gap_span: Some((120, 240)),
                ..process_capture::Report::default()
            },
            timing: process_capture::CaptureTiming::default(),
            buffer_frames: None,
            mmcss: process_capture::Mmcss::NotTried,
        },
        wav: sealed_at(&path),
    })
    .unwrap();
    app.finish_process_capture(&ctx, Ok(captured), None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.slot.conversion.is_some() && std::time::Instant::now() < deadline {
        app.poll_recording(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.slot.conversion.is_none(), "conversion did not answer");
    // The tested FLAC contains the same samples; the WAV is discarded.
    assert!(!path.exists());
    assert!(path.with_extension("flac").exists());
    assert!(app.slot.recording_status.contains("Output:"));
    assert!(app.slot.recording_status.contains("1 gaps with 120"));
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.history.len(), history_count);
}

#[test]
fn automatic_capture_converts_and_queues_next_without_claiming_success() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Unverified - A.wav");
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for value in [10_i16, -10, 0, 0] {
        writer.write_sample(value).unwrap();
    }
    writer.finalize().unwrap();
    let first = tracks::Track {
        id: "A".into(),
        title: "A".into(),
    };
    let second = tracks::Track {
        id: "B".into(),
        title: "B".into(),
    };
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.tasks = vec![first.clone(), second.clone()];
    app.task_outputs.clear();
    app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
    let mut run = automatic_recording::Run::new(app.tasks.clone()).unwrap();
    let now = std::time::Instant::now();
    run.capture_started(now);
    assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
    assert!(run.playback_started(&first, now, 10.0));
    assert!(run.playback_ended(&first));
    app.slot.automatic_recording = Some(run);
    app.slot.recording_format = Some(output_folder::OutputFormat::Flac);
    let history_count = app.history.len();
    let result = process_loopback::checked_summary(process_capture::Captured {
        summary: process_capture::Summary {
            frames: 2,
            reason: process_capture::EndReason::Stopped,
            timeline: process_capture::Report::default(),
            timing: process_capture::CaptureTiming::default(),
            buffer_frames: None,
            mmcss: process_capture::Mmcss::NotTried,
        },
        wav: sealed_at(&path),
    });
    let ctx = egui::Context::default();
    app.finish_process_capture(&ctx, result, None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.slot.conversion.is_some() && std::time::Instant::now() < deadline {
        app.poll_recording(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.slot.conversion.is_none(), "conversion did not answer");
    assert!(path.with_extension("flac").exists());
    assert!(
        app.slot.recording_status.starts_with("Saved:"),
        "{}",
        app.slot.recording_status
    );
    // A is finished and wanders into history.
    assert_eq!(app.history.len(), history_count + 1);
    let entry = &app.history[0];
    assert_eq!(entry.title.as_deref(), Some("A"));
    assert_eq!(entry.path, path.with_extension("flac"));
    assert!(entry.note.is_none());
    let left: Vec<_> = app.tasks.iter().map(|track| track.id.as_str()).collect();
    assert_eq!(left, [second.id.as_str()]);
    assert!(
        !task_store::load_outputs(app.task_outputs_path.as_ref().unwrap())
            .unwrap()
            .contains_key(&first.id)
    );
    let run = app.slot.automatic_recording.as_ref().unwrap();
    assert_eq!(run.track().id, second.id);
    assert!(matches!(
        run.phase(),
        automatic_recording::Phase::WaitingForSilence { .. }
    ));
}

#[test]
fn automatic_queue_stops_when_output_status_cannot_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let first = tracks::Track {
        id: "A".into(),
        title: "A".into(),
    };
    let second = tracks::Track {
        id: "B".into(),
        title: "B".into(),
    };
    let mut run = automatic_recording::Run::new(vec![first.clone(), second]).unwrap();
    let now = std::time::Instant::now();
    run.capture_started(now);
    assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
    assert!(run.playback_started(&first, now, 10.0));
    assert!(run.playback_ended(&first));
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.task_outputs.clear();
    app.task_outputs_path = Some(dir.path().to_path_buf());
    app.slot.automatic_recording = Some(run);
    app.slot.conversion_warning = Some("Not checked".into());
    let output = dir.path().join("output.wav");
    std::fs::write(&output, b"saved output").unwrap();
    app.finish_recording(&Ok(process_loopback::RecordingSummary {
        info: process_loopback::RecordingInfo {
            path: output.clone(),
            sample_rate: 48_000,
            channels: 2,
        },
        frames: 2,
    }));
    assert!(app.slot.automatic_recording.is_none());
    assert!(app.task_outputs.is_empty());
    assert!(app.slot.recording_status.contains("could not be saved"));
    assert!(output.exists());
}

#[test]
fn automatic_queue_reports_pause_failure_after_conversion() {
    let dir = tempfile::tempdir().unwrap();
    let first = tracks::Track {
        id: "A".into(),
        title: "A".into(),
    };
    let second = tracks::Track {
        id: "B".into(),
        title: "B".into(),
    };
    let now = std::time::Instant::now();
    let mut run = automatic_recording::Run::new(vec![first.clone(), second]).unwrap();
    run.capture_started(now);
    assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
    assert!(run.playback_started(&first, now, 10.0));
    assert!(run.playback_ended(&first));
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.slot.automatic_recording = Some(run);
    app.task_outputs.clear();
    app.task_outputs_path = Some(dir.path().join("task-outputs.json"));
    app.slot.playback_state = Some(tracks::PlaybackState::Playing);
    app.slot.conversion_warning = Some("Not checked".into());
    app.finish_recording(&Ok(process_loopback::RecordingSummary {
        info: process_loopback::RecordingInfo {
            path: dir.path().join("A.flac"),
            sample_rate: 48_000,
            channels: 2,
        },
        frames: 480,
    }));
    assert!(app.slot.automatic_recording.is_none());
    assert!(app.track_status.contains("Web player is not available"));
    assert!(app.task_outputs.contains_key("A"));
}

#[test]
fn interrupted_wav_is_not_added_to_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Unverified-Web-player-recording.wav");
    capture_wav(&path, 1, 2);
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let history_count = app.history.len();
    app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
    let mut result = capture(&path, 3).unwrap();
    result.warning = Some("A gap".into());
    app.finish_process_capture(&egui::Context::default(), Ok(result), None);
    assert!(app.slot.recording_status.contains("Output:"));
    assert!(app.slot.recording_status.contains("A gap"));
    assert!(path.exists());
    assert_eq!(app.history.len(), history_count);
    assert!(app.slot.conversion_warning.is_none());
}

#[test]
fn silence_found_in_the_content_is_repeated_once_and_accepted_if_it_belongs_there() {
    let hole = |lead: u64, at: u64| process_capture::Gap {
        start: lead + at,
        frames: 960,
    };
    // Second recording: same location, another location.
    for (second_at, belongs) in [(30_000, true), (60_000, false)] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(dir.path());
        app.tasks = vec![track("A")];
        let record = |app: &mut AudioLibraryApp, lead: u64, at: u64| {
            let hole = hole(lead, at);
            let path = dir.path().join(format!("Run {lead}.wav"));
            std::fs::write(&path, tone_with_holes(lead as usize, &[hole])).unwrap();
            let mut result = capture(&path, lead + 96_000).unwrap();
            result.silences = vec![hole];
            app.slot.take = take::Take::default();
            app.slot.automatic_recording = Some(finished_run(&track("A")));
            app.slot.track_boundary = Some(observed(&track("A")));
            app.slot.recording_format = Some(output_folder::OutputFormat::Wav);
            app.finish_process_capture(&ctx, Ok(result), Some(CAPTURE_START));
            wait_for_output(app, &ctx);
            take_reports()
        };
        let reports = record(&mut app, 700, 30_000);
        assert!(
            reports.iter().any(|text| text.contains("at 0.625 s 20 ms")),
            "{reports:?}"
        );
        assert_eq!(
            app.gap_retries.get("A").unwrap().silences,
            [hole(0, 30_000)]
        );
        assert!(app
            .task_output_notes
            .get("A")
            .unwrap()
            .starts_with("The raw recording has 1 gap with 20 ms of silence in total"));
        assert_eq!(app.slot.take.end, take::End::Saved);

        let outcomes = |app: &AudioLibraryApp| -> Vec<gap_log::Outcome> {
            app.gap_log
                .newest_first()
                .map(|report| report.outcome.clone())
                .collect()
        };
        assert_eq!(outcomes(&app), [gap_log::Outcome::Repeating]);
        app.show_task_diagnostics = true;
        let texts = task_page_texts(&mut app);
        assert!(
            texts.iter().any(|text| text.contains(
                "at 0:00,625 (frame 30000 of the file) · 20 ms silence · detected in the content"
            )),
            "{texts:?}"
        );

        record(&mut app, 300, second_at);
        if !SILENCE_CAN_BELONG {
            // On macOS the same place proves nothing: the track is recorded once more.
            assert!(app.tasks.len() == 1 && app.slot.automatic_recording.is_some());
            assert_eq!(app.gap_retries.get("A").map(|first| first.takes), Some(2));
            continue;
        }
        assert_eq!(app.tasks.is_empty(), belongs, "spot {second_at}");
        let outcomes = outcomes(&app);
        if belongs {
            assert_eq!(outcomes, [gap_log::Outcome::PartOfTitle]);
        } else {
            // Uniform tone: The offset is not clear.
            assert_eq!(outcomes.len(), 2);
            assert!(outcomes
                .iter()
                .all(|outcome| matches!(outcome, gap_log::Outcome::Unrepaired(_))));
        }
        // Even with an empty task list, the report remains accessible.
        let texts = task_page_texts(&mut app);
        let expected = if belongs { "No error: " } else { "Not fixed: " };
        assert!(
            texts.iter().any(|text| text.starts_with(expected)),
            "{texts:?}"
        );
    }
}

#[test]
fn silence_after_the_reported_end_is_no_fault() {
    let dir = tempfile::tempdir().unwrap();
    let app = test_app(dir.path());
    let silence = process_capture::Gap {
        start: 1_000,
        frames: 480,
    };
    let report = |received_frame| recording_report::Report {
        end: Some(recording_report::Mark {
            position: 0.0,
            received_frame,
        }),
        ..Default::default()
    };
    let kept = |frame| app.unexpected_silences(vec![silence], None, &report(frame));
    assert_eq!(kept(Some(1_481)), (vec![silence], false));
    assert_eq!(kept(Some(1_480)), (Vec::new(), false));
    assert_eq!(kept(None), (vec![silence], false));
}

#[test]
fn silence_of_one_playback_block_belongs_to_the_track_only_on_macos() {
    let dir = tempfile::tempdir().unwrap();
    let app = test_app(dir.path());
    let block = process_capture::Gap {
        start: 1_000,
        frames: 280,
    };
    let longer = process_capture::Gap {
        start: 9_000,
        frames: 480,
    };
    let report = recording_report::Report::default();
    let (kept, belongs) = app.unexpected_silences(vec![block, longer], None, &report);
    if cfg!(target_os = "macos") {
        assert_eq!(kept, vec![longer]);
    } else {
        assert_eq!(kept, vec![block, longer]);
    }
    // The same-place rule did not apply.
    assert!(!belongs);
}

#[test]
fn only_gaps_behind_the_cut_off_silence_are_repaired() {
    let gap = |start, frames| process_capture::Gap { start, frames };
    let gaps = [gap(100, 480), gap(600, 480), gap(5_000, 480)];
    assert_eq!(in_music(&gaps, Some(1_000)), gaps[1..]);
    assert_eq!(in_music(&gaps, Some(1_080)), gaps[2..]);
    assert_eq!(in_music(&gaps, None), gaps);
}

#[test]
fn flac_worker_keeps_only_the_checked_flac_and_never_overwrites() {
    let directory = tempfile::tempdir().unwrap();
    let wav_path = directory.path().join("test.wav");
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let ctx = egui::Context::default();
    let wav = sealed_mono(&wav_path, &[1234]);
    let temp = wav.temp_path().to_path_buf();
    app.start_flac_conversion(&ctx, mono_summary(&wav), wav, None, None)
        .unwrap();
    let output = output_result(&mut app).unwrap();
    assert!(output.note.is_none());
    let output = output.summary;
    assert_eq!(output.info.path, wav_path.with_extension("flac"));
    assert!(history_store::Entry::from_summary(&output).is_ok());
    // After passing the examination, only the FLAC remains; the WAV was an intermediate
    // stage.
    assert!(!wav_path.exists());
    assert!(!temp.exists());
    let flac = std::fs::read(&output.info.path).unwrap();

    // A second run with the same target does not overwrite the FLAC; without a valid
    // FLAC, its recording is stored as WAV.
    let other = directory.path().join("other.wav");
    let wav = sealed_mono(&other, &[999]);
    let temp = wav.temp_path().to_path_buf();
    let second = std::fs::read(&temp).unwrap();
    let wav = process_capture::SealedWav::new(temp.clone(), wav_path.clone(), 1);
    app.start_flac_conversion(&ctx, mono_summary(&wav), wav, None, None)
        .unwrap();
    let error = output_result(&mut app).unwrap_err();
    assert!(error.contains("FLAC conversion failed"), "{error}");
    assert!(error.contains("WAV recording saved"), "{error}");
    assert_eq!(std::fs::read(&wav_path).unwrap(), second);
    assert_eq!(std::fs::read(&output.info.path).unwrap(), flac);
    assert!(!temp.exists());

    // A third run also does not overwrite the stored WAV; its recording is removed.
    let third = directory.path().join("third.wav");
    let wav = sealed_mono(&third, &[7]);
    let temp = wav.temp_path().to_path_buf();
    let wav = process_capture::SealedWav::new(temp.clone(), wav_path.clone(), 1);
    app.start_flac_conversion(&ctx, mono_summary(&wav), wav, None, None)
        .unwrap();
    let error = output_result(&mut app).unwrap_err();
    assert!(
        error.contains("WAV recording could not be saved"),
        "{error}"
    );
    assert_eq!(std::fs::read(&wav_path).unwrap(), second);
    assert!(!temp.exists());
}

#[test]
fn flac_worker_publishes_only_requested_frames() {
    let directory = tempfile::tempdir().unwrap();
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    let ctx = egui::Context::default();
    let samples = [11_i16, 22, 33, 44, 55];

    // Invalid area: no FLAC, the full WAV is stored.
    let invalid = directory.path().join("invalid.wav");
    let wav = sealed_mono(&invalid, &samples);
    let original = std::fs::read(wav.temp_path()).unwrap();
    app.start_flac_conversion(&ctx, mono_summary(&wav), wav, Some(4..6), None)
        .unwrap();
    let error = output_result(&mut app).unwrap_err();
    assert!(error.contains("FLAC conversion failed"), "{error}");
    assert!(error.contains("WAV recording saved"), "{error}");
    assert!(!invalid.with_extension("flac").exists());
    assert_eq!(std::fs::read(&invalid).unwrap(), original);

    let range = directory.path().join("range.wav");
    let wav = sealed_mono(&range, &samples);
    app.start_flac_conversion(&ctx, mono_summary(&wav), wav, Some(1..4), None)
        .unwrap();
    let output = output_result(&mut app).unwrap();
    assert_eq!(output.trimmed, Some(1));
    assert!(output.note.is_none());
    let output = output.summary;
    assert_eq!(output.frames, 3);
    let mut reader = claxon::FlacReader::open(&output.info.path).unwrap();
    let decoded: Vec<_> = reader.samples().map(Result::unwrap).collect();
    assert_eq!(decoded, [22, 33, 44]);
    assert!(!range.exists());
}
