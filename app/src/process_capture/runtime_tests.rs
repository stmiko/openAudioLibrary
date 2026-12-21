//! Runtime tests exclusively with own child processes of this test run. The silent tests
//! don't work. The sound test is `#[ignore]`: it plays very quiet test tones (−60 dBFS) on
//! the standard output for a few seconds.

#![allow(
    unsafe_code,
    reason = "Core Audio calls to list output devices in tests"
)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Test signals and measurements with value ranges fixed in the tests; helpers stay next to their use"
)]

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

/// Amplitude of the test tones (16 bits): approximately −60 dBFS.
const AMPLITUDE: f64 = 33.0;
const PRESENT_AT_LEAST: f64 = 16.0;
const ABSENT_AT_MOST: f64 = 2.0;

fn spawn_helper(hz: u32, grandchild_hz: Option<u32>, millis: u64) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "process_capture::runtime_tests::helper_process",
            "--exact",
            "--ignored",
        ])
        .env("PL_HELPER_HZ", hz.to_string())
        .env("PL_HELPER_MS", millis.to_string())
        .env_remove("PL_HELPER_CHILD_HZ")
        .env_remove("PL_HELPER_CHILD_MS")
        .env_remove("PL_HELPER_SILENT_RENDER")
        .env_remove("PL_HELPER_WAIT_FOR_STDIN")
        .env_remove("PL_HELPER_DEVICE_ID")
        .stdout(Stdio::null());
    if let Some(child) = grandchild_hz {
        command.env("PL_HELPER_CHILD_HZ", child.to_string());
    }
    command.spawn().expect("start helper process")
}

/// Ends the help process even if the test fails.
struct Owned(Child);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// No independent test: Role of the aid process.
#[test]
#[ignore = "only started by other tests as a helper process"]
fn helper_process() {
    let Ok(hz) = std::env::var("PL_HELPER_HZ") else {
        return;
    };
    let hz: u32 = hz.parse().unwrap();
    let millis: u64 = std::env::var("PL_HELPER_MS").unwrap().parse().unwrap();
    let _grandchild = std::env::var("PL_HELPER_CHILD_HZ").ok().map(|child| {
        let child_millis =
            std::env::var("PL_HELPER_CHILD_MS").map_or(millis, |value| value.parse().unwrap());
        Owned(spawn_helper(child.parse().unwrap(), None, child_millis))
    });
    if std::env::var_os("PL_HELPER_WAIT_FOR_STDIN").is_some() {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
    }
    if hz == 0 && std::env::var_os("PL_HELPER_SILENT_RENDER").is_none() {
        std::thread::sleep(Duration::from_millis(millis));
    } else {
        play(f64::from(hz), Duration::from_millis(millis));
    }
}

/// IDs of the active playback devices, plus the ID of the standard device.
fn render_devices() -> (Vec<String>, String) {
    // SAFETY: COM interfaces are local. Strings are copied and freed immediately.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let id_of = |device: &IMMDevice| {
            let raw = device.GetId().unwrap();
            let id = raw.to_string().unwrap();
            windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
            id
        };
        let default = id_of(&devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap());
        let list = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .unwrap();
        let mut result = Vec::new();
        for index in 0..list.GetCount().unwrap() {
            result.push(id_of(&list.Item(index).unwrap()));
        }
        (result, default)
    }
}

/// Plays a quiet sine over the standard output (only in the auxiliary process).
fn play(hz: f64, length: Duration) {
    // SAFETY: The WASAPI render loop writes only the requested number of bytes to each
    // buffer.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        // With PL_HELPER_DEVICE_ID on a specific device instead of the standard device.
        let device = match std::env::var("PL_HELPER_DEVICE_ID") {
            Ok(id) => devices
                .GetDevice(&windows::core::HSTRING::from(id))
                .unwrap(),
            Err(_) => devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap(),
        };
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 192_000,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000,
                0,
                &raw const format,
                None,
            )
            .unwrap();
        let render: IAudioRenderClient = client.GetService().unwrap();
        let size = client.GetBufferSize().unwrap();
        let mut position = 0u64;
        let started = Instant::now();
        client.Start().unwrap();
        while started.elapsed() < length {
            let free = size - client.GetCurrentPadding().unwrap();
            if free > 0 {
                let data = render.GetBuffer(free).unwrap();
                // Bytewise: WASAPI does not ensure alignment for the buffer.
                let out = std::slice::from_raw_parts_mut(data, free as usize * 4);
                for frame in out.as_chunks_mut::<4>().0 {
                    let v = (AMPLITUDE * (TAU * hz * position as f64 / 48_000.0).sin()).round();
                    let [low, high] = (v as i16).to_le_bytes();
                    *frame = [low, high, low, high];
                    position += 1;
                }
                render.ReleaseBuffer(free, 0).unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        client.Stop().unwrap();
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("audio-capture-rt-{name}-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    path
}

/// Linker channel; incidentally checks the WAV header.
fn read_left(path: &Path) -> Vec<f64> {
    let bytes = std::fs::read(path).unwrap();
    let length = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
    assert_eq!(bytes[..44], wav::header(length));
    assert_eq!(bytes.len(), 44 + length as usize);
    bytes[44..]
        .chunks(4)
        .map(|f| f64::from(i16::from_le_bytes([f[0], f[1]])))
        .collect()
}

/// Average amplitude at `hz` over blocks of 100 ms (maximum of blocks would be sensitive to
/// crackers, hence the median).
fn amplitude(signal: &[f64], hz: f64) -> f64 {
    let mut values: Vec<f64> = signal
        .as_chunks::<4800>()
        .0
        .iter()
        .map(|block| {
            let (mut s, mut c) = (0.0, 0.0);
            for (n, v) in block.iter().enumerate() {
                let (a, b) = (TAU * hz * n as f64 / 48_000.0).sin_cos();
                s += v * a;
                c += v * b;
            }
            2.0 * s.hypot(c) / block.len() as f64
        })
        .collect();
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

#[test]
fn invalid_and_foreign_targets_create_nothing() {
    let dir = temp_dir("targets");
    let path = dir.join("a.wav");
    for pid in [0, u32::MAX - 3] {
        let result = Recording::start(pid, &path).map(|_| ());
        assert!(
            matches!(result, Err(Error::InvalidTarget(p)) if p == pid),
            "{result:?}"
        );
    }
    // An ended own child process, whose handle is still open.
    let mut child = spawn_helper(0, None, 1);
    child.wait().unwrap();
    let result = Recording::start(child.id(), &path).map(|_| ());
    assert!(matches!(result, Err(Error::InvalidTarget(_))), "{result:?}");
    // The parenting process of this test does not belong to your own tree. He is only named
    // for rejection, never accepted.
    let parent = parent_pid();
    let result = Recording::start(parent, &path).map(|_| ());
    assert!(matches!(result, Err(Error::ForeignTarget(_))), "{result:?}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

fn parent_pid() -> u32 {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    // SAFETY: Snapshot with set structure size, then closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &raw mut entry);
        let mut found = None;
        while more.is_ok() {
            if entry.th32ProcessID == std::process::id() {
                found = Some(entry.th32ParentProcessID);
            }
            more = Process32NextW(snapshot, &raw mut entry);
        }
        windows::Win32::Foundation::CloseHandle(snapshot).unwrap();
        found.expect("own process")
    }
}

fn child_pid(parent: u32) -> u32 {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    // SAFETY: Snapshot with set structure size, then closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &raw mut entry);
        let mut found = None;
        while more.is_ok() {
            if entry.th32ParentProcessID == parent {
                found = Some(entry.th32ProcessID);
                break;
            }
            more = Process32NextW(snapshot, &raw mut entry);
        }
        windows::Win32::Foundation::CloseHandle(snapshot).unwrap();
        found.expect("own test child process")
    }
}

#[test]
fn silent_target_start_stop_writes_valid_wav() {
    let dir = temp_dir("stop");
    let path = dir.join("a.wav");
    let helper = Owned(spawn_helper(0, None, 20_000));
    let recording = Recording::start(helper.0.id(), &path).expect("Start");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!recording.is_finished());
    assert!(!path.exists(), "target only appears on completion");
    let summary = published(recording.stop().expect("stop"));
    println!("silent stop: {summary:?}");
    assert_eq!(summary.reason, EndReason::Stopped);
    let left = read_left(&path);
    assert_eq!(left.len() as u64, summary.frames);
    // In the first run, a silent goal was not digitally zero, but ±1 LSB (consequence:
    // dithering of format conversion). More than just a foreign signal.
    let peak = left.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    println!("silent target, peak: {peak}");
    assert!(peak <= 1.0, "silent target delivers a signal: {peak}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    let again = Recording::start(helper.0.id(), &path).map(|_| ());
    assert!(matches!(again, Err(Error::Io(_))), "{again:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dropped_process_recording_removes_its_part_file() {
    let dir = temp_dir("worker-drop");
    let path = dir.join("a.wav");
    let helper = Owned(spawn_helper(0, None, 20_000));
    let recording = crate::process_loopback::ProcessRecording::start(helper.0.id(), path.clone())
        .expect("Start");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match recording.try_event() {
            Ok(crate::process_loopback::Event::Started(_)) => break,
            Ok(crate::process_loopback::Event::Finished(result)) => {
                panic!("ended early: {result:?}")
            }
            Ok(_) | Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(error) => panic!("worker ended: {error:?}"),
        }
        assert!(Instant::now() < deadline, "recording does not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "partial file during the recording"
    );
    let dropped = Instant::now();
    drop(recording);
    println!("dropping took {:?}", dropped.elapsed());
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        0,
        "partial file after dropping"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn silent_render_helper(tone_hz: Option<u32>) -> Owned {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "process_capture::runtime_tests::helper_process",
            "--exact",
            "--ignored",
        ])
        .env("PL_HELPER_HZ", "0")
        .env(
            "PL_HELPER_MS",
            if tone_hz.is_some() { "4000" } else { "2000" },
        )
        .env("PL_HELPER_SILENT_RENDER", "1")
        .env("PL_HELPER_WAIT_FOR_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    if let Some(hz) = tone_hz {
        command.env("PL_HELPER_CHILD_HZ", hz.to_string());
        command.env("PL_HELPER_CHILD_MS", "8000");
    } else {
        command.env_remove("PL_HELPER_CHILD_HZ");
        command.env_remove("PL_HELPER_CHILD_MS");
    }
    let child = command.spawn().unwrap();
    Owned(child)
}

fn run_silent_render(helper: &mut Owned) {
    use std::io::Write;

    std::thread::sleep(Duration::from_millis(500));
    helper
        .0
        .stdin
        .take()
        .unwrap()
        .write_all(b"start\n")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = helper.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "render helper process hangs");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "render helper process failed: {status}");
}

#[test]
#[ignore = "Windows runtime test with a silent render stream"]
fn silent_render_start_reports_capture_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("silent-render.wav");
    let mut helper = silent_render_helper(None);
    let recording = Recording::start(helper.0.id(), &path).expect("recording start");
    run_silent_render(&mut helper);
    let summary = published(recording.stop().expect("recording stop"));
    let samples = read_left(&path);
    assert!(samples.iter().all(|sample| sample.abs() <= 1.0));
    println!("silent render start: {summary:?}");
}

#[test]
#[ignore = "Windows runtime test with a silent render stream and a short wait"]
fn silent_render_start_with_short_wait_reports_capture_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("silent-render-short-wait.wav");
    let mut helper = silent_render_helper(None);
    let pid = helper.0.id();
    let output = path.clone();
    let (ready, started) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let _com = wasapi::Com::start().unwrap();
        let target = target::open_own(pid).unwrap();
        let mut source = wasapi::LoopbackSource::open(target).unwrap();
        source.set_wait_timeout(5);
        let wav = WavFile::create(&output).unwrap();
        ready.send(()).unwrap();
        pump(&mut source, &AtomicBool::new(false), wav)
    });
    started
        .recv_timeout(Duration::from_secs(5))
        .expect("recording start");
    run_silent_render(&mut helper);
    let summary = published(worker.join().unwrap().expect("recording stop"));
    let samples = read_left(&path);
    assert!(samples.iter().all(|sample| sample.abs() <= 1.0));
    println!("silent render start, 5 ms wait: {summary:?}");
}

#[test]
#[ignore = "Windows runtime test with a very quiet test tone and a second render stream"]
fn render_start_while_tone_is_playing() {
    const HZ: u32 = 937;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("render-start-tone.wav");
    let mut helper = silent_render_helper(Some(HZ));
    std::thread::sleep(Duration::from_secs(1));
    let recording = Recording::start(helper.0.id(), &path).expect("recording start");
    let first_start = recording.start_time();
    let second_path = dir.path().join("render-start-tone-second.wav");
    let second = Recording::start(child_pid(helper.0.id()), &second_path)
        .expect("recording start of the child process playing the tone");
    let second_start = second.start_time();
    run_silent_render(&mut helper);
    let summary = published(recording.stop().expect("recording stop"));
    let second_summary = published(second.stop().expect("second recording stop"));
    let samples = read_left(&path);
    let second_samples = read_left(&second_path);
    let tone_amplitude = amplitude(&samples, f64::from(HZ));
    assert!(
        tone_amplitude >= PRESENT_AT_LEAST,
        "test tone missing: {tone_amplitude}"
    );
    let child_amplitude = amplitude(&second_samples, f64::from(HZ));
    assert!(
        child_amplitude >= PRESENT_AT_LEAST,
        "test tone missing in the child process recording: {child_amplitude}"
    );
    println!("render start with test tone: {summary:?}, amplitude {tone_amplitude:.2}");
    println!(
        "recording of only the child process playing the tone: {second_summary:?}; amplitude {child_amplitude:.2}, start offset {} ticks",
        second_start.abs_diff(first_start)
    );

    if summary.timeline.gaps == 1 {
        let (start, end) = summary.timeline.gap_span.unwrap();
        let start = usize::try_from(start).unwrap();
        let end = usize::try_from(end).unwrap();
        const WINDOW: usize = 960;
        if start >= WINDOW && end + 3 * WINDOW <= samples.len() {
            let omega = TAU * f64::from(HZ) / 48_000.0;
            let (mut ss, mut cc, mut sc, mut sy, mut cy) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for (index, value) in samples.iter().enumerate().take(start).skip(start - WINDOW) {
                let (s, c) = (omega * index as f64).sin_cos();
                ss += s * s;
                cc += c * c;
                sc += s * c;
                sy += s * value;
                cy += c * value;
            }
            let determinant = ss * cc - sc * sc;
            let sine = (sy * cc - cy * sc) / determinant;
            let cosine = (cy * ss - sy * sc) / determinant;
            let error = |shift: usize| {
                let squared: f64 = samples
                    .iter()
                    .enumerate()
                    .skip(end + 2 * WINDOW)
                    .take(WINDOW)
                    .map(|(index, value)| {
                        let (s, c) = (omega * (index - shift) as f64).sin_cos();
                        (value - (sine * s + cosine * c)).powi(2)
                    })
                    .sum();
                (squared / WINDOW as f64).sqrt()
            };
            println!(
                "tone phase 40 ms after gap [{start}, {end}): RMS with gap {:.2}, without gap {:.2}",
                error(0),
                error(end - start)
            );
            let second_offset =
                ((i128::from(first_start) - i128::from(second_start)) * 48_000 / 10_000_000) as i64;
            println!("relative frame offset of the second recording: {second_offset}");
            for block in 0..10 {
                let begin = end + block * WINDOW;
                let limit = (begin + WINDOW).min(samples.len());
                if begin >= limit {
                    break;
                }
                let rms = (samples[begin..limit]
                    .iter()
                    .map(|value| value * value)
                    .sum::<f64>()
                    / (limit - begin) as f64)
                    .sqrt();
                let second_begin = i64::try_from(begin).unwrap() + second_offset;
                let count = limit - begin;
                let second_rms = usize::try_from(second_begin)
                    .ok()
                    .and_then(|begin| second_samples.get(begin..begin + count))
                    .map(|block| {
                        (block.iter().map(|value| value * value).sum::<f64>() / block.len() as f64)
                            .sqrt()
                    });
                println!(
                    "RMS after gap, +{} ms: {rms:.2}, second recording {second_rms:?}",
                    block * 20
                );
            }
        }
    }
}

#[test]
fn target_exit_ends_recording() {
    let dir = temp_dir("exit");
    let path = dir.join("a.wav");
    let mut helper = Owned(spawn_helper(0, None, 1500));
    let recording = Recording::start(helper.0.id(), &path).expect("Start");
    helper.0.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !recording.is_finished() {
        assert!(Instant::now() < deadline, "end of the target not noticed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let summary = published(recording.stop().expect("completion"));
    println!("target end: {summary:?}");
    assert_eq!(summary.reason, EndReason::TargetExited);
    assert_eq!(read_left(&path).len() as u64, summary.frames);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "plays quiet test tones on the default output"]
fn only_the_selected_tree_is_captured() {
    let dir = temp_dir("tones");
    // A plays 1000 Hz and has a child with 600 Hz; B is independent of A.
    let a = Owned(spawn_helper(1000, Some(600), 5000));
    let b = Owned(spawn_helper(1700, None, 5000));
    std::thread::sleep(Duration::from_millis(800));
    let (path_a, path_b) = (dir.join("a.wav"), dir.join("b.wav"));
    let rec_a = Recording::start(a.0.id(), &path_a).expect("Start A");
    let rec_b = Recording::start(b.0.id(), &path_b).expect("Start B");
    std::thread::sleep(Duration::from_millis(2500));
    let sum_a = published(rec_a.stop().expect("stop A"));
    let sum_b = published(rec_b.stop().expect("stop B"));
    println!("A {sum_a:?}\nB {sum_b:?}");
    let mut results = Vec::new();
    for (name, path, expected) in [
        ("A", &path_a, [true, true, false]),
        ("B", &path_b, [false, false, true]),
    ] {
        let signal = read_left(path);
        for (hz, present) in [1000.0, 600.0, 1700.0].into_iter().zip(expected) {
            let value = amplitude(&signal, hz);
            println!("{name} {hz} Hz: amplitude {value:.2} (expected present: {present})");
            results.push(if present {
                value >= PRESENT_AT_LEAST
            } else {
                value <= ABSENT_AT_MOST
            });
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(results.iter().all(|&ok| ok), "{results:?}");
}

/// Measurement: Does the process recording record a process that does not play on the
/// standard device, but on a second active playback device? The device itself is selected
/// (first active device except the standard device). Without a second device, the test ends
/// with a hint.
#[test]
#[ignore = "plays quiet test tones on a second output device"]
fn tone_on_a_second_device_is_captured() {
    let (devices, default) = render_devices();
    for id in &devices {
        println!(
            "device {id}{}",
            if *id == default { " – default" } else { "" }
        );
    }
    let Some(second) = devices.iter().find(|id| **id != default).cloned() else {
        println!("No second active playback device; nothing to measure.");
        return;
    };
    println!("chosen: {second}");
    let dir = temp_dir("second-device");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "process_capture::runtime_tests::helper_process",
            "--exact",
            "--ignored",
        ])
        .env("PL_HELPER_HZ", "1000")
        .env("PL_HELPER_MS", "5000")
        .env("PL_HELPER_DEVICE_ID", &second)
        .env_remove("PL_HELPER_CHILD_HZ")
        .env_remove("PL_HELPER_SILENT_RENDER")
        .env_remove("PL_HELPER_WAIT_FOR_STDIN")
        .stdout(Stdio::null());
    let on_second = Owned(command.spawn().unwrap());
    // Cross-test on the standard instrument.
    let on_default = Owned(spawn_helper(1700, None, 5000));
    std::thread::sleep(Duration::from_millis(800));
    let (path_second, path_default) = (dir.join("second.wav"), dir.join("default.wav"));
    let rec_second = Recording::start(on_second.0.id(), &path_second).expect("start second device");
    let rec_default = Recording::start(on_default.0.id(), &path_default).expect("start default");
    std::thread::sleep(Duration::from_millis(2500));
    let sum_second = published(rec_second.stop().expect("stop second device"));
    let sum_default = published(rec_default.stop().expect("stop default"));
    println!(
        "second device {sum_second:?}
default {sum_default:?}"
    );
    let second_1000 = amplitude(&read_left(&path_second), 1000.0);
    let second_1700 = amplitude(&read_left(&path_second), 1700.0);
    let default_1700 = amplitude(&read_left(&path_default), 1700.0);
    println!(
        "recording second device: 1000 Hz {second_1000:.2}, 1700 Hz {second_1700:.2}; cross-check default 1700 Hz {default_1700:.2}"
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert!(default_1700 >= PRESENT_AT_LEAST, "cross-check without tone");
    assert!(
        second_1700 <= ABSENT_AT_MOST,
        "foreign tone in the recording"
    );
    assert!(
        second_1000 >= PRESENT_AT_LEAST,
        "tone of the second device missing"
    );
}

/// Length of the recording against the elapsed time (silent own goal).
#[test]
#[ignore = "runs for one minute"]
fn one_minute_duration_matches_clock() {
    let dir = temp_dir("long");
    let path = dir.join("a.wav");
    let helper = Owned(spawn_helper(0, None, 90_000));
    let recording = Recording::start(helper.0.id(), &path).expect("Start");
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(60));
    let elapsed = started.elapsed().as_secs_f64();
    let summary = published(recording.stop().expect("stop"));
    let seconds = summary.frames as f64 / 48_000.0;
    println!(
        "clock {elapsed:.3} s, WAV {seconds:.3} s, deviation {:+.1} ms",
        (seconds - elapsed) * 1000.0
    );
    assert_eq!(read_left(&path).len() as u64, summary.frames);
    std::fs::remove_dir_all(dir).unwrap();
    assert!((seconds - elapsed).abs() < 0.25);
}

/// The goal ends, his child continues: The recording ends with the goal.
#[test]
fn surviving_child_does_not_keep_recording_alive() {
    let dir = temp_dir("orphan");
    let path = dir.join("a.wav");
    // The auxiliary process starts a child and ends even after 1.5 s without ending it.
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "process_capture::runtime_tests::orphaning_helper",
            "--exact",
            "--ignored",
        ])
        .env("PL_ORPHAN", "1")
        .stdout(Stdio::null());
    let mut parent = Owned(command.spawn().unwrap());
    std::thread::sleep(Duration::from_millis(300));
    let recording = Recording::start(parent.0.id(), &path).expect("Start");
    parent.0.wait().unwrap();
    let ended = Instant::now();
    while !recording.is_finished() {
        assert!(ended.elapsed() < Duration::from_secs(2), "keeps running");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        recording.stop().unwrap().summary.reason,
        EndReason::TargetExited
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "only started by other tests as a helper process"]
fn orphaning_helper() {
    if std::env::var("PL_ORPHAN").is_ok() {
        // The silent child ends itself after 4 seconds.
        let child = spawn_helper(0, None, 4000);
        std::thread::sleep(Duration::from_millis(1500));
        drop(child);
    }
}

#[test]
fn many_start_stop_cycles_leave_only_finished_files() {
    let dir = temp_dir("cycles");
    let helper = Owned(spawn_helper(0, None, 120_000));
    for n in 0..40 {
        let path = dir.join(format!("{n}.wav"));
        let recording = Recording::start(helper.0.id(), &path).expect("Start");
        if n % 2 == 0 {
            std::thread::sleep(Duration::from_millis(30));
        }
        let summary = published(recording.stop().expect("stop"));
        assert_eq!(read_left(&path).len() as u64, summary.frames, "run {n}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 40);
    std::fs::remove_dir_all(dir).unwrap();
}

/// If `Recording` is discarded without `stop`, no file remains.
#[test]
fn dropping_a_recording_leaves_no_file() {
    let dir = temp_dir("drop");
    let path = dir.join("a.wav");
    let helper = Owned(spawn_helper(0, None, 20_000));
    let recording = Recording::start(helper.0.id(), &path).expect("Start");
    std::thread::sleep(Duration::from_millis(200));
    drop(recording);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Publishes a successful recording and delivers its key figures.
fn published(captured: Captured) -> Summary {
    captured.wav.publish().expect("publishing");
    captured.summary
}
