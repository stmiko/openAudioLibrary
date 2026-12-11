//! Aufnahme des Webplayer-Prozessbaums in einem Arbeitsthread und Prüfung
//! des Ergebnisses, bevor es weiterverarbeitet wird.
//!
//! Eine Aufnahme, die die Prüfung nicht besteht (Zielprozess beendet, keine
//! Audiodaten, nur Stille, unlesbare Datei), wird entfernt und als Fehler
//! gemeldet. Eine bestandene Aufnahme bleibt bis zur Veröffentlichung unter
//! ihrem temporären Namen.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::Duration,
};

use crate::app_log;
use crate::dropouts;
use crate::process_capture::{Captured, EndReason, Gap, Level, Mmcss, SealedWav, Summary};
use crate::process_capture::{Recording, CHANNELS, LATE_WAIT, SAMPLE_RATE};
use wry::{WebView, WebViewExtWindows};

/// Prozess-ID des WebView2-Browserprozesses dieser Webansicht.
///
/// # Errors
///
/// WebView2 meldet einen Fehler oder die ID 0.
pub fn browser_process_id(webview: &WebView) -> Result<u32, String> {
    let mut pid = 0;
    // SAFETY: Die Webansicht hält die COM-Schnittstelle für die Dauer des
    // Aufrufs; `pid` ist ein gültiger Ausgabewert auf dem Stack.
    unsafe { webview.webview().BrowserProcessId(&mut pid) }
        .map_err(|error| format!("WebView2-Prozess konnte nicht ermittelt werden: {error}"))?;
    if pid == 0 {
        return Err("WebView2 lieferte keine gültige Prozess-ID".into());
    }
    Ok(pid)
}

/// Format und Ort einer Aufnahme.
#[derive(Debug, Clone)]
pub struct RecordingInfo {
    /// Datei der Aufnahme: vor der Veröffentlichung die temporäre Datei,
    /// danach die veröffentlichte Ausgabe.
    pub path: PathBuf,
    /// Abtastrate in Hz.
    pub sample_rate: u32,
    /// Anzahl der Kanäle.
    pub channels: u16,
}

/// Ergebnis einer Aufnahme oder Ausgabe.
#[derive(Debug)]
pub struct RecordingSummary {
    /// Format und Ort.
    pub info: RecordingInfo,
    /// Länge in Frames.
    pub frames: u64,
}

/// Geprüfte, noch nicht veröffentlichte Aufnahme.
#[derive(Debug)]
pub struct CaptureResult {
    /// Kennzahlen; `info.path` ist die temporäre Datei.
    pub summary: RecordingSummary,
    /// Die versiegelte Datei; ohne Veröffentlichung wird sie entfernt.
    pub wav: SealedWav,
    /// Beschreibung ergänzter Lücken oder gemeldeter Störungen.
    pub warning: Option<String>,
    /// Ende (exklusiv, WAV-Frame) der letzten ergänzten Lücke, wenn die
    /// Unterbrechung nur aus Lücken besteht. Bei Discontinuities ist die
    /// Lage nicht bekannt und der Wert fehlt.
    pub gaps_end: Option<u64>,
    /// Zahl der ergänzten Lücken.
    pub gaps: u32,
    /// Frames, die für die Lücken eingefügt wurden.
    pub gap_frames: u64,
    /// Alle ergänzten Lücken einzeln (WAV-Frames der Rohaufnahme). Fehlt,
    /// wenn es mehr sind, als einzeln festgehalten werden, oder wenn
    /// Discontinuities gemeldet wurden, deren Lage nicht bekannt ist.
    pub gap_list: Option<Vec<Gap>>,
    /// Abrupte Stille im Inhalt (WAV-Frames der Rohaufnahme), die nicht schon
    /// als Lücke einzeln festgehalten ist.
    pub silences: Vec<Gap>,
}

/// Abrupte Stille in der Aufnahme ohne die Stellen, an denen die
/// Prozessaufnahme selbst eine Lücke gefüllt hat.
fn unreported_silences(path: &Path, summary: &Summary) -> std::io::Result<Vec<Gap>> {
    let mut silences = dropouts::find(path)?;
    // Sind nicht alle Lücken einzeln bekannt, gilt der ganze Bereich
    // zwischen der ersten und der letzten als gemeldet.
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

/// Siehe [`CaptureResult::gap_list`].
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

/// Entfernt eine abgelehnte Aufnahme und ergänzt die Meldung um das Ergebnis.
pub(crate) fn rejected(message: String, wav: SealedWav) -> String {
    let path = wav.temp_path().to_path_buf();
    match wav.discard() {
        Ok(()) => format!("{message}; die Datei wurde entfernt"),
        Err(error) => format!(
            "{message}; die Teildatei {} konnte nicht entfernt werden: {error}",
            path.display()
        ),
    }
}

fn milliseconds(ticks: u64) -> String {
    format!("{}.{:03}", ticks / 10_000, ticks % 10_000 / 10)
}

/// Bedingungen, unter denen die Aufnahme lief: Puffergröße und
/// MMCSS-Anmeldung des Aufnahmethreads.
fn conditions(summary: &Summary) -> String {
    let buffer = summary.buffer_frames.map_or_else(
        || "Puffergröße nicht bekannt".to_owned(),
        |frames| {
            format!(
                "Puffer {frames} Frames ({} ms)",
                u64::from(frames) * 1000 / u64::from(SAMPLE_RATE)
            )
        },
    );
    let mmcss = match summary.mmcss {
        Mmcss::NotTried => "MMCSS nicht versucht".to_owned(),
        Mmcss::Registered { task_index } => {
            format!("MMCSS „Pro Audio“ angemeldet (Aufgabe {task_index})")
        }
        Mmcss::Failed { code } => {
            format!("MMCSS „Pro Audio“ abgelehnt (HRESULT 0x{code:08X})")
        }
    };
    format!("Aufnahmebedingungen: {buffer}, {mmcss}")
}

/// Wo die Zeit beim Abholen blieb und wie weit Paketzeitstempel angepasst
/// wurden. Steht bei jeder Aufnahme im Protokoll, auch ohne Lücke, damit
/// sich gute und gestörte Aufnahmen vergleichen lassen.
fn timing_line(summary: &Summary) -> String {
    let timing = &summary.timing;
    format!(
        "Zeitmessung der Aufnahme: längste Paketabholung {} ms (Warten höchstens {} ms, Paketlesen höchstens {} ms), {} Wartezeiten über {} ms, längste Zeit zwischen Abholungen {} ms, längstes Schreiben {} ms; {} Paketzeitstempel angepasst, höchstens {} Frames früher und {} Frames später",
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

/// Stelle und Länge der einzeln festgehaltenen Lücken sowie die Wartezeit
/// vor den betroffenen Abholungen.
fn gap_details(summary: &Summary) -> String {
    let rate = u64::from(SAMPLE_RATE);
    let gaps: Vec<String> = summary
        .timeline
        .gap_list
        .iter()
        .flatten()
        .map(|gap| {
            format!(
                "bei {}.{:03} s {} ms",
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
        format!("; Warten vor diesen Abholungen: {}", waits.join(", "))
    };
    format!("; einzelne Lücken: {}{waits}", gaps.join(", "))
}

fn interruption(summary: &Summary) -> Option<String> {
    if summary.timeline.gaps == 0 && summary.timeline.discontinuities == 0 {
        return None;
    }
    let gap_span = match summary.timeline.gap_span {
        Some((start, end)) => {
            format!(", Lücken zwischen WAV-Frame {start} und {end} (Ende exklusiv)")
        }
        None => String::new(),
    };
    let gap_packets = summary.timeline.first_gap.map_or_else(String::new, |gap| {
        format!(
            ", erste Lücke: Paket davor {} Frames, Silent {}, Spitzenwert {}; Paket danach {} Frames, Silent {}, Spitzenwert {}",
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
            .map_or_else(|| "nicht verfügbar".to_owned(), |value| {
                format!("{} ms", milliseconds(value))
            });
        let between = summary
            .timing
            .gap_between_reads
            .map_or_else(|| "nicht verfügbar".to_owned(), |value| {
                format!("{} ms", milliseconds(value))
            });
        let stages = match (summary.timing.gap_wait, summary.timing.gap_packet_read) {
            (Some(wait), Some(packets)) => format!(
                ", Warten auf Ereignis maximal {} ms, anschließendes Paketlesen maximal {} ms",
                milliseconds(wait),
                milliseconds(packets)
            ),
            _ => String::new(),
        };
        format!(
            ", bei Lücken längste Paketabholung {} ms, Zeit seit voriger Abholung maximal {between} und vorangehendes Schreiben in Verarbeitungsreihenfolge maximal {previous}{stages}",
            milliseconds(read)
        )
    });
    Some(format!(
        "Die Prozessaufnahme enthält eine Unterbrechung ({} Frames, {} Lücken mit {} eingefügten Frames, {} Discontinuities{}{}{}; {} Paketzeitstempel angepasst, maximal {} Frames früher und {} Frames später; längste Paketabholung {} ms, längste Zeit zwischen Abholungen {} ms, längstes Schreiben {} ms{}; {})",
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

/// Liest die versiegelte Datei zurück: Format und Länge müssen zur
/// Aufnahme passen. `Ok(true)`, wenn ein Abtastwert außerhalb von ±1 liegt.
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

/// Prüft eine abgeschlossene Aufnahme. Nur eine durch Stopp beendete,
/// lesbare Aufnahme mit Signal besteht; jede andere wird entfernt.
///
/// # Errors
///
/// Meldung mit dem Grund der Ablehnung und dem Ergebnis des Entfernens.
pub fn checked_summary(captured: Captured) -> Result<CaptureResult, String> {
    let Captured { summary, wav } = captured;
    app_log::info(app_log::Area::Recording, conditions(&summary));
    app_log::info(app_log::Area::Recording, timing_line(&summary));
    if summary.reason != EndReason::Stopped {
        return Err(rejected(
            "Der Webplayer-Prozess wurde beendet; die Aufnahme ist unvollständig".into(),
            wav,
        ));
    }
    if summary.frames == 0 {
        return Err(rejected(
            "Die Prozessaufnahme enthält keine Audiodaten".into(),
            wav,
        ));
    }
    match verify_wav(wav.temp_path(), summary.frames) {
        Ok(true) => {}
        Ok(false) => {
            return Err(rejected(
                "Die Prozessaufnahme enthält nur Stille oder Quantisierungsrauschen".into(),
                wav,
            ))
        }
        Err(error) => {
            return Err(rejected(
                format!("WAV-Datei konnte nicht bestätigt werden: {error}"),
                wav,
            ))
        }
    }
    let silences = match unreported_silences(wav.temp_path(), &summary) {
        Ok(silences) => silences,
        Err(error) => {
            return Err(rejected(
                format!("Inhalt der Aufnahme konnte nicht geprüft werden: {error}"),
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

/// Wie [`checked_summary`]; ein Fehler der Aufnahme wird als Text gemeldet.
/// Ihre Teildatei hat die Aufnahme dann schon entfernt.
pub(crate) fn checked_recording(
    result: Result<Captured, crate::process_capture::Error>,
) -> Result<CaptureResult, String> {
    match result {
        Ok(captured) => checked_summary(captured),
        Err(error) => Err(error.to_string()),
    }
}

/// Meldung des Aufnahmearbeiters an die Oberfläche.
#[derive(Debug)]
pub enum Event {
    /// Die Aufnahme läuft; Zeitstempel des ersten Pakets (100 ns, QPC).
    Started(u64),
    /// Während der Aufnahme wurde eine Lücke mit Stille gefüllt.
    Gap(Gap),
    /// Pegel der zuletzt geschriebenen Blöcke von je 50 ms.
    Levels(Vec<Level>),
    /// Die Aufnahme ist beendet und geprüft.
    Finished(Box<Result<CaptureResult, String>>),
}

/// Aufnahme des Webplayer-Prozessbaums in einem eigenen Thread.
pub struct ProcessRecording {
    stop: Sender<()>,
    events: Receiver<Event>,
}

impl ProcessRecording {
    /// Nimmt den eigenen Prozessbaum ab `pid` nach `destination` auf. Die
    /// Zugehörigkeit zum eigenen Prozessbaum belegt weder, dass das
    /// WebView-Profil exklusiv ist, noch dass ein Titel vollständig ist.
    ///
    /// # Errors
    ///
    /// Der Arbeitsthread lässt sich nicht starten. Alle späteren Fehler
    /// kommen als [`Event::Finished`].
    pub fn start(pid: u32, destination: PathBuf) -> std::io::Result<Self> {
        let (stop, stop_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        thread::Builder::new()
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
                                format!("Prozessaufnahme: Startfehler nicht zugestellt: {error}"),
                            );
                        }
                        return;
                    }
                };
                if event_tx
                    .send(Event::Started(recording.start_time()))
                    .is_err()
                {
                    // Niemand wartet mehr; `Drop` verwirft die Aufnahme.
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
                    // Mit dem Ergebnis fällt auch die Datei weg (`SealedWav`).
                    app_log::info(
                        app_log::Area::Recording,
                        "Prozessaufnahme: Ergebnis nicht zugestellt, Aufnahme verworfen",
                    );
                }
            })?;
        Ok(Self { stop, events })
    }

    /// Fordert das Ende der Aufnahme an; das Ergebnis kommt als
    /// [`Event::Finished`].
    ///
    /// # Errors
    ///
    /// Der Arbeiter ist schon beendet.
    pub fn request_stop(&self) -> Result<(), String> {
        self.stop
            .send(())
            .map_err(|_| "Prozessaufnahmearbeiter ist bereits beendet".into())
    }

    /// Nächste Meldung des Arbeiters, ohne zu warten.
    ///
    /// # Errors
    ///
    /// Keine Meldung vorhanden oder der Arbeiter ist beendet.
    pub fn try_event(&self) -> Result<Event, TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for ProcessRecording {
    /// Beendet den Arbeiter; sein Ergebnis wird nicht mehr abgeholt, die
    /// Datei deshalb verworfen.
    fn drop(&mut self) {
        // Ist der Arbeiter schon beendet, gibt es nichts mehr anzuhalten.
        if self.stop.send(()).is_err() {
            app_log::debug(
                app_log::Area::Recording,
                "Prozessaufnahme beim Verwerfen bereits beendet",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_capture::{CaptureTiming, Error, Report};

    /// Schreibt eine 48-kHz-Stereo-WAV unter einem temporären Namen und
    /// übergibt sie als versiegelte Aufnahme für `destination`.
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
        assert!(message.contains("Schreibpuffer"));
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
                assert!(result.unwrap_err().contains("Zielprozess"));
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
                "unvollständig",
                Summary {
                    reason: EndReason::TargetExited,
                    ..valid(480)
                },
                signal(480),
            ),
            ("keine Audiodaten", valid(0), Vec::new()),
            ("Quantisierungsrauschen", valid(480), vec![1; 960]),
            ("nicht bestätigt", valid(481), signal(480)),
        ];
        for (expected, summary, samples) in cases {
            let wav = sealed(&destination, &samples);
            let message = checked_summary(Captured { summary, wav }).unwrap_err();
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("die Datei wurde entfernt"), "{message}");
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
        assert_eq!(result.gap_list, None, "Lage der Discontinuities unbekannt");
        let error = result.warning.expect("Unterbrechung muss sichtbar sein");
        assert!(
            error.contains("48000 Frames, 1 Lücken mit 480 eingefügten Frames, 2 Discontinuities")
        );
        assert!(error.contains("Lücken zwischen WAV-Frame 1000 und 1480 (Ende exklusiv)"));
        assert!(error.contains(
            "12 Paketzeitstempel angepasst, maximal 42 Frames früher und 96 Frames später"
        ));
        assert!(error.contains(
            "erste Lücke: Paket davor 480 Frames, Silent false, Spitzenwert 32768; Paket danach 240 Frames, Silent true, Spitzenwert 0"
        ));
        assert!(
            error.contains("Paketabholung 600.000 ms, Zeit seit voriger Abholung maximal 20.000 ms und vorangehendes Schreiben in Verarbeitungsreihenfolge maximal 2.500 ms")
        );
        assert!(error.contains(
            "Warten auf Ereignis maximal 300.000 ms, anschließendes Paketlesen maximal 0.500 ms"
        ));
        assert!(error.contains(
            "einzelne Lücken: bei 0.020 s 10 ms; Warten vor diesen Abholungen: 300.000 ms"
        ));
        assert!(error.contains(
            "Aufnahmebedingungen: Puffer 9600 Frames (200 ms), MMCSS „Pro Audio“ angemeldet (Aufgabe 1)"
        ));
    }

    #[test]
    fn silence_in_the_content_is_listed_unless_already_reported_as_gap() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("stille.wav");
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

        // Mehr Lücken als einzeln festgehalten: Der Bereich ist gemeldet.
        timeline.gaps = 9;
        timeline.gap_span = Some((10_000, 40_000));
        let result = checked_summary(Captured {
            summary: Summary {
                timeline,
                ..valid(48_000)
            },
            wav: sealed(&dir.path().join("viele.wav"), &samples),
        })
        .unwrap();
        assert!(result.silences.is_empty());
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
            "längste Paketabholung 281.000 ms (Warten höchstens 280.900 ms, Paketlesen höchstens 0.100 ms)",
            "2 Wartezeiten über 70 ms",
            "3 Paketzeitstempel angepasst, höchstens 0 Frames früher und 17 Frames später",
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
            "Aufnahmebedingungen: Puffergröße nicht bekannt, MMCSS „Pro Audio“ abgelehnt (HRESULT 0x80070005)"
        );
        assert_eq!(gap_details(&summary), "");
    }
}
