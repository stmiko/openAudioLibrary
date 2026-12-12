//! Measures whether saving tags disturbs a running recording.
//!
//! A child process plays a tone through the app's player and the app's own
//! process capture records exactly that process, as for the web player. In
//! one round nothing else happens, in the other the tag editor saves a large
//! FLAC file over and over for the whole recording. Both recordings must be
//! free of gaps and dropouts.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Test arithmetic on sample values and counts"
)]

use std::{
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use crate::playback::{Player, State};

/// Length of the tone in seconds.
const SECONDS: u32 = 20;
const RATE: u32 = 48_000;
/// Amplitude of the tone in the file and the player's volume.
const AMPLITUDE: f64 = 0.5;
const VOLUME: f32 = 0.01;

/// Plays the tone named in `OAL_TONE_FILE` twice; started by the measurement.
/// The first pass starts the render stream and the capture, the second one
/// is the one measured (the same way as the player's own runtime test).
#[test]
#[ignore = "wird nur von anderen Tests als Hilfsprozess gestartet"]
fn helper_tone() {
    let Some(file) = std::env::var_os("OAL_TONE_FILE") else {
        return;
    };
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let player = Player::start(Path::new(&file), VOLUME, || {});
    for pass in 0..2 {
        if pass == 1 {
            std::thread::sleep(Duration::from_millis(300));
            player.play();
            std::thread::sleep(Duration::from_millis(50));
        }
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(u64::from(SECONDS) + 10) {
            if matches!(player.status().state, State::Ended | State::Failed(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    println!("STATUS {:?}", player.status());
    // The capture ends with this process; let it collect the last packets.
    std::thread::sleep(Duration::from_millis(500));
}

fn write_tone(path: &Path) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    let omega = std::f64::consts::TAU * 440.0 / f64::from(RATE);
    for index in 0..SECONDS * RATE {
        let value = (AMPLITUDE * (omega * f64::from(index)).sin() * 32767.0).round() as i16;
        writer.write_sample(value).unwrap();
        writer.write_sample(value).unwrap();
    }
    writer.finalize().unwrap();
}

/// What one recording showed.
#[derive(Debug)]
#[expect(dead_code, reason = "All fields are printed as the measurement record")]
struct Round {
    saves: u32,
    /// Gaps inside the measured pass.
    gaps_in_pass: usize,
    /// All gaps of the recording as (WAV frame, frames).
    all_gaps: Vec<(u64, u64)>,
    discontinuities: u32,
    longest_read_ms: f64,
    sounding: usize,
    longest_quiet: usize,
}

fn record(tone: &Path, big: Option<&Path>, out: &Path) -> Round {
    let mut helper = Command::new(std::env::current_exe().unwrap())
        .args([
            "tag_editor::recording_tests::helper_tone",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env("OAL_TONE_FILE", tone)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let recording = crate::process_capture::Recording::start(helper.id(), out).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let saves = Arc::new(AtomicU32::new(0));
    let background = big.map(|big| {
        let (big, stop, saves) = (big.to_owned(), stop.clone(), saves.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let loaded = super::load(&big).unwrap();
                let mut edited = loaded.fields.clone();
                let count = saves.load(Ordering::Relaxed);
                edited.title = Some(format!("Speichertest {count}"));
                super::save(&loaded, &edited).unwrap();
                saves.fetch_add(1, Ordering::Relaxed);
            }
        })
    });
    helper.stdin.take().unwrap().write_all(b"los\n").unwrap();
    let output = helper.wait_with_output().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    stop.store(true, Ordering::Relaxed);
    if let Some(background) = background {
        background.join().unwrap();
    }
    let captured = recording.stop().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("STATUS") && stdout.contains("Ended"),
        "{stdout}"
    );

    let left: Vec<f64> = hound::WavReader::open(captured.wav.temp_path())
        .unwrap()
        .samples::<i16>()
        .step_by(2)
        .map(|value| f64::from(value.unwrap()) / 32768.0)
        .collect();
    let expected = AMPLITUDE * f64::from(VOLUME);
    let loud = |value: &f64| value.abs() > expected / 3.0;
    let last = left.iter().rposition(loud).unwrap_or(0);
    // The measured pass starts after the longest quiet stretch before it;
    // 100 ms of quiet separates the passes.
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
    // Near a zero crossing a 440 Hz sine stays below a third of its peak
    // for about 12 samples; anything much longer is a dropout.
    let mut longest_quiet = 0;
    let mut quiet = 0;
    for value in left.get(first..=last).unwrap_or_default() {
        if loud(value) {
            quiet = 0;
        } else {
            quiet += 1;
            longest_quiet = longest_quiet.max(quiet);
        }
    }
    let summary = &captured.summary;
    let all_gaps: Vec<(u64, u64)> = summary
        .timeline
        .gap_list
        .iter()
        .flatten()
        .map(|gap| (gap.start, gap.frames))
        .collect();
    let (from, to) = (first as u64, last as u64);
    let round = Round {
        saves: saves.load(Ordering::Relaxed),
        gaps_in_pass: all_gaps
            .iter()
            .filter(|(at, frames)| *at <= to && at + frames >= from)
            .count(),
        all_gaps,
        discontinuities: summary.timeline.discontinuities,
        longest_read_ms: summary.timing.longest_read as f64 / 10_000.0,
        sounding: last + 1 - first,
        longest_quiet,
    };
    captured.wav.discard().unwrap();
    round
}

/// Records the tone twice: once alone and once while the tag editor saves
/// a large FLAC file again and again.
#[test]
#[ignore = "Windows-Laufzeittest: spielt einen Ton sehr leise (etwa -46 dBFS) über den Standardausgang, braucht ffmpeg"]
fn saving_tags_does_not_disturb_a_recording() {
    let dir = tempfile::tempdir().unwrap();
    let tone = dir.path().join("ton.wav");
    write_tone(&tone);
    // Five minutes of noise, about the size of a long song in FLAC.
    let big = dir.path().join("gross.flac");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=d=300:a=0.3:r=44100",
            "-ac",
            "2",
        ])
        .arg(&big)
        .status()
        .expect("ffmpeg muss installiert sein");
    assert!(status.success());
    println!(
        "Große Datei: {:.1} MB",
        std::fs::metadata(&big).unwrap().len() as f64 / 1_000_000.0
    );

    let alone = record(&tone, None, &dir.path().join("allein.wav"));
    println!("Ohne Speichern: {alone:?}");
    let saving = record(&tone, Some(&big), &dir.path().join("speichern.wav"));
    println!("Mit Speichern:  {saving:?}");

    // The span above a third of the peak, counted the same way in the file:
    // a sine starting at zero is quiet for a few samples at both ends.
    let omega = std::f64::consts::TAU * 440.0 / f64::from(RATE);
    let source: Vec<bool> = (0..SECONDS * RATE)
        .map(|index| (omega * f64::from(index)).sin().abs() > 1.0 / 3.0)
        .collect();
    let frames = source.iter().rposition(|&loud| loud).unwrap()
        - source.iter().position(|&loud| loud).unwrap()
        + 1;
    println!("Quelle: {frames} Frames über der Schwelle");
    assert!(saving.saves >= 3, "zu wenige Speichervorgänge: {saving:?}");
    for round in [&alone, &saving] {
        assert_eq!(round.gaps_in_pass, 0, "{round:?}");
        assert_eq!(round.discontinuities, 0, "{round:?}");
        assert!(round.longest_quiet < 48, "Aussetzer: {round:?}");
        assert!(round.sounding.abs_diff(frames) <= 2, "Länge: {round:?}");
        // From 70 ms the capture thread would count as late (LATE_WAIT).
        assert!(round.longest_read_ms < 70.0, "{round:?}");
    }
}
