//! Playback of a single audio file for the tag editor.
//!
//! A thread of its own decodes the file and feeds the default render
//! device. The page sends commands and reads [`Status`]; nothing here
//! touches the recording, which captures only the web view's process tree.
//!
//! On Windows MP3 and M4A are decoded by Media Foundation and the output is WASAPI; on macOS
//! `AudioToolbox` decodes them and the default output audio unit plays. Both outputs offer the
//! same interface, so the player itself is the same on both systems.

#![deny(unsafe_code)]

#[cfg(target_os = "macos")]
#[path = "../macos/playback_decoder.rs"]
mod audio_toolbox;
mod decode;
#[cfg(target_os = "windows")]
#[allow(unsafe_code, reason = "Media Foundation calls")]
mod media_foundation;
#[cfg(target_os = "windows")]
#[allow(unsafe_code, reason = "COM and WASAPI calls")]
mod output;
#[cfg(target_os = "macos")]
#[path = "../macos/playback_output.rs"]
mod output;

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex, PoisonError,
    },
    thread::JoinHandle,
};

use std::{
    sync::mpsc::{RecvTimeoutError, TryRecvError},
    time::Duration,
};

use crate::app_log::{self, Area};
use crate::trf;

/// What the player is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// File and device are being opened.
    Opening,
    Playing,
    Paused,
    /// The end of the file was played; play starts again from the start.
    Ended,
    /// Opening or playing failed; the text says why.
    Failed(String),
}

/// Snapshot for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// Frames played since the start of the file.
    pub position: u64,
    /// Length in frames, `None` while unknown.
    pub frames: Option<u64>,
    /// Sample rate in Hz, 0 while opening.
    pub rate: u32,
}

impl Status {
    /// Position in seconds.
    pub fn seconds(&self) -> f64 {
        to_seconds(self.position, self.rate)
    }

    /// Length in seconds, `None` while unknown.
    pub fn length(&self) -> Option<f64> {
        self.frames.map(|frames| to_seconds(frames, self.rate))
    }

    /// Frame at `seconds`, for seeking.
    pub fn frame_at(&self, seconds: f64) -> u64 {
        crate::numeric::saturating_u64(seconds.max(0.0) * f64::from(self.rate))
    }
}

fn to_seconds(frames: u64, rate: u32) -> f64 {
    if rate == 0 {
        0.0
    } else {
        crate::numeric::f64_from_u64(frames) / f64::from(rate)
    }
}

enum Command {
    Play,
    Pause,
    Seek(u64),
    /// Linear gain, 0 to 1.
    Volume(f32),
    Quit,
}

/// Player for one file. Dropping it stops playback and waits for the thread,
/// so the file is closed afterwards.
pub struct Player {
    path: PathBuf,
    commands: Sender<Command>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Player {
    /// Opens `path` on a new thread and starts playing at `volume` (0 to 1).
    /// `repaint` is called when the state changes on its own (opened, ended,
    /// failed).
    pub fn start(path: &Path, volume: f32, repaint: impl Fn() + Send + 'static) -> Self {
        let status = Arc::new(Mutex::new(Status {
            state: State::Opening,
            position: 0,
            frames: None,
            rate: 0,
        }));
        let (commands, receiver) = channel();
        // Queued before the thread starts so playback begins once opened.
        let _ = commands.send(Command::Volume(volume));
        let _ = commands.send(Command::Play);
        let shared = status.clone();
        let file = path.to_owned();
        let thread = std::thread::Builder::new()
            .name("Playback".into())
            .spawn(move || run(&file, &receiver, &shared, &repaint));
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                let text = || {
                    trf!(
                        "Wiedergabe nicht gestartet: {error}",
                        "Playback not started: {error}"
                    )
                };
                app_log::info(
                    Area::Output,
                    format!("Tag editor: {}", crate::i18n::in_english(text)),
                );
                lock(&status).state = State::Failed(text());
                None
            }
        };
        Self {
            path: path.to_owned(),
            commands,
            status,
            thread,
        }
    }

    /// File being played.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Current state and position.
    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    /// Resumes, or starts again from the beginning after the end.
    pub fn play(&self) {
        let _ = self.commands.send(Command::Play);
    }

    pub fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    /// Continues at `frame`; playing or paused stays as it is.
    pub fn seek(&self, frame: u64) {
        let _ = self.commands.send(Command::Seek(frame));
    }

    /// Sets the linear gain, clamped to 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        let _ = self.commands.send(Command::Volume(volume.clamp(0.0, 1.0)));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                app_log::info(Area::Output, "Tag editor: playback thread crashed");
            }
        }
    }
}

fn lock(status: &Mutex<Status>) -> std::sync::MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How often the thread looks at the buffer while playing; the buffer holds
/// 200 ms, as in the render helper of the capture runtime tests.
const FILL_INTERVAL: Duration = Duration::from_millis(10);

/// How long a paused thread waits for a command before looking again.
const IDLE_WAIT: Duration = Duration::from_millis(100);

fn run(path: &Path, commands: &Receiver<Command>, status: &Mutex<Status>, repaint: &dyn Fn()) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Err(error) = play(path, commands, status, repaint) {
        let text = || {
            trf!(
                "{name} lässt sich nicht abspielen: {error}",
                "{name} cannot be played: {error}"
            )
        };
        app_log::info(
            Area::Output,
            format!("Tag editor: {}", crate::i18n::in_english(text)),
        );
        lock(status).state = State::Failed(text());
        repaint();
    }
}

/// Samples taken from the decoder but not yet queued.
struct Pending {
    samples: Vec<f32>,
    offset: usize,
    ended: bool,
}

impl Pending {
    fn clear(&mut self) {
        self.samples.clear();
        self.offset = 0;
        self.ended = false;
    }
}

/// Fills the output buffer from the decoder; returns the frames queued.
fn fill(
    decoder: &mut dyn decode::Decoder,
    output: &mut output::Output,
    pending: &mut Pending,
    scratch: &mut Vec<f32>,
    volume: f32,
) -> io::Result<u64> {
    let width = usize::from(decoder.channels());
    let wanted = output.free()? as usize * width;
    scratch.clear();
    while scratch.len() < wanted {
        if pending.offset >= pending.samples.len() {
            if pending.ended {
                break;
            }
            decoder.read(&mut pending.samples)?;
            pending.offset = 0;
            if pending.samples.is_empty() {
                pending.ended = true;
                break;
            }
        }
        let available = pending.samples.get(pending.offset..).unwrap_or_default();
        let take = available.len().min(wanted - scratch.len());
        scratch.extend(available.iter().take(take).map(|value| value * volume));
        pending.offset += take;
    }
    Ok(u64::from(output.write(scratch)?))
}

#[expect(
    clippy::too_many_lines,
    reason = "One loop over commands and buffer; split up, the state would have to be passed around"
)]
fn play(
    path: &Path,
    commands: &Receiver<Command>,
    status: &Mutex<Status>,
    repaint: &dyn Fn(),
) -> io::Result<()> {
    let _runtime = output::Runtime::start()?;
    let mut decoder = decode::open(path)?;
    let mut output = output::Output::open(decoder.rate(), decoder.channels())?;
    app_log::debug(
        Area::Output,
        format!(
            "Tag editor: playback opened, {} Hz, {} channels, length {:?} frames",
            decoder.rate(),
            decoder.channels(),
            decoder.frames()
        ),
    );
    {
        let mut status = lock(status);
        status.rate = decoder.rate();
        status.frames = decoder.frames();
        status.state = State::Paused;
    }
    repaint();
    let mut pending = Pending {
        samples: Vec::new(),
        offset: 0,
        ended: false,
    };
    let mut scratch = Vec::new();
    let mut volume = 1.0f32;
    // Frame the queue started at and frames queued since then.
    let mut base = 0u64;
    let mut queued = 0u64;
    let mut state = State::Paused;
    loop {
        let command = if state == State::Playing {
            match commands.try_recv() {
                Ok(command) => Some(command),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        } else {
            match commands.recv_timeout(IDLE_WAIT) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        };
        let mut jump = None;
        match command {
            None => {}
            Some(Command::Quit) => {
                output.stop()?;
                return Ok(());
            }
            Some(Command::Volume(value)) => volume = value,
            Some(Command::Pause) => {
                if state == State::Playing {
                    output.stop()?;
                    state = State::Paused;
                }
            }
            Some(Command::Play) => {
                if state == State::Ended {
                    jump = Some(0);
                }
                if state != State::Playing {
                    queued += fill(
                        decoder.as_mut(),
                        &mut output,
                        &mut pending,
                        &mut scratch,
                        volume,
                    )?;
                    output.start()?;
                    state = State::Playing;
                }
            }
            Some(Command::Seek(frame)) => jump = Some(frame),
        }
        if let Some(frame) = jump {
            let frame = decoder.frames().map_or(frame, |length| frame.min(length));
            output.stop()?;
            output.reset()?;
            decoder.seek(frame)?;
            pending.clear();
            base = frame;
            queued = 0;
            if state == State::Ended {
                state = State::Paused;
            }
            if state == State::Playing {
                queued += fill(
                    decoder.as_mut(),
                    &mut output,
                    &mut pending,
                    &mut scratch,
                    volume,
                )?;
                output.start()?;
            }
            app_log::debug(Area::Output, format!("Tag editor: jump to frame {frame}"));
        }
        if state == State::Playing {
            queued += fill(
                decoder.as_mut(),
                &mut output,
                &mut pending,
                &mut scratch,
                volume,
            )?;
            let played = output.played()?.min(queued);
            if pending.ended && played >= queued {
                output.stop()?;
                state = State::Ended;
                app_log::debug(Area::Output, "Tag editor: end of the file played");
                repaint();
            }
            let mut shared = lock(status);
            shared.position = base + played;
            shared.state = state.clone();
            drop(shared);
            std::thread::sleep(FILL_INTERVAL);
        } else {
            let mut shared = lock(status);
            if state == State::Paused && jump.is_some() {
                shared.position = base;
            }
            shared.state = state.clone();
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    reason = "Test signals and measurements with value ranges fixed in the tests"
)]
mod tests {
    use super::*;

    #[test]
    fn status_converts_between_frames_and_seconds() {
        let status = Status {
            state: State::Paused,
            position: 72_000,
            frames: Some(96_000),
            rate: 48_000,
        };
        assert!((status.seconds() - 1.5).abs() < 1e-9);
        assert_eq!(status.length(), Some(2.0));
        assert_eq!(status.frame_at(0.5), 24_000);
        assert_eq!(status.frame_at(-3.0), 0);
        let opening = Status {
            state: State::Opening,
            position: 0,
            frames: None,
            rate: 0,
        };
        assert_eq!(opening.seconds(), 0.0);
        assert_eq!(opening.length(), None);
        assert_eq!(opening.frame_at(10.0), 0);
    }

    /// Gain for the audible tests: the fixtures then peak near -60 dBFS,
    /// like the test tones of the capture runtime tests.
    const QUIET: f32 = 0.01;

    /// Not a test of its own: plays `OAL_PLAYER_FILE` once a line arrives on
    /// stdin and prints the final status.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "only started by other tests as a helper process"]
    fn helper_player() {
        let Some(file) = std::env::var_os("OAL_PLAYER_FILE") else {
            return;
        };
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        super::media_foundation::start_for_tests();
        let player = Player::start(Path::new(&file), QUIET, || {});
        // Twice: the first pass starts the render stream, the second one
        // runs on the same stream after "play" at the end.
        for pass in 0..2 {
            if pass == 1 {
                std::thread::sleep(Duration::from_millis(300));
                player.play();
                std::thread::sleep(Duration::from_millis(50));
            }
            let started = std::time::Instant::now();
            while started.elapsed() < Duration::from_secs(10) {
                let status = player.status();
                if matches!(status.state, State::Ended | State::Failed(_)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        println!("STATUS {:?}", player.status());
        // The capture ends with this process; give it time to collect the
        // last packets first.
        std::thread::sleep(Duration::from_millis(500));
    }

    /// Plays every fixture through the player in a child process and
    /// records exactly that process with the app's own process capture. The
    /// recording must hold the 440 Hz tone at the file's level × gain and
    /// for the file's length.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Windows runtime test: plays the test files very quietly (about -60 dBFS) on the default output"]
    fn player_output_matches_the_file() {
        use std::io::Write;
        use std::process::{Command as Process, Stdio};

        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tag_editor");
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "sine.wav",
            "sine.flac",
            "sine.mp3",
            "sine.m4a",
            "sine.ogg",
            "sine.opus",
        ] {
            let mut helper = Process::new(std::env::current_exe().unwrap())
                .args([
                    "playback::tests::helper_player",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                ])
                .env("OAL_PLAYER_FILE", fixtures.join(name))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let wav = dir.path().join(format!("{name}.wav"));
            let recording = crate::process_capture::Recording::start(helper.id(), &wav)
                .expect("recording start");
            helper.stdin.take().unwrap().write_all(b"go\n").unwrap();
            let output = helper.wait_with_output().unwrap();
            // Let the last buffer reach the capture.
            std::thread::sleep(Duration::from_millis(300));
            let captured = recording.stop().expect("recording stop");
            captured.wav.publish().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let status = stdout
                .lines()
                .find(|line| line.starts_with("STATUS"))
                .unwrap_or("");
            assert!(status.contains("Ended"), "{name}: {stdout}");

            let left: Vec<f64> = hound::WavReader::open(&wav)
                .unwrap()
                .samples::<i16>()
                .step_by(2)
                .map(|value| f64::from(value.unwrap()) / 32768.0)
                .collect();
            // Span from the first to the last sample above a third of the
            // expected amplitude.
            let expected = 0.088 * f64::from(QUIET);
            let loud = |value: &f64| value.abs() > expected / 3.0;
            // The second pass starts after the longest quiet stretch.
            let last = left.iter().rposition(loud).unwrap_or(0);
            let mut first = last;
            let mut quiet = 0;
            for index in (0..last).rev() {
                if loud(&left[index]) {
                    first = index;
                    quiet = 0;
                } else {
                    quiet += 1;
                    // 100 ms of quiet separates the passes; a sine at 440 Hz
                    // is never quiet for that long.
                    if quiet > 4800 {
                        break;
                    }
                }
            }
            let sounding = last + 1 - first;
            let middle = &left[(first + 6000).min(left.len())..];
            let middle = &middle[..12_000.min(middle.len())];
            let omega = std::f64::consts::TAU * 440.0 / 48_000.0;
            let length =
                ((middle.len() as f64 * 440.0 / 48_000.0).floor() * 48_000.0 / 440.0) as usize;
            let (mut sine, mut cosine) = (0.0, 0.0);
            for (index, value) in middle.iter().take(length).enumerate() {
                let (s, c) = (omega * index as f64).sin_cos();
                sine += value * s;
                cosine += value * c;
            }
            let amplitude = 2.0 * (sine * sine + cosine * cosine).sqrt() / length.max(1) as f64;
            println!(
                "{name}: {sounding} frames with signal, amplitude {amplitude:.6} (expected about {expected:.6}), {status}"
            );
            assert!(
                (amplitude / expected - 1.0).abs() < 0.1,
                "{name}: {amplitude}"
            );
            // The source WAV has 23 989 frames above the same threshold;
            // every format came out with 23 988 when measured on 12-12-2026.
            assert!(sounding.abs_diff(23_989) <= 8, "{name}: {sounding}");
        }
    }

    /// Plays a sweep twice through the player in a child process, records
    /// that process and finds where the second pass starts and ends in the
    /// file. The sweep never repeats, so every position is unambiguous.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Windows runtime test: plays a very quiet sweep on the default output"]
    fn player_plays_every_frame_of_the_file() {
        use std::io::Write;
        use std::process::{Command as Process, Stdio};

        const FRAMES: usize = 24_000;
        let dir = tempfile::tempdir().unwrap();
        let sweep = dir.path().join("sweep.wav");
        let source: Vec<f64> = (0..FRAMES)
            .map(|index| {
                let t = index as f64 / 48_000.0;
                // 300 Hz rising to 3000 Hz over 0.5 s.
                0.088 * (std::f64::consts::TAU * (300.0 * t + 2700.0 * t * t)).sin()
            })
            .collect();
        let mut writer = hound::WavWriter::create(
            &sweep,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for value in &source {
            let sample = (value * 32767.0).round() as i16;
            writer.write_sample(sample).unwrap();
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();

        let mut helper = Process::new(std::env::current_exe().unwrap())
            .args([
                "playback::tests::helper_player",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env("OAL_PLAYER_FILE", &sweep)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let wav = dir.path().join("captured.wav");
        let recording =
            crate::process_capture::Recording::start(helper.id(), &wav).expect("recording start");
        helper.stdin.take().unwrap().write_all(b"go\n").unwrap();
        let output = helper.wait_with_output().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let captured = recording.stop().expect("recording stop");
        captured.wav.publish().unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("Ended"));

        let gain = f64::from(QUIET);
        let left: Vec<f64> = hound::WavReader::open(&wav)
            .unwrap()
            .samples::<i16>()
            .step_by(2)
            .map(|value| f64::from(value.unwrap()) / 32768.0 / gain)
            .collect();
        let loud = |value: &f64| value.abs() > 0.03;
        let last = left.iter().rposition(loud).unwrap();
        let mut first = last;
        let mut quiet = 0;
        for index in (0..last).rev() {
            if loud(&left[index]) {
                first = index;
                quiet = 0;
            } else {
                quiet += 1;
                if quiet > 4800 {
                    break;
                }
            }
        }
        let best = |piece: &[f64]| {
            (0..=FRAMES - piece.len())
                .map(|offset| {
                    let error: f64 = piece
                        .iter()
                        .zip(&source[offset..])
                        .map(|(a, b)| (a - b).powi(2))
                        .sum();
                    (offset, error / piece.len() as f64)
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap()
        };
        // 0.1 s pieces of the recording, located in the file.
        let piece = 4800;
        let head = best(&left[first..first + piece]);
        let tail = best(&left[last + 1 - piece..=last]);
        let source_first = source.iter().position(loud).unwrap();
        let source_last = source.iter().rposition(loud).unwrap();
        println!(
            "Second pass: start = file from {} (loud from {source_first}), end = file up to {} (loud up to {source_last}); error {:.2e}/{:.2e}",
            head.0,
            tail.0 + piece - 1,
            head.1,
            tail.1
        );
        assert!(
            head.1 < 1e-5 && tail.1 < 1e-5,
            "recording does not match the file"
        );
        assert!(
            head.0.abs_diff(source_first) <= 1,
            "start missing: {}",
            head.0
        );
        assert!(
            (tail.0 + piece - 1).abs_diff(source_last) <= 1,
            "end missing: {}",
            tail.0 + piece - 1
        );
    }

    /// Waits up to 10 s until `player` reports one of `states`; returns the status then.
    #[cfg(target_os = "macos")]
    fn wait_for(player: &Player, done: impl Fn(&State) -> bool) -> Status {
        let started = std::time::Instant::now();
        loop {
            let status = player.status();
            if done(&status.state) || started.elapsed() > Duration::from_secs(10) {
                return status;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The macOS tap records only the app's own `WebKit` processes, not a test process, so on
    /// macOS the player is checked by its own account: every fixture plays to the end in real
    /// time, and the position then stands at the decoded length.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "macOS runtime test: plays the test files very quietly (about -60 dBFS) on the default output"]
    fn player_plays_every_file_to_the_end_in_real_time() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tag_editor");
        for name in [
            "sine.wav",
            "sine.flac",
            "sine.mp3",
            "sine.m4a",
            "sine.ogg",
            "sine.opus",
        ] {
            let player = Player::start(&fixtures.join(name), QUIET, || {});
            let playing = wait_for(&player, |state| {
                matches!(state, State::Playing | State::Failed(_))
            });
            assert_eq!(playing.state, State::Playing, "{name}");
            let started = std::time::Instant::now();
            let status = wait_for(&player, |state| {
                matches!(state, State::Ended | State::Failed(_))
            });
            let elapsed = started.elapsed().as_secs_f64();
            println!(
                "{name}: {status:?}, {elapsed:.3} s for {:.3} s of audio",
                status.seconds()
            );
            assert_eq!(status.state, State::Ended, "{name}");
            // The fixtures are 0.5 s long; lossy formats add up to two encoder frames.
            assert!(
                status.position.abs_diff(24_000) <= 2 * 2048,
                "{name}: {status:?}"
            );
            // Not faster than real time, and not much slower than the device's latency allows.
            assert!(elapsed >= status.seconds() - 0.05, "{name}: {elapsed}");
            assert!(elapsed <= status.seconds() + 0.5, "{name}: {elapsed}");
        }
    }

    /// Pause holds the position, play continues from there, and after the end play starts
    /// again from the beginning, as on Windows.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "macOS runtime test: plays a test file very quietly (about -60 dBFS) on the default output"]
    fn pause_holds_the_position_and_play_continues() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tag_editor/sine.wav");
        let player = Player::start(&file, QUIET, || {});
        assert_eq!(
            wait_for(&player, |state| matches!(
                state,
                State::Playing | State::Failed(_)
            ))
            .state,
            State::Playing
        );
        std::thread::sleep(Duration::from_millis(200));
        player.pause();
        let paused = wait_for(&player, |state| *state == State::Paused);
        assert_eq!(paused.state, State::Paused);
        std::thread::sleep(Duration::from_millis(300));
        let still = player.status();
        println!("paused at {} frames", still.position);
        assert_eq!(still.position, paused.position);
        assert!(still.position > 0 && still.position < 24_000, "{still:?}");
        let resumed = std::time::Instant::now();
        player.play();
        let ended = wait_for(&player, |state| *state == State::Ended);
        let rest = resumed.elapsed().as_secs_f64();
        let expected = to_seconds(24_000 - still.position, 48_000);
        println!("rest {rest:.3} s, expected about {expected:.3} s");
        assert_eq!(ended.position, 24_000);
        assert!(rest >= expected - 0.05 && rest <= expected + 0.5, "{rest}");
        // Play after the end starts again from the start.
        player.play();
        let again = wait_for(&player, |state| *state == State::Playing);
        assert_eq!(again.state, State::Playing);
        assert!(player.status().position < 12_000);
        // Seeking while playing continues at the new frame.
        let before = player.status().position;
        let seeking = std::time::Instant::now();
        player.seek(20_000);
        while player.status().position < 20_000 && seeking.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let after = player.status().position;
        println!(
            "seek from {before} to {after} frames took {:.3} s",
            seeking.elapsed().as_secs_f64()
        );
        assert!((20_000..24_000).contains(&after), "{after}");
        assert_eq!(
            wait_for(&player, |state| *state == State::Ended).position,
            24_000
        );
    }

    #[test]
    fn a_missing_file_ends_in_failed() {
        let dir = tempfile::tempdir().unwrap();
        let player = Player::start(&dir.path().join("missing.flac"), 1.0, || {});
        let started = std::time::Instant::now();
        loop {
            match player.status().state {
                State::Failed(message) => {
                    assert!(message.contains("missing.flac"), "{message}");
                    break;
                }
                State::Opening => {}
                other => panic!("unexpected: {other:?}"),
            }
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
