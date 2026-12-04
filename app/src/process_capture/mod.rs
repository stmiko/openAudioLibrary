//! Aufnahme der Audioausgabe **eines eigenen Prozessbaums** über den
//! dokumentierten Windows-Prozess-Loopback.
//!
//! Das Ziel muss der aufrufende Prozess selbst oder einer seiner Nachfahren
//! sein. Es gibt keinen Weg zum Systemmix: Dieses Modul öffnet keinen
//! Audio-Endpunkt und verwendet nur `INCLUDE_TARGET_PROCESS_TREE`.

pub mod target;
pub mod timeline;
mod wasapi;
pub mod wav;

#[cfg(test)]
mod runtime_tests;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;

use timeline::{Packet, Timeline, Write};
use wav::WavFile;

pub use timeline::{Report, TimelineError};
pub use wasapi::now as clock_now;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Stopped,
    TargetExited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub frames: u64,
    pub reason: EndReason,
    /// Ergänzte Stille und gemeldete Störungen. Ungleich null heißt: Die Datei
    /// ist zeitgetreu, enthält aber eingefügte Nullframes.
    pub timeline: Report,
    pub timing: CaptureTiming,
}

/// Laufzeiten in 100-ns-Einheiten, gemessen auf der Aufnahmeuhr.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaptureTiming {
    pub longest_read: u64,
    pub longest_between_reads: u64,
    pub longest_write: u64,
    pub gap_read: Option<u64>,
    pub gap_between_reads: Option<u64>,
    pub gap_previous_write: Option<u64>,
}

impl CaptureTiming {
    fn observe(
        &mut self,
        read: u64,
        between_reads: Option<u64>,
        write: u64,
        previous_write: Option<u64>,
        has_gap: bool,
    ) {
        self.longest_read = self.longest_read.max(read);
        if let Some(between) = between_reads {
            self.longest_between_reads = self.longest_between_reads.max(between);
            if has_gap {
                self.gap_between_reads = Some(
                    self.gap_between_reads
                        .map_or(between, |current| current.max(between)),
                );
            }
        }
        self.longest_write = self.longest_write.max(write);
        if has_gap {
            self.gap_read = Some(self.gap_read.map_or(read, |current| current.max(read)));
            if let Some(previous) = previous_write {
                self.gap_previous_write = Some(
                    self.gap_previous_write
                        .map_or(previous, |current| current.max(previous)),
                );
            }
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// PID 0 oder kein laufender, zugänglicher Prozess.
    InvalidTarget(u32),
    /// Das Ziel gehört nicht zum eigenen Prozessbaum.
    ForeignTarget(u32),
    Activation(windows::core::Error),
    ActivationTimeout,
    Capture(&'static str, windows::core::Error),
    Io(io::Error),
    /// Die Zeitachse ist nicht widerspruchsfrei; die Datei wäre nicht zeitgetreu.
    Timeline(TimelineError),
    ClockWentBackwards,
    WriterQueueFull,
    WriterUnavailable,
    WriterPanicked,
    CaptureAndWriter {
        capture: Box<Error>,
        writer: Box<Error>,
    },
    /// Aufnahme brach ab; die Teilaufnahme liegt unter `partial`.
    Interrupted {
        cause: Box<Error>,
        partial: PathBuf,
    },
    PartialSeal {
        cause: Box<Error>,
        error: io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidTarget(pid) => write!(f, "kein gültiger Zielprozess: {pid}"),
            Error::ForeignTarget(pid) => {
                write!(f, "Prozess {pid} gehört nicht zum eigenen Prozessbaum")
            }
            Error::Activation(e) => write!(f, "Aktivierung fehlgeschlagen: {e}"),
            Error::ActivationTimeout => write!(f, "Aktivierung antwortet nicht"),
            Error::Capture(step, e) => write!(f, "{step} fehlgeschlagen: {e}"),
            Error::Io(e) => write!(f, "Dateifehler: {e}"),
            Error::Timeline(e) => write!(f, "Zeitachse unsicher: {e}"),
            Error::ClockWentBackwards => write!(f, "Aufnahmeuhr ist rückwärts gelaufen"),
            Error::WriterQueueFull => write!(f, "Schreibpuffer der Prozessaufnahme ist voll"),
            Error::WriterUnavailable => write!(f, "Schreibthread der Prozessaufnahme ist beendet"),
            Error::WriterPanicked => write!(f, "Schreibthread der Prozessaufnahme ist abgestürzt"),
            Error::CaptureAndWriter { capture, writer } => {
                write!(f, "{capture}; zusätzlich Schreibfehler: {writer}")
            }
            Error::Interrupted { cause, partial } => {
                write!(f, "{cause}; Teilaufnahme in {}", partial.display())
            }
            Error::PartialSeal { cause, error } => {
                write!(
                    f,
                    "{cause}; Teilaufnahme konnte nicht abgeschlossen werden: {error}"
                )
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

/// Was die Paketquelle nach einem Warteschritt meldet.
enum Step {
    /// Pakete (auch keine).
    Data(Vec<Packet>),
    TargetExited(Vec<Packet>),
}

trait Source {
    /// Zeitpunkt des Aufnahmestarts (100 ns, Basis der Paketzeitstempel).
    fn start_time(&self) -> u64;
    fn now(&self) -> u64;
    fn next(&mut self) -> Result<Step, Error>;
    /// Beim Stopp noch vorhandene Pakete.
    fn drain(&mut self) -> Result<Vec<Packet>, Error>;
}

fn store(timeline: &mut Timeline, wav: &mut WavFile, packets: Vec<Packet>) -> Result<(), Error> {
    for packet in packets {
        for write in timeline.place(packet).map_err(Error::Timeline)? {
            apply(wav, write)?;
        }
    }
    Ok(())
}

fn apply(wav: &mut WavFile, write: Write) -> Result<(), Error> {
    match write {
        Write::Zeros(frames) => wav.write_zeros(frames)?,
        Write::Samples(samples) => wav.write(&samples)?,
    }
    Ok(())
}

fn with_seal_result(cause: Error, result: io::Result<()>) -> Error {
    match result {
        Ok(()) => cause,
        Err(error) => Error::PartialSeal {
            cause: Box::new(cause),
            error,
        },
    }
}

struct PacketBatch {
    packets: Vec<Packet>,
    read: u64,
    between_reads: Option<u64>,
}

fn queue_batch(sender: &SyncSender<PacketBatch>, batch: PacketBatch) -> Result<(), Error> {
    sender.try_send(batch).map_err(|error| match error {
        TrySendError::Full(_) => Error::WriterQueueFull,
        TrySendError::Disconnected(_) => Error::WriterUnavailable,
    })
}

/// Schreibt Pakete zeitgetreu, bis gestoppt wird, das Ziel endet oder ein
/// Fehler auftritt. Eine unsichere Zeitachse ist ein Fehler.
fn pump(source: &mut dyn Source, stop: &AtomicBool, wav: WavFile) -> Result<Summary, Error> {
    pump_with(source, stop, wav, store)
}

fn pump_with(
    source: &mut dyn Source,
    stop: &AtomicBool,
    mut wav: WavFile,
    mut write_batch: impl FnMut(&mut Timeline, &mut WavFile, Vec<Packet>) -> Result<(), Error> + Send,
) -> Result<Summary, Error> {
    let mut timeline = Timeline::new(wav::SAMPLE_RATE, source.start_time());
    let mut timing = CaptureTiming::default();
    let capture = std::thread::scope(|scope| {
        let (sender, receiver) = sync_channel::<PacketBatch>(256);
        let writer = std::thread::Builder::new()
            .name("process-loopback-writer".into())
            .spawn_scoped(scope, || {
                let mut previous_write = None;
                for batch in receiver {
                    let start = std::time::Instant::now();
                    let before_gaps = timeline.report().gaps;
                    write_batch(&mut timeline, &mut wav, batch.packets)?;
                    let ticks = (start.elapsed().as_nanos() / 100).min(u128::from(u64::MAX));
                    let write = ticks as u64;
                    timing.observe(
                        batch.read,
                        batch.between_reads,
                        write,
                        previous_write,
                        timeline.report().gaps > before_gaps,
                    );
                    previous_write = Some(write);
                }
                Ok::<(), Error>(())
            });
        let writer = writer.map_err(Error::Io)?;
        let mut previous_read_finished = None;
        let capture: Result<(EndReason, u64), Error> = (|| loop {
            let stopping = stop.load(Ordering::Acquire);
            let read_started = source.now();
            let between_reads = previous_read_finished
                .map(|previous| {
                    read_started
                        .checked_sub(previous)
                        .ok_or(Error::ClockWentBackwards)
                })
                .transpose()?;
            let step = if stopping {
                Step::Data(source.drain()?)
            } else {
                source.next()?
            };
            let read_finished = source.now();
            let read = read_finished
                .checked_sub(read_started)
                .ok_or(Error::ClockWentBackwards)?;
            previous_read_finished = Some(read_finished);
            let (packets, reason, end) = match step {
                Step::Data(packets) if stopping => {
                    (packets, Some(EndReason::Stopped), read_started)
                }
                Step::Data(packets) => (packets, None, read_finished),
                Step::TargetExited(packets) => {
                    (packets, Some(EndReason::TargetExited), read_finished)
                }
            };
            queue_batch(
                &sender,
                PacketBatch {
                    packets,
                    read,
                    between_reads,
                },
            )?;
            if let Some(reason) = reason {
                break Ok((reason, end));
            }
        })();
        drop(sender);
        let written = writer
            .join()
            .map_err(|_| Error::WriterPanicked)
            .and_then(|result| result);
        match (capture, written) {
            (Ok(result), Ok(())) => Ok(result),
            (Err(Error::WriterUnavailable), Err(writer)) | (Ok(_), Err(writer)) => Err(writer),
            (Err(capture), Err(writer)) => Err(Error::CaptureAndWriter {
                capture: Box::new(capture),
                writer: Box::new(writer),
            }),
            (Err(capture), Ok(())) => Err(capture),
        }
    });
    let outcome = (|| {
        let (reason, end) = capture?;
        for write in timeline.finish(end).map_err(Error::Timeline)? {
            apply(&mut wav, write)?;
        }
        Ok(reason)
    })();
    match outcome {
        Ok(reason) => {
            let partial = wav.temp_path().to_path_buf();
            match wav.publish() {
                Ok(frames) => Ok(Summary {
                    frames,
                    reason,
                    timeline: timeline.report(),
                    timing,
                }),
                Err(e) => Err(Error::Interrupted {
                    cause: Box::new(Error::Io(e)),
                    partial,
                }),
            }
        }
        Err(cause) => {
            let partial = wav.temp_path().to_path_buf();
            let cause = with_seal_result(cause, wav.seal());
            Err(Error::Interrupted {
                cause: Box::new(cause),
                partial,
            })
        }
    }
}

pub struct Recording {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<Summary, Error>>>,
    started: u64,
}

impl Recording {
    /// Startet erst nach ausdrücklichem Aufruf; kehrt zurück, wenn die
    /// Aufnahme läuft oder gescheitert ist. Ohne Erfolg entsteht keine Datei.
    pub fn start(pid: u32, destination: &Path) -> Result<Self, Error> {
        // Das Handle hält die PID fest, solange aufgenommen wird.
        let target = target::open_own(pid)?;
        if destination.symlink_metadata().is_ok() {
            return Err(Error::Io(io::Error::from(io::ErrorKind::AlreadyExists)));
        }
        let destination = destination.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ready, started) = sync_channel::<Result<u64, Error>>(1);
        let thread = std::thread::Builder::new()
            .name("process-loopback".into())
            .spawn(move || {
                let fail = |e: Error| {
                    let _ = ready.send(Err(e));
                    Err(Error::ActivationTimeout)
                };
                let _com = match wasapi::Com::start() {
                    Ok(com) => com,
                    Err(e) => return fail(e),
                };
                let mut source = match wasapi::LoopbackSource::open(target) {
                    Ok(source) => source,
                    Err(e) => return fail(e),
                };
                let wav = match WavFile::create(&destination) {
                    Ok(wav) => wav,
                    Err(e) => return fail(Error::Io(e)),
                };
                let _ = ready.send(Ok(source.start_time()));
                pump(&mut source, &flag, wav)
            })?;
        match started.recv() {
            Ok(Ok(started)) => Ok(Recording {
                stop,
                thread: Some(thread),
                started,
            }),
            other => {
                let joined = thread.join();
                match other {
                    Ok(Err(e)) => Err(e),
                    _ => match joined {
                        Err(panic) => std::panic::resume_unwind(panic),
                        Ok(result) => Err(result.err().unwrap_or(Error::ActivationTimeout)),
                    },
                }
            }
        }
    }

    /// Wahr, sobald die Aufnahme von selbst geendet hat.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn start_time(&self) -> u64 {
        self.started
    }

    pub fn stop(mut self) -> Result<Summary, Error> {
        self.stop.store(true, Ordering::Release);
        let thread = self
            .thread
            .take()
            .expect("nur stop und drop nehmen den Thread");
        thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            if let Ok(Err(e)) = thread.join() {
                eprintln!("Aufnahme verworfen: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::timeline::Flags;
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    #[test]
    fn timing_distinguishes_gap_cycles_from_other_cycles() {
        let mut timing = CaptureTiming::default();
        timing.observe(500, None, 300, None, false);
        timing.observe(400, Some(150), 50, Some(300), true);
        timing.observe(100, Some(900), 800, Some(50), false);
        timing.observe(600, Some(250), 70, Some(800), true);
        assert_eq!(
            timing,
            CaptureTiming {
                longest_read: 600,
                longest_between_reads: 900,
                longest_write: 800,
                gap_read: Some(600),
                gap_between_reads: Some(250),
                gap_previous_write: Some(800),
            }
        );
    }

    #[test]
    fn reports_capture_and_partial_seal_errors_together() {
        let error = Error::Interrupted {
            cause: Box::new(with_seal_result(
                Error::InvalidTarget(12),
                Err(io::Error::other("Schreibfehler")),
            )),
            partial: PathBuf::from("teil.wav"),
        };
        let message = error.to_string();
        assert!(message.contains("Zielprozess: 12"));
        assert!(message.contains("Schreibfehler"));
        assert!(message.contains("teil.wav"));
        assert!(matches!(
            with_seal_result(Error::InvalidTarget(12), Ok(())),
            Error::InvalidTarget(12)
        ));
    }

    #[test]
    fn full_or_disconnected_writer_queue_reports_an_error() {
        let (sender, receiver) = sync_channel(1);
        queue_batch(
            &sender,
            PacketBatch {
                packets: vec![],
                read: 0,
                between_reads: None,
            },
        )
        .unwrap();
        assert!(matches!(
            queue_batch(
                &sender,
                PacketBatch {
                    packets: vec![],
                    read: 0,
                    between_reads: None,
                }
            ),
            Err(Error::WriterQueueFull)
        ));
        drop(receiver);
        assert!(matches!(
            queue_batch(
                &sender,
                PacketBatch {
                    packets: vec![],
                    read: 0,
                    between_reads: None,
                }
            ),
            Err(Error::WriterUnavailable)
        ));
    }

    #[test]
    fn capture_continues_while_writer_is_blocked() {
        struct SourceWhileWriting {
            step: u8,
            writer_started: std::sync::mpsc::Receiver<()>,
            release_writer: std::sync::mpsc::Sender<()>,
        }

        impl Source for SourceWhileWriting {
            fn start_time(&self) -> u64 {
                START
            }
            fn now(&self) -> u64 {
                START + ticks(960)
            }
            fn next(&mut self) -> Result<Step, Error> {
                self.step += 1;
                if self.step == 1 {
                    return Ok(Step::Data(vec![packet(0, 480, 1)]));
                }
                self.writer_started
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .map_err(|error| Error::Io(io::Error::other(error)))?;
                self.release_writer
                    .send(())
                    .map_err(|error| Error::Io(io::Error::other(error)))?;
                Ok(Step::TargetExited(vec![packet(480, 480, 2)]))
            }
            fn drain(&mut self) -> Result<Vec<Packet>, Error> {
                Ok(Vec::new())
            }
        }

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut source = SourceWhileWriting {
            step: 0,
            writer_started: started_rx,
            release_writer: release_tx,
        };
        let dir = dir("writer-blocked");
        let path = dir.join("a.wav");
        let mut first = true;
        let result = pump_with(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            move |timeline, wav, packets| {
                if first {
                    first = false;
                    started_tx
                        .send(())
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                    release_rx
                        .recv_timeout(std::time::Duration::from_secs(2))
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                }
                store(timeline, wav, packets)
            },
        );
        assert_eq!(result.unwrap().frames, 960);
        let samples = left(&path);
        assert!(samples[..480].iter().all(|&value| value == 1));
        assert!(samples[480..].iter().all(|&value| value == 2));
        cleanup(&path);
    }

    #[test]
    fn writer_error_preserves_partial_without_publishing() {
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 480, 1)]))], 480);
        let dir = dir("writer-error");
        let path = dir.join("a.wav");
        let result = pump_with(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            |_, _, _| Err(Error::Io(io::Error::other("Schreibfehler"))),
        );
        let Err(Error::Interrupted { cause, partial }) = result else {
            panic!("Schreibfehler wurde nicht gemeldet");
        };
        assert!(cause.to_string().contains("Schreibfehler"));
        assert!(!path.exists());
        assert!(left(&partial).is_empty());
        cleanup(&path);
    }

    #[test]
    fn writer_panic_is_reported_without_publishing() {
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 480, 1)]))], 480);
        let dir = dir("writer-panic");
        let path = dir.join("a.wav");
        let result = pump_with(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            |_, _, _| panic!("simulierter Absturz"),
        );
        let Err(Error::Interrupted { cause, partial }) = result else {
            panic!("Absturz wurde nicht gemeldet");
        };
        assert!(matches!(*cause, Error::WriterPanicked));
        assert!(!path.exists());
        assert!(left(&partial).is_empty());
        cleanup(&path);
    }

    const START: u64 = 1_000_000_000;

    fn ticks(frames: u64) -> u64 {
        frames * 10_000_000 / u64::from(wav::SAMPLE_RATE)
    }

    /// Paket mit `frames` Frames des Werts `value` an Position `position`.
    fn packet(position: u64, frames: u32, value: i16) -> Packet {
        Packet {
            position,
            time: START + ticks(position),
            frames,
            flags: Flags::default(),
            samples: vec![value; frames as usize * 2],
        }
    }

    /// Synthetische Paketquelle mit eigener Uhr.
    struct Fake {
        steps: VecDeque<Result<Step, Error>>,
        tail: Vec<Packet>,
        /// Uhrzeit beim Stopp bzw. Zielende in Frames.
        end_frames: u64,
        stop_after: Option<Arc<AtomicBool>>,
        reads: Cell<u32>,
        times: Option<RefCell<VecDeque<u64>>>,
    }

    impl Fake {
        fn new(steps: Vec<Result<Step, Error>>, end_frames: u64) -> Self {
            Fake {
                steps: steps.into(),
                tail: Vec::new(),
                end_frames,
                stop_after: None,
                reads: Cell::new(0),
                times: None,
            }
        }
    }

    impl Source for Fake {
        fn start_time(&self) -> u64 {
            START
        }

        fn now(&self) -> u64 {
            self.reads.set(self.reads.get() + 1);
            if let Some(times) = &self.times {
                return times.borrow_mut().pop_front().expect("Testuhr erschöpft");
            }
            START + ticks(self.end_frames)
        }

        fn next(&mut self) -> Result<Step, Error> {
            let step = self.steps.pop_front().expect("Testfolge zu kurz");
            if self.steps.is_empty() {
                if let Some(flag) = &self.stop_after {
                    flag.store(true, Ordering::Release);
                }
            }
            step
        }

        fn drain(&mut self) -> Result<Vec<Packet>, Error> {
            Ok(std::mem::take(&mut self.tail))
        }
    }

    fn dir(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("audio-capture-{name}-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        path
    }

    fn entries(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    /// Linker Kanal; prüft dabei den WAV-Kopf.
    fn left(path: &Path) -> Vec<i16> {
        let bytes = std::fs::read(path).unwrap();
        let length = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
        assert_eq!(bytes[..44], wav::header(length));
        assert_eq!(bytes.len(), 44 + length as usize);
        bytes[44..]
            .chunks(4)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    fn run(mut source: Fake, stop_at_end: bool, name: &str) -> (Result<Summary, Error>, PathBuf) {
        let dir = dir(name);
        let path = dir.join("a.wav");
        let flag = Arc::new(AtomicBool::new(false));
        if stop_at_end {
            source.stop_after = Some(flag.clone());
        }
        let result = pump(&mut source, &flag, WavFile::create(&path).unwrap());
        (result, path)
    }

    fn cleanup(path: &Path) {
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn stop_writes_all_packets_and_remainder() {
        let mut source = Fake::new(
            vec![
                Ok(Step::Data(vec![packet(0, 100, 1)])),
                Ok(Step::Data(vec![packet(100, 100, 2)])),
            ],
            300,
        );
        source.tail = vec![packet(200, 100, 3)];
        let (result, path) = run(source, true, "stop");
        let summary = result.unwrap();
        assert_eq!(summary.frames, 300);
        assert_eq!(summary.reason, EndReason::Stopped);
        assert_eq!(summary.timeline, Report::default());
        let left = left(&path);
        assert_eq!((left[0], left[150], left[299]), (1, 2, 3));
        assert_eq!(entries(path.parent().unwrap()), 1);
        cleanup(&path);
    }

    #[test]
    fn target_exit_completes_file() {
        let source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 480, 7)]))], 480);
        let (result, path) = run(source, false, "exit");
        let summary = result.unwrap();
        assert_eq!(summary.reason, EndReason::TargetExited);
        assert_eq!(left(&path), vec![7; 480]);
        cleanup(&path);
    }

    /// Ausbleibende Pakete mitten in der Aufnahme: Die Datei behält die
    /// Zeitachse, die Lücke steht im Bericht.
    #[test]
    fn missing_packets_are_filled_at_the_right_place() {
        let source = Fake::new(
            vec![
                Ok(Step::Data(vec![packet(0, 480, 5)])),
                Ok(Step::Data(vec![])),
                Ok(Step::Data(vec![packet(480 + 9600, 480, 6)])),
            ],
            480 + 9600 + 480 + 100,
        );
        let (result, path) = run(source, true, "gap");
        let summary = result.unwrap();
        assert_eq!(summary.timeline.gaps, 1);
        assert_eq!(summary.timeline.gap_frames, 9600);
        assert_eq!(summary.timeline.gap_span, Some((480, 10080)));
        assert_eq!(summary.timeline.trailing, 100);
        let left = left(&path);
        assert_eq!(left.len(), 480 + 9600 + 480 + 100);
        assert!(left[..480].iter().all(|&v| v == 5));
        assert!(left[480..480 + 9600].iter().all(|&v| v == 0));
        assert!(left[480 + 9600..480 + 9600 + 480].iter().all(|&v| v == 6));
        cleanup(&path);
    }

    #[test]
    fn gap_reports_time_since_previous_packet_read() {
        let mut source = Fake::new(
            vec![
                Ok(Step::Data(vec![packet(0, 480, 1)])),
                Ok(Step::TargetExited(vec![packet(960, 480, 2)])),
            ],
            1440,
        );
        source.times = Some(RefCell::new(VecDeque::from([
            START,
            START + ticks(480),
            START + ticks(480) + 100,
            START + ticks(1440),
        ])));
        let (result, path) = run(source, false, "gap-between-reads");
        let summary = result.unwrap();
        assert_eq!(summary.timeline.gap_frames, 480);
        assert_eq!(summary.timing.longest_between_reads, 100);
        assert_eq!(summary.timing.gap_between_reads, Some(100));
        cleanup(&path);
    }

    #[test]
    fn backwards_clock_between_reads_never_publishes_a_finished_recording() {
        let mut source = Fake::new(vec![Ok(Step::Data(vec![packet(0, 480, 1)]))], 480);
        source.times = Some(RefCell::new(VecDeque::from([
            START,
            START + ticks(480),
            START + ticks(480) - 1,
        ])));
        let (result, path) = run(source, false, "backwards-between-reads");
        let Err(Error::Interrupted { cause, partial }) = result else {
            panic!("Rückwärtssprung zwischen Abholungen wurde nicht gemeldet");
        };
        assert!(matches!(*cause, Error::ClockWentBackwards));
        assert!(!path.exists());
        assert!(partial.exists());
        cleanup(&path);
    }

    /// Unsichere Zeitachse: sichtbarer Fehler, kein Ziel, Teildatei bleibt.
    #[test]
    fn unsafe_timeline_is_an_error_not_a_success() {
        let mut flagged = packet(480, 480, 1);
        flagged.flags.timestamp_error = true;
        let cases: Vec<(&str, Vec<Packet>, u64)> = vec![
            ("Zeitstempelfehler", vec![packet(0, 480, 1), flagged], 960),
            (
                "Überlappung",
                vec![packet(0, 480, 1), packet(240, 480, 1)],
                960,
            ),
            ("Ende unbestätigt", vec![packet(0, 480, 1)], 48_000),
            ("gar keine Pakete", vec![], 48_000),
        ];
        for (name, packets, end) in cases {
            let steps = packets
                .into_iter()
                .map(|p| Ok(Step::Data(vec![p])))
                .collect();
            let mut source = Fake::new(steps, end);
            source.steps.push_back(Ok(Step::Data(vec![])));
            let (result, path) = run(source, true, "unsafe");
            let Err(Error::Interrupted { cause, partial }) = &result else {
                panic!("{name}: {result:?}");
            };
            assert!(matches!(**cause, Error::Timeline(_)), "{name}: {cause}");
            assert!(!path.exists(), "{name}: Ziel darf nicht entstehen");
            left(partial);
            cleanup(&path);
        }
    }

    #[test]
    fn capture_error_keeps_valid_partial_and_no_destination() {
        let failure = Error::Capture("GetBuffer", windows::core::Error::empty());
        let source = Fake::new(
            vec![Ok(Step::Data(vec![packet(0, 10, 9)])), Err(failure)],
            10,
        );
        let (result, path) = run(source, false, "error");
        let Err(Error::Interrupted { partial, cause }) = result else {
            panic!("{result:?}");
        };
        assert!(matches!(*cause, Error::Capture("GetBuffer", _)));
        assert!(!path.exists());
        assert_eq!(left(&partial), vec![9; 10]);
        cleanup(&path);
    }

    #[test]
    fn backwards_clock_never_publishes_a_finished_recording() {
        struct BackwardsClock(Cell<bool>);
        impl Source for BackwardsClock {
            fn start_time(&self) -> u64 {
                START
            }
            fn now(&self) -> u64 {
                START - u64::from(self.0.replace(true))
            }
            fn next(&mut self) -> Result<Step, Error> {
                Ok(Step::Data(vec![packet(0, 480, 1)]))
            }
            fn drain(&mut self) -> Result<Vec<Packet>, Error> {
                Ok(Vec::new())
            }
        }
        let dir = dir("backwards-clock");
        let path = dir.join("a.wav");
        let result = pump(
            &mut BackwardsClock(Cell::new(false)),
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
        );
        assert!(matches!(
            result,
            Err(Error::Interrupted { cause, .. }) if matches!(*cause, Error::ClockWentBackwards)
        ));
        assert!(!path.exists());
        cleanup(&path);
    }

    #[test]
    fn destination_appearing_late_is_not_overwritten() {
        let dir = dir("late");
        let path = dir.join("a.wav");
        let wav = WavFile::create(&path).unwrap();
        std::fs::write(&path, b"fremd").unwrap();
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 10, 1)]))], 10);
        let result = pump(&mut source, &AtomicBool::new(false), wav);
        assert!(
            matches!(result, Err(Error::Interrupted { .. })),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"fremd");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Echter Aktivierungsfehler von Windows durch ungültige Parameter.
    #[test]
    fn activation_error_is_reported() {
        let result = std::thread::spawn(|| {
            let _com = wasapi::Com::start().unwrap();
            wasapi::activate_raw(99, std::process::id()).map(|_| ())
        })
        .join()
        .unwrap();
        assert!(matches!(result, Err(Error::Activation(_))), "{result:?}");
    }
}

/// Echte Lücken: Der Lesethread wird absichtlich angehalten, damit der
/// Windows-Puffer (200 ms) überläuft. Ziel ist der eigene Testprozess.
#[cfg(test)]
mod real_gaps {
    use super::*;
    use std::time::{Duration, Instant};

    struct Stalling {
        inner: wasapi::LoopbackSource,
        stalls: Vec<(Duration, Duration)>,
        began: Instant,
        packets: Vec<(u64, u32, timeline::Flags)>,
        first: Option<Vec<Packet>>,
        start: u64,
    }

    impl Stalling {
        fn start_with_first_packet(&mut self) {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                assert!(Instant::now() < deadline, "kein erstes Audiopaket");
                match self.inner.next().expect("erstes Audiopaket") {
                    Step::Data(packets) if !packets.is_empty() => {
                        self.start = packets[0].time;
                        self.first = Some(packets);
                        self.began = Instant::now();
                        break;
                    }
                    Step::Data(_) => {}
                    Step::TargetExited(_) => panic!("Testprozess beendet"),
                }
            }
        }

        fn log(&mut self, packets: &[Packet]) {
            for p in packets {
                self.packets.push((p.time, p.frames, p.flags));
            }
        }
    }

    impl Source for Stalling {
        fn start_time(&self) -> u64 {
            self.start
        }
        fn now(&self) -> u64 {
            self.inner.now()
        }
        fn next(&mut self) -> Result<Step, Error> {
            if let Some(packets) = self.first.take() {
                self.log(&packets);
                return Ok(Step::Data(packets));
            }
            if let Some(&(at, length)) = self.stalls.first() {
                if self.began.elapsed() >= at {
                    std::thread::sleep(length);
                    self.stalls.remove(0);
                }
            }
            let step = self.inner.next()?;
            {
                let (Step::Data(p) | Step::TargetExited(p)) = &step;
                self.log(p);
            }
            Ok(step)
        }
        fn drain(&mut self) -> Result<Vec<Packet>, Error> {
            let packets = self.inner.drain()?;
            self.log(&packets);
            Ok(packets)
        }
    }

    #[test]
    #[ignore = "Windows-Laufzeittest mit absichtlich verzögertem Schreibthread"]
    fn stalled_writer_does_not_stall_packet_reader() {
        let result = std::thread::spawn(|| {
            let _com = wasapi::Com::start().unwrap();
            let target = target::open_own(std::process::id()).unwrap();
            let inner = wasapi::LoopbackSource::open(target).unwrap();
            let mut source = Stalling {
                start: inner.start_time(),
                inner,
                stalls: Vec::new(),
                began: Instant::now(),
                packets: Vec::new(),
                first: None,
            };
            let dir = tempfile::tempdir().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let timer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                flag.store(true, Ordering::Release);
            });
            let mut stalled = false;
            let summary = pump_with(
                &mut source,
                &stop,
                WavFile::create(&dir.path().join("capture.wav")).unwrap(),
                |timeline, wav, packets| {
                    if !stalled && !packets.is_empty() {
                        stalled = true;
                        std::thread::sleep(Duration::from_millis(700));
                    }
                    store(timeline, wav, packets)
                },
            );
            timer.join().unwrap();
            (summary, source.packets, stalled)
        })
        .join()
        .unwrap();
        let (summary, packets, stalled) = result;
        let summary = summary.unwrap();
        let largest_step_ms = packets
            .windows(2)
            .map(|pair| (pair[1].0 - pair[0].0) / 10_000)
            .max()
            .unwrap_or(0);
        println!(
            "Schreiben maximal {:.3} ms; größter Paketabstand {largest_step_ms} ms; Lücken {:?}",
            summary.timing.longest_write as f64 / 10_000.0,
            summary.timeline
        );
        assert!(stalled);
        assert!(summary.timing.longest_write >= 7_000_000);
        assert!(
            largest_step_ms < 200,
            "Pakete wurden nicht rechtzeitig abgeholt"
        );
    }

    #[test]
    fn stalled_reader_produces_reported_gaps_and_correct_length() {
        let stalls = [(300, 150), (800, 600), (2000, 1500)];
        let result = std::thread::spawn(move || {
            let _com = wasapi::Com::start().unwrap();
            let target = target::open_own(std::process::id()).unwrap();
            let inner = wasapi::LoopbackSource::open(target).unwrap();
            let mut source = Stalling {
                start: inner.start_time(),
                inner,
                stalls: stalls
                    .iter()
                    .map(|&(a, l)| (Duration::from_millis(a), Duration::from_millis(l)))
                    .collect(),
                began: Instant::now(),
                packets: Vec::new(),
                first: None,
            };
            source.start_with_first_packet();
            let dir =
                std::env::temp_dir().join(format!("audio-capture-stall-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let timer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(5000));
                flag.store(true, Ordering::Release);
            });
            let clock = Instant::now();
            let summary = pump(
                &mut source,
                &stop,
                WavFile::create(&dir.join("a.wav")).unwrap(),
            );
            let elapsed = clock.elapsed().as_secs_f64();
            timer.join().unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            (summary, elapsed, source.packets)
        })
        .join()
        .unwrap();
        let (summary, elapsed, packets) = result;
        let mut steps = std::collections::BTreeMap::new();
        for pair in packets.windows(2) {
            let step = (pair[1].0 - pair[0].0) / 10_000;
            *steps.entry(step).or_insert(0) += 1;
        }
        let flagged: Vec<_> = packets
            .iter()
            .filter(|p| p.2 != timeline::Flags::default())
            .map(|p| p.2)
            .collect();
        println!("Pakete {}, Abstände in ms: {steps:?}", packets.len());
        println!("Pakete mit Flags: {flagged:?}");
        println!("Ergebnis: {summary:?}, Uhr {elapsed:.3} s");
        let summary = summary.expect("Aufnahme");
        let seconds = summary.frames as f64 / 48_000.0;
        println!(
            "WAV {seconds:.3} s, Abweichung {:+.1} ms",
            (seconds - elapsed) * 1000.0
        );
        assert!(
            (seconds - elapsed).abs() < 0.1,
            "Zeitachse verkürzt oder verlängert"
        );
        // Jeder Stau ergibt eine gemeldete Lücke; zusammen mindestens die
        // Hälfte der Stauzeit (gemessen wurde etwas weniger als die Stauzeit).
        assert!(summary.timeline.gaps >= 3, "{:?}", summary.timeline);
        assert!(
            summary
                .timing
                .gap_read
                .is_some_and(|ticks| ticks >= 6_000_000),
            "{:?}",
            summary.timing
        );
        let stalled: u64 = stalls.iter().map(|&(_, l)| l).sum();
        assert!(summary.timeline.gap_frames * 1000 / 48_000 >= stalled / 2);
    }
}
