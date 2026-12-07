use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::Duration,
};

use crate::process_capture::{Recording, Summary};
use wry::{WebView, WebViewExtWindows};

pub fn browser_process_id(webview: &WebView) -> Result<u32, String> {
    let mut pid = 0;
    // The WebView owns the COM interface and the output pointer is valid.
    unsafe { webview.webview().BrowserProcessId(&mut pid) }
        .map_err(|error| format!("WebView2-Prozess konnte nicht ermittelt werden: {error}"))?;
    if pid == 0 {
        return Err("WebView2 lieferte keine gültige Prozess-ID".into());
    }
    Ok(pid)
}

#[derive(Debug)]
pub struct CaptureResult {
    pub summary: crate::loopback::RecordingSummary,
    pub warning: Option<String>,
    /// Ende (exklusiv, WAV-Frame) der letzten ergänzten Lücke, wenn die
    /// Unterbrechung nur aus Lücken besteht. Bei Discontinuities ist die
    /// Lage nicht bekannt und der Wert fehlt.
    pub gaps_end: Option<u64>,
    pub incomplete: bool,
}

pub fn checked_summary(summary: Summary, path: PathBuf) -> Result<CaptureResult, String> {
    if summary.reason != crate::process_capture::EndReason::Stopped {
        return Err(format!(
            "Der Webplayer-Prozess wurde beendet; die unvollständige WAV-Datei bleibt erhalten: {}",
            path.display()
        ));
    }
    if summary.frames == 0 {
        return Err(format!(
            "Die Prozessaufnahme enthält keine Audiodaten; die WAV-Datei bleibt erhalten: {}",
            path.display()
        ));
    }
    let warning = if summary.timeline.gaps != 0 || summary.timeline.discontinuities != 0 {
        let milliseconds = |ticks: u64| format!("{}.{:03}", ticks / 10_000, ticks % 10_000 / 10);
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
            "Die Prozessaufnahme enthält eine Unterbrechung ({} Frames, {} Lücken mit {} eingefügten Frames, {} Discontinuities{}{}{}; {} Paketzeitstempel angepasst, maximal {} Frames früher und {} Frames später; längste Paketabholung {} ms, längste Zeit zwischen Abholungen {} ms, längstes Schreiben {} ms); die WAV-Datei bleibt erhalten: {}",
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
            path.display()
        ))
    } else {
        None
    };
    let verify_wav = || -> Result<bool, hound::Error> {
        let mut wav = hound::WavReader::open(&path)?;
        let spec = wav.spec();
        if spec.sample_rate != crate::process_capture::wav::SAMPLE_RATE
            || spec.channels != crate::process_capture::wav::CHANNELS
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
            || u64::from(wav.duration()) != summary.frames
        {
            return Err(hound::Error::FormatError(
                "unexpected PCM format or frame count",
            ));
        }
        wav.seek(wav.duration() - 1)?;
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
    };
    let has_signal = verify_wav().map_err(|error| {
        format!(
            "WAV-Datei konnte nicht bestätigt werden ({}): {error}",
            path.display()
        )
    })?;
    if !has_signal {
        return Err(format!(
            "Die Prozessaufnahme enthält nur Stille oder Quantisierungsrauschen. Die WAV-Datei bleibt erhalten: {}",
            path.display()
        ));
    }
    Ok(CaptureResult {
        summary: crate::loopback::RecordingSummary {
            info: crate::loopback::RecordingInfo {
                path,
                sample_rate: crate::process_capture::wav::SAMPLE_RATE,
                channels: crate::process_capture::wav::CHANNELS,
            },
            frames: summary.frames,
        },
        warning,
        gaps_end: (summary.timeline.discontinuities == 0)
            .then_some(summary.timeline.gap_span.map(|(_, end)| end))
            .flatten(),
        incomplete: false,
    })
}

pub(crate) fn checked_recording(
    result: Result<Summary, crate::process_capture::Error>,
    destination: PathBuf,
) -> Result<CaptureResult, String> {
    match result {
        Ok(summary) => checked_summary(summary, destination),
        Err(error) => {
            let message = error.to_string();
            match error {
                crate::process_capture::Error::Interrupted { cause, partial }
                    if matches!(
                        cause.as_ref(),
                        crate::process_capture::Error::WriterQueueFull { .. }
                    ) =>
                {
                    let reader = hound::WavReader::open(&partial).map_err(|error| {
                        format!("{message}; Teilaufnahme nicht lesbar: {error}")
                    })?;
                    let frames = u64::from(reader.duration());
                    drop(reader);
                    let summary = Summary {
                        frames,
                        reason: crate::process_capture::EndReason::Stopped,
                        timeline: crate::process_capture::Report::default(),
                        timing: crate::process_capture::CaptureTiming::default(),
                    };
                    let mut capture = checked_summary(summary, partial).map_err(|error| {
                        format!("{message}; Teilaufnahme nicht verwertbar: {error}")
                    })?;
                    capture.warning = Some(format!(
                        "Unvollständige Teilaufnahme nach Schreibpufferüberlauf: {message}"
                    ));
                    capture.incomplete = true;
                    Ok(capture)
                }
                _ => Err(message),
            }
        }
    }
}

#[derive(Debug)]
pub enum Event {
    Started(u64),
    Finished(Result<CaptureResult, String>),
}

pub struct ProcessRecording {
    stop: Sender<()>,
    events: Receiver<Event>,
}

impl ProcessRecording {
    /// Captures an owned process tree. Ownership alone does not establish that
    /// its WebView profile is exclusive or that a title is complete.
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
                            .send(Event::Finished(Err(error.to_string())))
                            .is_err()
                        {
                            eprintln!(
                                "Prozessaufnahme: Startfehler konnte nicht zugestellt werden"
                            );
                        }
                        return;
                    }
                };
                if event_tx
                    .send(Event::Started(recording.start_time()))
                    .is_err()
                {
                    if let Err(error) = recording.stop() {
                        eprintln!("Prozessaufnahme konnte nicht beendet werden: {error}");
                    }
                    return;
                }
                loop {
                    if recording.is_finished() {
                        break;
                    }
                    match stop_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                let result = checked_recording(recording.stop(), destination);
                if let Err(error) = event_tx.send(Event::Finished(result)) {
                    eprintln!("Prozessaufnahme: Ergebnis konnte nicht zugestellt werden: {error}");
                }
            })?;
        Ok(Self { stop, events })
    }

    pub fn request_stop(&self) -> Result<(), String> {
        self.stop
            .send(())
            .map_err(|_| "Prozessaufnahmearbeiter ist bereits beendet".into())
    }

    pub fn try_event(&self) -> Result<Event, TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for ProcessRecording {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_writer_queue_preserves_and_converts_a_valid_partial_recording() {
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("Ungeprueft-Aufnahme.wav.123-0.part");
        let mut writer = hound::WavWriter::create(
            &partial,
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
        let before = std::fs::read(&partial).unwrap();
        let error = || crate::process_capture::Error::Interrupted {
            cause: Box::new(crate::process_capture::Error::WriterQueueFull {
                timing: Some(crate::process_capture::CaptureTiming::default()),
            }),
            partial: partial.clone(),
        };
        let captured = checked_recording(Err(error()), dir.path().join("unused.wav")).unwrap();
        assert_eq!(captured.summary.info.path, partial);
        assert_eq!(captured.summary.frames, 2);
        assert!(captured
            .warning
            .unwrap()
            .contains("Unvollständige Teilaufnahme"));
        let flac = partial.with_extension("flac");
        crate::flac::convert_wav(&partial, &flac).unwrap();
        let samples: Vec<_> = claxon::FlacReader::open(flac)
            .unwrap()
            .samples()
            .map(Result::unwrap)
            .collect();
        assert_eq!(samples, [10, -10, 0, 0]);
        assert_eq!(std::fs::read(&partial).unwrap(), before);

        std::fs::write(&partial, b"invalid").unwrap();
        assert!(checked_recording(Err(error()), dir.path().join("unused.wav")).is_err());
        let error = crate::process_capture::Error::Interrupted {
            cause: Box::new(crate::process_capture::Error::WriterUnavailable),
            partial,
        };
        assert!(checked_recording(Err(error), dir.path().join("unused.wav")).is_err());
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
            Event::Finished(Err(error)) => assert!(error.contains("Zielprozess")),
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn interrupted_process_recordings_are_warned_and_other_failures_rejected() {
        use crate::process_capture::{EndReason, Report};

        let valid = Summary {
            frames: 48000,
            reason: EndReason::Stopped,
            timeline: Report::default(),
            timing: crate::process_capture::CaptureTiming::default(),
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.wav");
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for index in 0..valid.frames * 2 {
            writer
                .write_sample(if index == 0 { -2i16 } else { 0 })
                .unwrap();
        }
        writer.finalize().unwrap();
        assert!(checked_summary(valid, path.clone()).is_ok());
        let gap_path = dir.path().join("gap.wav");
        std::fs::copy(&path, &gap_path).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(file.metadata().unwrap().len() - 2).unwrap();
        drop(file);
        assert!(checked_summary(valid, path.clone()).is_err());
        let mut silent = std::fs::read(path).unwrap();
        for (index, sample) in silent[44..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let value = if index % 2 == 0 { -1i16 } else { 1 };
            sample.copy_from_slice(&value.to_le_bytes());
        }
        silent.extend_from_slice(&[0, 0]);
        let silent_path = dir.path().join("silent.wav");
        std::fs::write(&silent_path, silent).unwrap();
        assert!(checked_summary(valid, silent_path)
            .unwrap_err()
            .contains("Quantisierungsrauschen"));
        assert!(checked_summary(
            Summary {
                reason: EndReason::TargetExited,
                ..valid
            },
            PathBuf::from("ended.wav")
        )
        .is_err());
        let result = checked_summary(
            Summary {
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
                    discontinuities: 2,
                    ..Report::default()
                },
                timing: crate::process_capture::CaptureTiming {
                    longest_read: 6_000_000,
                    longest_between_reads: 300_000,
                    longest_write: 25_000,
                    gap_read: Some(6_000_000),
                    gap_between_reads: Some(200_000),
                    gap_previous_write: Some(25_000),
                    gap_wait: Some(3_000_000),
                    gap_packet_read: Some(5_000),
                },
                ..valid
            },
            gap_path,
        )
        .unwrap();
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
        assert!(
            checked_summary(Summary { frames: 0, ..valid }, PathBuf::from("empty.wav")).is_err()
        );
    }
}
