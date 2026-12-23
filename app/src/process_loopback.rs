//! Record the web player process tree on a worker thread and verify the result before
//! further processing.
//!
//! A recording that fails the check (target process finished, no audio data, only silence,
//! unreadable file) is removed and reported as an error. A passed recording remains under
//! its temporary name until publication.

#![cfg_attr(
    target_os = "windows",
    allow(unsafe_code, reason = "WebView2 COM call for the browser process ID")
)]

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

use crate::app_log;
use crate::dropouts;
use crate::process_capture::{Captured, EndReason, Gap, Level, Mmcss, SealedWav, Summary};
use crate::process_capture::{Recording, CHANNELS, LATE_WAIT, SAMPLE_RATE};
use crate::{tr, trf};
use wry::WebView;
#[cfg(target_os = "windows")]
use wry::WebViewExtWindows;

/// Process ID of the `WebView2` browser process of this web view.
///
/// # Errors
///
/// `WebView2` reports an error or ID 0.
#[cfg(target_os = "windows")]
pub fn browser_process_id(webview: &WebView) -> Result<u32, String> {
    let mut pid = 0;
    // SAFETY: The web view holds the COM interface for the duration of the call; `pid` is a
    // valid output value on the stack.
    unsafe { webview.webview().BrowserProcessId(&raw mut pid) }.map_err(|error| {
        trf!(
            "WebView2-Prozess konnte nicht ermittelt werden: {error}",
            "WebView2 process could not be determined: {error}"
        )
    })?;
    if pid == 0 {
        return Err(tr!(
            "WebView2 lieferte keine gültige Prozess-ID",
            "WebView2 delivered no valid process ID"
        )
        .into());
    }
    Ok(pid)
}

/// Process whose audio is recorded on macOS: the app itself. `WKWebView` plays through `WebKit`
/// helper processes that macOS assigns to the app as their responsible process; the capture
/// taps exactly those (see `process_capture`).
///
/// # Errors
///
/// None on macOS; the signature matches the Windows build.
#[cfg(target_os = "macos")]
pub fn browser_process_id(_webview: &WebView) -> Result<u32, String> {
    Ok(std::process::id())
}

/// Format and location of a recording.
#[derive(Debug, Clone)]
pub struct RecordingInfo {
    /// Recording file: the temporary file before publication, then the published output.
    pub path: PathBuf,
    /// sampling rate in Hz.
    pub sample_rate: u32,
    /// Number of channels.
    pub channels: u16,
}

/// Result of a recording or output.
#[derive(Debug)]
pub struct RecordingSummary {
    /// Format and location.
    pub info: RecordingInfo,
    /// length in frames.
    pub frames: u64,
}

/// Tested, not yet published recording.
#[derive(Debug)]
pub struct CaptureResult {
    /// Key figures; `info.path` is the temporary file.
    pub summary: RecordingSummary,
    /// The sealed file; it is removed without publication.
    pub wav: SealedWav,
    /// Description of supplemented gaps or reported disturbances.
    pub warning: Option<String>,
    /// End (exclusive, WAV frame) of the last completed gap if the interruption consists
    /// only of gaps. With discontinuities, the location is not known and the value is
    /// missing.
    pub gaps_end: Option<u64>,
    /// Number of completed gaps.
    pub gaps: u32,
    /// Frames inserted for the gaps.
    pub gap_frames: u64,
    /// All supplemented gaps individually (WAV frames of the raw recording). Missing if
    /// there are more than are detained individually or if discontinuities have been
    /// reported whose situation is not known.
    pub gap_list: Option<Vec<Gap>>,
    /// Abrupt silence in the content (WAV frames of the raw recording), which is not already
    /// captured as a gap individually.
    pub silences: Vec<Gap>,
}

/// Abrupt silence in the recording without the spots where the process recording itself has
/// filled a gap.
fn unreported_silences(path: &Path, summary: &Summary) -> std::io::Result<Vec<Gap>> {
    let mut silences = dropouts::find(path)?;
    // If not all gaps are individually known, the whole range between the first and the last
    // is considered to be reported.
    let unlisted = summary.timeline.gap_span.filter(|_| {
        summary.timeline.gap_list.iter().flatten().count() < summary.timeline.gaps as usize
    });
    if let Some((from, to)) = unlisted {
        silences.retain(|silence| silence.start >= to || silence.start + silence.frames <= from);
    }
    silences.retain(|silence| {
        !summary.timeline.gap_list.iter().flatten().any(|gap| {
            gap.start < silence.start + silence.frames && silence.start < gap.start + gap.frames
        })
    });
    Ok(silences)
}

/// See [`CaptureResult::gap_list`].
fn complete_gap_list(summary: &Summary) -> Option<Vec<Gap>> {
    let gaps: Vec<Gap> = summary
        .timeline
        .gap_list
        .iter()
        .flatten()
        .copied()
        .collect();
    (summary.timeline.discontinuities == 0
        && u32::try_from(gaps.len()) == Ok(summary.timeline.gaps))
    .then_some(gaps)
}

/// Removes a rejected recording, logs the reason built by `message` with the result in
/// English and gives it in the current language.
pub(crate) fn rejected<T: Into<String>>(message: impl Fn() -> T, wav: SealedWav) -> String {
    let path = wav.temp_path().to_path_buf();
    let removed = wav.discard();
    let text = || {
        let message = message().into();
        match &removed {
            Ok(()) => trf!(
                "{message}; die Datei wurde entfernt",
                "{message}; the file was removed"
            ),
            Err(error) => trf!(
                "{message}; die Teildatei {} konnte nicht entfernt werden: {error}",
                "{message}; the partial file {} could not be removed: {error}",
                path.display()
            ),
        }
    };
    app_log::info(app_log::Area::Recording, crate::i18n::in_english(text));
    text()
}

fn milliseconds(ticks: u64) -> String {
    format!("{}.{:03}", ticks / 10_000, ticks % 10_000 / 10)
}

/// Conditions under which the recording ran: buffer size and MMCSS registration of the
/// recording thread.
fn conditions(summary: &Summary) -> String {
    let buffer = summary.buffer_frames.map_or_else(
        || tr!("Puffergröße nicht bekannt", "buffer size unknown").to_owned(),
        |frames| {
            trf!(
                "Puffer {frames} Frames ({} ms)",
                "buffer {frames} frames ({} ms)",
                u64::from(frames) * 1000 / u64::from(SAMPLE_RATE)
            )
        },
    );
    let mmcss = match summary.mmcss {
        Mmcss::NotTried => tr!("MMCSS nicht versucht", "MMCSS not tried").to_owned(),
        Mmcss::Registered { task_index } => {
            trf!(
                "MMCSS „Pro Audio“ angemeldet (Aufgabe {task_index})",
                "MMCSS “Pro Audio” registered (task {task_index})"
            )
        }
        Mmcss::Failed { code } => {
            trf!(
                "MMCSS „Pro Audio“ abgelehnt (HRESULT 0x{code:08X})",
                "MMCSS “Pro Audio” refused (HRESULT 0x{code:08X})"
            )
        }
    };
    trf!(
        "Aufnahmebedingungen: {buffer}, {mmcss}",
        "Recording conditions: {buffer}, {mmcss}"
    )
}

/// Where the time was picked up and how far packet timestamps were adjusted. It is in the
/// log for every recording, even without a gap, so that good and disturbed recordings can be
/// compared.
fn timing_line(summary: &Summary) -> String {
    let timing = &summary.timing;
    format!(
        "Capture timing: longest packet read {} ms (waiting at most {} ms, reading packets at most {} ms), {} waits over {} ms, longest time between reads {} ms, longest write {} ms; {} packet timestamps adjusted, at most {} frames earlier and {} frames later",
        milliseconds(timing.longest_read),
        milliseconds(timing.longest_wait),
        milliseconds(timing.longest_packet_read),
        timing.late_waits,
        LATE_WAIT / 10_000,
        milliseconds(timing.longest_between_reads),
        milliseconds(timing.longest_write),
        summary.timeline.adjusted_packets,
        summary.timeline.earliest_adjustment,
        summary.timeline.latest_adjustment,
    )
}

/// Location and length of individually recorded gaps as well as the waiting time before the
/// relevant pick-ups.
fn gap_details(summary: &Summary) -> String {
    let rate = u64::from(SAMPLE_RATE);
    let gaps: Vec<String> = summary
        .timeline
        .gap_list
        .iter()
        .flatten()
        .map(|gap| {
            trf!(
                "bei {}.{:03} s {} ms",
                "at {}.{:03} s {} ms",
                gap.start / rate,
                gap.start % rate * 1000 / rate,
                gap.frames * 1000 / rate
            )
        })
        .collect();
    if gaps.is_empty() {
        return String::new();
    }
    let waits: Vec<String> = summary
        .timing
        .gap_waits
        .iter()
        .flatten()
        .map(|wait| format!("{} ms", milliseconds(*wait)))
        .collect();
    let waits = if waits.is_empty() {
        String::new()
    } else {
        trf!(
            "; Warten vor diesen Abholungen: {}",
            "; waiting before these reads: {}",
            waits.join(", ")
        )
    };
    trf!(
        "; einzelne Lücken: {}{waits}",
        "; single gaps: {}{waits}",
        gaps.join(", ")
    )
}

fn interruption(summary: &Summary) -> Option<String> {
    if summary.timeline.gaps == 0 && summary.timeline.discontinuities == 0 {
        return None;
    }
    let gap_span = match summary.timeline.gap_span {
        Some((start, end)) => {
            trf!(
                ", Lücken zwischen WAV-Frame {start} und {end} (Ende exklusiv)",
                ", gaps between WAV frame {start} and {end} (end exclusive)"
            )
        }
        None => String::new(),
    };
    let gap_packets = summary.timeline.first_gap.map_or_else(String::new, |gap| {
        trf!(
            ", erste Lücke: Paket davor {} Frames, Silent {}, Spitzenwert {}; Paket danach {} Frames, Silent {}, Spitzenwert {}", ", first gap: packet before {} frames, silent {}, peak {}; packet after {} frames, silent {}, peak {}",
            gap.before.frames,
            gap.before.silent,
            gap.before.peak,
            gap.after.frames,
            gap.after.silent,
            gap.after.peak
        )
    });
    let gap_timing = summary.timing.gap_read.map_or_else(String::new, |read| {
        let previous = summary
            .timing
            .gap_previous_write
            .map_or_else(|| tr!("nicht verfügbar", "not available").to_owned(), |value| {
                format!("{} ms", milliseconds(value))
            });
        let between = summary
            .timing
            .gap_between_reads
            .map_or_else(|| tr!("nicht verfügbar", "not available").to_owned(), |value| {
                format!("{} ms", milliseconds(value))
            });
        let stages = match (summary.timing.gap_wait, summary.timing.gap_packet_read) {
            (Some(wait), Some(packets)) => trf!(
                ", Warten auf Ereignis maximal {} ms, anschließendes Paketlesen maximal {} ms", ", waiting for event at most {} ms, following packet read at most {} ms",
                milliseconds(wait),
                milliseconds(packets)
            ),
            _ => String::new(),
        };
        trf!(
            ", bei Lücken längste Paketabholung {} ms, Zeit seit voriger Abholung maximal {between} und vorangehendes Schreiben in Verarbeitungsreihenfolge maximal {previous}{stages}", ", at gaps longest packet read {} ms, time since previous read at most {between} and preceding write in processing order at most {previous}{stages}",
            milliseconds(read)
        )
    });
    Some(trf!(
        "Die Prozessaufnahme enthält eine Unterbrechung ({} Frames, {} Lücken mit {} eingefügten Frames, {} Discontinuities{}{}{}; {} Paketzeitstempel angepasst, maximal {} Frames früher und {} Frames später; längste Paketabholung {} ms, längste Zeit zwischen Abholungen {} ms, längstes Schreiben {} ms{}; {})", "The process recording contains an interruption ({} frames, {} gaps with {} inserted frames, {} discontinuities{}{}{}; {} packet timestamps adjusted, at most {} frames earlier and {} frames later; longest packet read {} ms, longest time between reads {} ms, longest write {} ms{}; {})",
        summary.frames,
        summary.timeline.gaps,
        summary.timeline.gap_frames,
        summary.timeline.discontinuities,
        gap_span,
        gap_packets,
        gap_timing,
        summary.timeline.adjusted_packets,
        summary.timeline.earliest_adjustment,
        summary.timeline.latest_adjustment,
        milliseconds(summary.timing.longest_read),
        milliseconds(summary.timing.longest_between_reads),
        milliseconds(summary.timing.longest_write),
        gap_details(summary),
        conditions(summary),
    ))
}

/// Read back the sealed file: format and length must match the recording. `Ok(true)` if a
/// sample is outside ±1.
fn verify_wav(path: &Path, frames: u64) -> Result<bool, hound::Error> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    if spec.sample_rate != SAMPLE_RATE
        || spec.channels != CHANNELS
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
        || u64::from(wav.duration()) != frames
    {
        return Err(hound::Error::FormatError(
            "unexpected PCM format or frame count",
        ));
    }
    let last = wav
        .duration()
        .checked_sub(1)
        .ok_or(hound::Error::FormatError("empty PCM data"))?;
    wav.seek(last)?;
    let mut samples = wav.samples::<i16>();
    for _ in 0..spec.channels {
        samples
            .next()
            .ok_or(hound::Error::FormatError("missing final PCM frame"))??;
    }
    wav.seek(0)?;
    for sample in wav.samples::<i16>() {
        if i32::from(sample?).abs() > 1 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Checks a completed recording. Only one readable recording with signal ended by stopping
/// exists; each other is removed.
///
/// # Errors
///
/// Report with the reason for the refusal and the result of the removal.
pub fn checked_summary(captured: Captured) -> Result<CaptureResult, String> {
    let Captured { summary, wav } = captured;
    app_log::info(
        app_log::Area::Recording,
        crate::i18n::in_english(|| conditions(&summary)),
    );
    app_log::info(app_log::Area::Recording, timing_line(&summary));
    if summary.reason != EndReason::Stopped {
        return Err(rejected(
            || {
                tr!(
                    "Der Webplayer-Prozess wurde beendet; die Aufnahme ist unvollständig",
                    "The web player process ended; the recording is incomplete"
                )
            },
            wav,
        ));
    }
    if summary.frames == 0 {
        return Err(rejected(
            || {
                tr!(
                    "Die Prozessaufnahme enthält keine Audiodaten",
                    "The process recording contains no audio data"
                )
            },
            wav,
        ));
    }
    match verify_wav(wav.temp_path(), summary.frames) {
        Ok(true) => {}
        Ok(false) => {
            return Err(rejected(
                || {
                    tr!(
                        "Die Prozessaufnahme enthält nur Stille oder Quantisierungsrauschen",
                        "The process recording contains only silence or quantisation noise"
                    )
                },
                wav,
            ))
        }
        Err(error) => {
            return Err(rejected(
                || {
                    trf!(
                        "WAV-Datei konnte nicht bestätigt werden: {error}",
                        "WAV file could not be confirmed: {error}"
                    )
                },
                wav,
            ))
        }
    }
    let silences = match unreported_silences(wav.temp_path(), &summary) {
        Ok(silences) => silences,
        Err(error) => {
            return Err(rejected(
                || {
                    trf!(
                        "Inhalt der Aufnahme konnte nicht geprüft werden: {error}",
                        "Recording content could not be checked: {error}"
                    )
                },
                wav,
            ))
        }
    };
    Ok(CaptureResult {
        summary: RecordingSummary {
            info: RecordingInfo {
                path: wav.temp_path().to_path_buf(),
                sample_rate: SAMPLE_RATE,
                channels: CHANNELS,
            },
            frames: summary.frames,
        },
        warning: interruption(&summary),
        gaps_end: (summary.timeline.discontinuities == 0)
            .then_some(summary.timeline.gap_span.map(|(_, end)| end))
            .flatten(),
        gaps: summary.timeline.gaps,
        gap_frames: summary.timeline.gap_frames,
        gap_list: complete_gap_list(&summary),
        silences,
        wav,
    })
}

/// Like [`checked_summary`]; an error of recording is reported as text. Your partial file
/// has already removed the recording.
pub(crate) fn checked_recording(
    result: Result<Captured, crate::process_capture::Error>,
) -> Result<CaptureResult, String> {
    match result {
        Ok(captured) => checked_summary(captured),
        Err(error) => Err(error.to_string()),
    }
}

/// Reporting the recording worker to the surface.
#[derive(Debug)]
pub enum Event {
    /// The recording is running; timestamp of the first packet (100 ns, QPC).
    Started(u64),
    /// During the recording, a gap was filled with silence.
    Gap(Gap),
    /// signal level of the last written blocks of 50 ms each.
    Levels(Vec<Level>),
    /// The recording is finished and checked.
    Finished(Box<Result<CaptureResult, String>>),
}

/// Recording of the web player process tree in its own thread.
pub struct ProcessRecording {
    stop: Sender<()>,
    events: Receiver<Event>,
    worker: Option<thread::JoinHandle<()>>,
}

/// As long as `Drop` waits at most for the worker.
const DROP_WAIT: Duration = Duration::from_secs(3);

impl ProcessRecording {
    /// Takes your own process tree from `pid` to `destination`. Belonging to your own
    /// process tree does not prove that the `WebView` profile is exclusive, nor that a track
    /// is complete.
    ///
    /// # Errors
    ///
    /// The working thread cannot be started. All later errors come as [`Event::Finished`].
    pub fn start(pid: u32, destination: PathBuf) -> std::io::Result<Self> {
        let (stop, stop_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("webview-process-recording".into())
            .spawn(move || {
                let recording = match Recording::start(pid, &destination) {
                    Ok(recording) => recording,
                    Err(error) => {
                        if event_tx
                            .send(Event::Finished(Box::new(Err(error.to_string()))))
                            .is_err()
                        {
                            app_log::info(
                                app_log::Area::Recording,
                                format!("Process capture: start error not delivered: {error}"),
                            );
                        }
                        return;
                    }
                };
                if event_tx
                    .send(Event::Started(recording.start_time()))
                    .is_err()
                {
                    // No one waits anymore; `Drop` discards the recording.
                    drop(recording);
                    return;
                }
                loop {
                    for gap in recording.take_gaps() {
                        if event_tx.send(Event::Gap(gap)).is_err() {
                            break;
                        }
                    }
                    let levels = recording.take_levels();
                    if !levels.is_empty() && event_tx.send(Event::Levels(levels)).is_err() {
                        break;
                    }
                    if recording.is_finished() {
                        break;
                    }
                    match stop_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                let result = checked_recording(recording.stop());
                if event_tx.send(Event::Finished(Box::new(result))).is_err() {
                    // With the result, the file is also omitted (`SealedWav`).
                    app_log::info(
                        app_log::Area::Recording,
                        "Process capture: result not delivered, recording discarded",
                    );
                }
            })?;
        Ok(Self {
            stop,
            events,
            worker: Some(worker),
        })
    }

    /// Requests the end of recording; the result comes as [`Event::Finished`].
    ///
    /// # Errors
    ///
    /// The worker is already finished.
    pub fn request_stop(&self) -> Result<(), String> {
        self.stop.send(()).map_err(|_| {
            tr!(
                "Prozessaufnahmearbeiter ist bereits beendet",
                "Process recording worker has already ended"
            )
            .into()
        })
    }

    /// Next message from the worker, without waiting.
    ///
    /// # Errors
    ///
    /// There is no report or the worker is finished.
    pub fn try_event(&self) -> Result<Event, TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for ProcessRecording {
    /// Finish the worker; his result is no longer picked up, therefore the file is
    /// discarded. A maximum of [`DROP_WAIT`] is waited for the partial file to be removed
    /// when the app is terminated.
    fn drop(&mut self) {
        // If the worker is already finished, there is nothing more to stop.
        if self.stop.send(()).is_err() {
            app_log::debug(
                app_log::Area::Recording,
                "Process capture already ended when dropped",
            );
        }
        let Some(worker) = self.worker.take() else {
            return;
        };
        let deadline = Instant::now() + DROP_WAIT;
        while !worker.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if !worker.is_finished() {
            app_log::warn(
                app_log::Area::Recording,
                "Process capture did not end in time when dropped; a part file (.part) may remain",
            );
            return;
        }
        if worker.join().is_err() {
            app_log::warn(
                app_log::Area::Recording,
                "Process capture worker aborted when dropped",
            );
        }
        // A result that has not yet been picked up is omitted here with its file.
        while self.events.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_capture::{CaptureTiming, Error, Report};

    /// Writes a 48 kHz stereo WAV under a temporary name and passes it as a sealed recording
    /// for `destination`.
    fn sealed(destination: &Path, samples: &[i16]) -> SealedWav {
        let mut name = destination.file_name().unwrap().to_os_string();
        name.push(".0-0.part");
        let temp = destination.with_file_name(name);
        let mut writer = hound::WavWriter::create(
            &temp,
            hound::WavSpec {
                channels: 2,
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
        SealedWav::new(temp, destination.to_path_buf(), samples.len() as u64 / 2)
    }

    fn valid(frames: u64) -> Summary {
        Summary {
            frames,
            reason: EndReason::Stopped,
            timeline: Report::default(),
            timing: CaptureTiming::default(),
            buffer_frames: None,
            mmcss: Mmcss::NotTried,
        }
    }

    fn signal(frames: usize) -> Vec<i16> {
        let mut samples = vec![0; frames * 2];
        samples[0] = -2;
        samples
    }

    #[test]
    fn capture_errors_are_reported_without_any_file() {
        let message = checked_recording(Err(Error::WriterQueueFull { timing: None })).unwrap_err();
        assert!(message.contains("write buffer"), "{message}");
    }

    #[test]
    fn invalid_process_reports_failure_without_creating_output() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("capture.wav");
        let recording = ProcessRecording::start(0, output.clone()).unwrap();
        let event = recording
            .events
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        match event {
            Event::Finished(result) => {
                assert!(result.unwrap_err().contains("target process"));
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn accepted_recording_stays_unpublished_until_asked() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("capture.wav");
        let wav = sealed(&destination, &signal(480));
        let temp = wav.temp_path().to_path_buf();
        let result = checked_summary(Captured {
            summary: valid(480),
            wav,
        })
        .unwrap();
        assert_eq!(result.summary.info.path, temp);
        assert!(result.warning.is_none());
        assert!(!destination.exists());
        assert_eq!(result.wav.publish().unwrap(), destination);
        assert!(destination.exists());
        assert!(!temp.exists());
    }

    #[test]
    fn rejected_recordings_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("capture.wav");
        let cases: Vec<(&str, Summary, Vec<i16>)> = vec![
            (
                "incomplete",
                Summary {
                    reason: EndReason::TargetExited,
                    ..valid(480)
                },
                signal(480),
            ),
            ("no audio data", valid(0), Vec::new()),
            ("quantisation noise", valid(480), vec![1; 960]),
            ("confirmed", valid(481), signal(480)),
        ];
        for (expected, summary, samples) in cases {
            let wav = sealed(&destination, &samples);
            let message = checked_summary(Captured { summary, wav }).unwrap_err();
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("the file was removed"), "{message}");
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                0,
                "{expected}"
            );
        }
    }

    #[test]
    fn dropped_result_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("capture.wav");
        let wav = sealed(&destination, &signal(480));
        let result = checked_summary(Captured {
            summary: valid(480),
            wav,
        })
        .unwrap();
        drop(result);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn interruptions_are_described_in_the_warning() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("gap.wav");
        let wav = sealed(&destination, &signal(48_000));
        let result = checked_summary(Captured {
            summary: Summary {
                timeline: Report {
                    gaps: 1,
                    gap_frames: 480,
                    adjusted_packets: 12,
                    earliest_adjustment: 42,
                    latest_adjustment: 96,
                    gap_span: Some((1000, 1480)),
                    first_gap: Some(crate::process_capture::timeline::GapPackets {
                        before: crate::process_capture::timeline::PacketEvidence {
                            frames: 480,
                            silent: false,
                            peak: 32768,
                        },
                        after: crate::process_capture::timeline::PacketEvidence {
                            frames: 240,
                            silent: true,
                            peak: 0,
                        },
                    }),
                    gap_list: [
                        Some(crate::process_capture::timeline::Gap {
                            start: 1000,
                            frames: 480,
                        }),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                    ],
                    discontinuities: 2,
                    ..Report::default()
                },
                timing: CaptureTiming {
                    longest_read: 6_000_000,
                    longest_between_reads: 300_000,
                    longest_write: 25_000,
                    longest_wait: 3_000_000,
                    longest_packet_read: 5_000,
                    late_waits: 1,
                    gap_read: Some(6_000_000),
                    gap_between_reads: Some(200_000),
                    gap_previous_write: Some(25_000),
                    gap_wait: Some(3_000_000),
                    gap_packet_read: Some(5_000),
                    gap_waits: [Some(3_000_000), None, None, None, None, None, None, None],
                },
                buffer_frames: Some(9600),
                mmcss: Mmcss::Registered { task_index: 1 },
                ..valid(48_000)
            },
            wav,
        })
        .unwrap();
        assert_eq!(result.gaps_end, None);
        assert_eq!(
            result.gap_list, None,
            "position of the discontinuities unknown"
        );
        let error = result.warning.expect("the interruption must be visible");
        for part in [
            "48000 frames, 1 gaps with 480 inserted frames, 2 discontinuities",
            "gaps between WAV frame 1000 and 1480 (end exclusive)",
            "12 packet timestamps adjusted, at most 42 frames earlier and 96 frames later",
            "first gap: packet before 480 frames, silent false, peak 32768; packet after 240 frames, silent true, peak 0",
            "packet read 600.000 ms, time since previous read at most 20.000 ms and preceding write in processing order at most 2.500 ms",
            "waiting for event at most 300.000 ms, following packet read at most 0.500 ms",
            "single gaps: at 0.020 s 10 ms; waiting before these reads: 300.000 ms",
            "Recording conditions: buffer 9600 frames (200 ms), MMCSS “Pro Audio” registered (task 1)",
        ] {
            assert!(error.contains(part), "{part}\n{error}");
        }
    }

    #[test]
    fn silence_in_the_content_is_listed_unless_already_reported_as_gap() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("silence.wav");
        let mut samples = vec![1000; 48_000 * 2];
        samples[20_000..20_960].fill(0);
        samples[60_000..60_960].fill(0);
        let known = Gap {
            start: 10_000,
            frames: 480,
        };
        let mut timeline = Report {
            gaps: 1,
            gap_frames: 480,
            gap_span: Some((10_000, 10_480)),
            ..Report::default()
        };
        timeline.gap_list[0] = Some(known);
        let result = checked_summary(Captured {
            summary: Summary {
                timeline,
                ..valid(48_000)
            },
            wav: sealed(&destination, &samples),
        })
        .unwrap();
        assert_eq!(
            result.silences,
            [Gap {
                start: 30_000,
                frames: 480
            }]
        );
        assert_eq!(result.gap_list, Some(vec![known]));

        // More gaps than individually recorded: The area is reported.
        timeline.gaps = 9;
        timeline.gap_span = Some((10_000, 40_000));
        let result = checked_summary(Captured {
            summary: Summary {
                timeline,
                ..valid(48_000)
            },
            wav: sealed(&dir.path().join("many.wav"), &samples),
        })
        .unwrap();
        assert_eq!(result.silences, Vec::<Gap>::new());
        assert_eq!(result.gap_list, None);
    }

    #[test]
    fn timing_line_separates_waiting_from_reading_without_any_gap() {
        let summary = Summary {
            timeline: Report {
                adjusted_packets: 3,
                latest_adjustment: 17,
                ..Report::default()
            },
            timing: CaptureTiming {
                longest_read: 2_810_000,
                longest_wait: 2_809_000,
                longest_packet_read: 1_000,
                late_waits: 2,
                ..CaptureTiming::default()
            },
            ..valid(480)
        };
        let line = timing_line(&summary);
        for part in [
            "longest packet read 281.000 ms (waiting at most 280.900 ms, reading packets at most 0.100 ms)",
            "2 waits over 70 ms",
            "3 packet timestamps adjusted, at most 0 frames earlier and 17 frames later",
        ] {
            assert!(line.contains(part), "{line}");
        }
        assert_eq!(interruption(&summary), None);
    }

    #[test]
    fn conditions_name_unknown_buffer_and_refused_registration() {
        let summary = Summary {
            mmcss: Mmcss::Failed {
                code: -2_147_024_891,
            },
            ..valid(480)
        };
        assert_eq!(
            conditions(&summary),
            "Recording conditions: buffer size unknown, MMCSS “Pro Audio” refused (HRESULT 0x80070005)"
        );
        assert_eq!(gap_details(&summary), "");
    }
}
