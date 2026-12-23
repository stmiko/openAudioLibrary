#![forbid(unsafe_code)]

use super::*;

// Without renderers, the texture changes of a test image are never adopted; egui
// requires that they be explicitly discarded.
fn discard_output(mut output: egui::FullOutput) {
    output.textures_delta.clear();
}

fn track(id: &str) -> tracks::Track {
    tracks::Track {
        id: id.into(),
        title: format!("Track {id}"),
    }
}

/// App whose task status is in `dir`.
fn test_app(dir: &std::path::Path) -> AudioLibraryApp {
    let mut app = AudioLibraryApp::new(Some(PathBuf::from("unused.png")));
    app.task_outputs.clear();
    app.task_outputs_path = Some(dir.join("task-outputs.json"));
    app.task_aborts.clear();
    app.task_aborts_path = Some(dir.join("task-aborts.json"));
    app
}

/// Run that just got the end of the track for `track`.
fn finished_run(track: &tracks::Track) -> automatic_recording::Run {
    let mut run = automatic_recording::Run::new(vec![track.clone()]).unwrap();
    let now = std::time::Instant::now();
    run.capture_started(now);
    assert!(run.start_playback(now + std::time::Duration::from_secs(2)));
    assert!(run.playback_started(track, now, 10.0));
    assert!(run.playback_ended(track));
    run
}

/// An image with lock check and query; `close` reports a click on the close cross.
/// Deliver the window commands and the texts.
fn close_frame(
    app: &mut AudioLibraryApp,
    ctx: &egui::Context,
    close: bool,
    events: Vec<egui::Event>,
) -> (Vec<egui::ViewportCommand>, Vec<String>) {
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    if close {
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
    }
    let output = ctx.run_ui(input, |ui| {
        let ctx = ui.ctx().clone();
        app.guard_close(&ctx);
        app.render_close_dialog(&ctx);
    });
    let texts = shown_texts(&output);
    let commands = output
        .viewport_output
        .values()
        .flat_map(|viewport| viewport.commands.clone())
        .collect();
    discard_output(output);
    (commands, texts)
}

fn closes(commands: &[egui::ViewportCommand]) -> bool {
    commands.contains(&egui::ViewportCommand::Close)
}

fn cancels_close(commands: &[egui::ViewportCommand]) -> bool {
    commands.contains(&egui::ViewportCommand::CancelClose)
}

/// Keeps a FLAC worker open as long as the transmitter is alive.
fn busy_conversion(
    app: &mut AudioLibraryApp,
) -> std::sync::mpsc::Sender<Result<OutputDone, String>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.slot.conversion = Some(receiver);
    sender
}

/// 16-bit stereo WAV as from the process recording: `lead` silent frames (values −1 ...
/// 1), then `signal` frames with signal.
fn capture_wav(path: &std::path::Path, lead: usize, signal: usize) -> Vec<i16> {
    let mut samples = Vec::new();
    for index in 0..lead {
        let quiet = [0_i16, 1, -1][index % 3];
        samples.extend([quiet, 0]);
    }
    for index in 0..signal {
        let value = 1000 + i16::try_from(index).unwrap();
        samples.extend([value, -value]);
    }
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut bytes = process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
    bytes.extend_from_slice(&data);
    std::fs::write(path, bytes).unwrap();
    samples
}

/// Samples of the `data` chunk; chunks behind it (tags) do not count.
fn wav_samples(path: &std::path::Path) -> Vec<i16> {
    hound::WavReader::open(path)
        .unwrap()
        .samples::<i16>()
        .collect::<Result<_, _>>()
        .unwrap()
}

const CAPTURE_START: u64 = 10_000_000;

/// Observation of a fully played track for recording starting with [`CAPTURE_START`].
fn observed(track: &tracks::Track) -> TrackBoundaryObservation {
    TrackBoundaryObservation {
        track: track.clone(),
        start: 0.01,
        end: Some(10.0),
        duration: 10.0,
        interrupted: false,
        interruption_reason: None,
        interruption_trigger: None,
        capture_started: Some(CAPTURE_START),
        start_received_frame: Some(48_000),
        end_received_frame: Some(528_000),
        // 625 or 1250 × 100 ns after the start of recording: Frame 3 or 6.
        media_origin: Some(MediaOrigin {
            earliest: CAPTURE_START + 625,
            latest: CAPTURE_START + 1250,
            samples: 4,
        }),
    }
}

/// Drops the WAV under `path` as a sealed, unreleased recording with target name `path`.
fn sealed_at(path: &std::path::Path) -> process_capture::SealedWav {
    let mut name = path.file_name().unwrap().to_os_string();
    name.push(".0-0.part");
    let temp = path.with_file_name(name);
    std::fs::rename(path, &temp).unwrap();
    let frames = u64::from(hound::WavReader::open(&temp).unwrap().duration());
    process_capture::SealedWav::new(temp, path.to_path_buf(), frames)
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Same shape as the result of the real recording"
)]
fn capture(path: &std::path::Path, frames: u64) -> Result<process_loopback::CaptureResult, String> {
    let wav = sealed_at(path);
    Ok(process_loopback::CaptureResult {
        summary: process_loopback::RecordingSummary {
            info: process_loopback::RecordingInfo {
                path: wav.temp_path().to_path_buf(),
                sample_rate: 48_000,
                channels: 2,
            },
            frames,
        },
        wav,
        warning: None,
        gaps_end: None,
        gaps: 0,
        gap_frames: 0,
        gap_list: Some(Vec::new()),
        silences: Vec::new(),
    })
}

/// Ask the output worker until he is finished.
fn wait_for_output(app: &mut AudioLibraryApp, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.slot.conversion.is_some() && std::time::Instant::now() < deadline {
        app.poll_recording(ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(app.slot.conversion.is_none());
}

/// Contents of the recording logs of this test thread; emptys the folder.
fn take_reports() -> Vec<String> {
    let folder = output_folder::app_data_dir()
        .unwrap()
        .join(recording_report::FOLDER);
    let mut texts: Vec<String> = std::fs::read_dir(&folder)
        .map(|entries| {
            entries
                .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
                .collect()
        })
        .unwrap_or_default();
    texts.sort();
    let _ = std::fs::remove_dir_all(&folder);
    texts
}

/// Texts of the task page.
fn task_page_texts(app: &mut AudioLibraryApp) -> Vec<String> {
    let ctx = egui::Context::default();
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
}

/// Control 1000 with forward and quiet on `holes`.
fn tone_with_holes(lead: usize, holes: &[process_capture::Gap]) -> Vec<u8> {
    let mut samples = vec![0_i16; lead * 2];
    samples.extend(std::iter::repeat_n(1000_i16, 96_000 * 2));
    for hole in holes {
        let at = hole.start as usize * 2;
        samples[at..at + hole.frames as usize * 2].fill(0);
    }
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut bytes = process_capture::wav::header(u32::try_from(data.len()).unwrap()).to_vec();
    bytes.extend(data);
    bytes
}

fn shown_texts(output: &egui::FullOutput) -> Vec<String> {
    fn collect(shape: &egui::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, texts);
                }
            }
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut texts);
    }
    texts
}

fn log_entry(level: app_log::Level, area: app_log::Area, text: &str) -> app_log::Entry {
    app_log::Entry {
        utc_ms: 1_798_720_496_789,
        level,
        area,
        text: text.into(),
    }
}

const LOG_CENTER: egui::Pos2 = egui::pos2(450.0, 250.0);

fn wheel_down() -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Draws an image of the log at input time `time` (seconds).
fn log_frame(
    ctx: &egui::Context,
    book: &mut app_log::Logbook,
    time: f64,
    mut events: Vec<egui::Event>,
) {
    events.insert(0, egui::Event::PointerMoved(LOG_CENTER));
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 400.0),
        )),
        time: Some(time),
        predicted_dt: 1.0 / 60.0,
        events,
        ..Default::default()
    };
    discard_output(ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| AudioLibraryApp::render_log(ui, book));
    }));
}

/// Draws the log for a while from `from`; in the second image, the mouse wheel rotates
/// over the list when `wheel` is set.
fn scroll_log(ctx: &egui::Context, book: &mut app_log::Logbook, from: f64, wheel: bool) {
    for frame in 0..40_u32 {
        let events = if wheel && frame == 1 {
            vec![wheel_down()]
        } else {
            Vec::new()
        };
        log_frame(ctx, book, from + f64::from(frame) / 60.0, events);
    }
}

fn log_context() -> egui::Context {
    let ctx = egui::Context::default();
    AudioLibraryApp::configure_style(&ctx);
    ctx
}

fn long_logbook() -> app_log::Logbook {
    let mut book = app_log::Logbook::new();
    for index in 0..200 {
        book.push(log_entry(
            app_log::Level::Info,
            app_log::Area::App,
            &format!("Message {index}"),
        ));
    }
    book
}

/// Mono WAV with `samples` under a temporary name, Target `destination`.
fn sealed_mono(destination: &std::path::Path, samples: &[i16]) -> process_capture::SealedWav {
    let mut writer = hound::WavWriter::create(
        destination,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    sealed_at(destination)
}

fn mono_summary(wav: &process_capture::SealedWav) -> process_loopback::RecordingSummary {
    process_loopback::RecordingSummary {
        info: process_loopback::RecordingInfo {
            path: wav.temp_path().to_path_buf(),
            sample_rate: 48_000,
            channels: 1,
        },
        frames: wav.frames(),
    }
}

/// Wait for the output worker’s result.
fn output_result(app: &mut AudioLibraryApp) -> Result<OutputDone, String> {
    app.slot
        .conversion
        .take()
        .unwrap()
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap()
}

mod automatic_run;
mod capture;
mod closing;
mod history;
mod log_window;
mod music;
mod recording_view;
mod settings_and_language;
mod tasks;
