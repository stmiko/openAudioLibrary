//! Aufnahme der Audioausgabe **eines eigenen Prozessbaums** über den
//! dokumentierten Windows-Prozess-Loopback.
//!
//! Das Ziel muss der aufrufende Prozess selbst oder einer seiner Nachfahren
//! sein. Es gibt keinen Weg zum Systemmix: Dieses Modul öffnet keinen
//! Audio-Endpunkt und verwendet nur `INCLUDE_TARGET_PROCESS_TREE`.

pub mod levels;
pub mod target;
pub mod timeline;
mod wasapi;
pub mod wav;

#[cfg(test)]
mod runtime_tests;

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;

use timeline::{Packet, Timeline, Write};
use wav::WavFile;

pub use levels::Level;
pub use timeline::{Gap, Report, TimelineError};

/// Lücken, die der Schreibthread während der Aufnahme meldet und die ein
/// anderer Thread abholt.
type GapFeed = Arc<std::sync::Mutex<Vec<Gap>>>;
pub use wasapi::now as clock_now;
pub use wav::{SealedWav, CHANNELS, SAMPLE_RATE};

/// Warum eine Aufnahme endete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// Auf Anforderung über [`Recording::stop`] oder `Drop`.
    Stopped,
    /// Der Zielprozess hat sich beendet.
    TargetExited,
}

/// Kennzahlen einer abgeschlossenen Aufnahme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Länge der Datei in Frames.
    pub frames: u64,
    /// Grund für das Ende.
    pub reason: EndReason,
    /// Ergänzte Stille und gemeldete Störungen. Ungleich null heißt: Die Datei
    /// ist zeitgetreu, enthält aber eingefügte Nullframes.
    pub timeline: Report,
    /// Laufzeiten der Abholung und des Schreibens.
    pub timing: CaptureTiming,
    /// Größe des Aufnahmepuffers, die Windows tatsächlich vergeben hat.
    pub buffer_frames: Option<u32>,
    /// Anmeldung des Aufnahmethreads beim Multimedia Class Scheduler.
    pub mmcss: Mmcss,
}

/// Ergebnis der Anmeldung des Aufnahmethreads als „Pro Audio“ beim
/// Multimedia Class Scheduler Service (MMCSS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mmcss {
    /// Keine Anmeldung versucht, etwa bei Testquellen.
    #[default]
    NotTried,
    /// Angemeldet; `task_index` ist die von Windows vergebene Aufgabennummer.
    Registered { task_index: u32 },
    /// Abgelehnt mit dem gemeldeten HRESULT.
    Failed { code: i32 },
}

/// Abgeschlossene Aufnahme, die noch nicht unter ihrem Zielnamen liegt.
#[derive(Debug)]
pub struct Captured {
    /// Kennzahlen der Aufnahme.
    pub summary: Summary,
    /// Die versiegelte Datei; ohne Veröffentlichung wird sie entfernt.
    pub wav: SealedWav,
}

/// Laufzeiten in 100-ns-Einheiten, gemessen auf der Aufnahmeuhr.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaptureTiming {
    /// Längste Paketabholung.
    pub longest_read: u64,
    /// Längste Zeit zwischen zwei Abholungen.
    pub longest_between_reads: u64,
    /// Längstes Schreiben eines Pakethaufens.
    pub longest_write: u64,
    /// Längstes Warten auf das Ereignis, auch bei Abholungen ohne Pakete.
    pub longest_wait: u64,
    /// Längstes Paketlesen nach dem Warten, auch ohne Pakete.
    pub longest_packet_read: u64,
    /// Wie oft das Warten länger als [`LATE_WAIT`] dauerte.
    pub late_waits: u32,
    /// Längste Abholung, nach der eine Lücke entstand.
    pub gap_read: Option<u64>,
    /// Längste Zeit seit der vorigen Abholung bei einer Lücke.
    pub gap_between_reads: Option<u64>,
    /// Längstes vorangehendes Schreiben bei einer Lücke.
    pub gap_previous_write: Option<u64>,
    /// Längstes Warten auf das Ereignis bei einer Lücke.
    pub gap_wait: Option<u64>,
    /// Längstes Paketlesen nach dem Warten bei einer Lücke.
    pub gap_packet_read: Option<u64>,
    /// Warten auf das Ereignis vor den ersten Abholungen mit Lücke, in
    /// Reihenfolge. Eine Abholung kann mehrere Lücken enthalten.
    pub gap_waits: [Option<u64>; timeline::LISTED_GAPS],
}

/// Ab dieser Wartezeit (70 ms in 100-ns-Einheiten) kam der Aufnahmethread zu
/// spät wieder an die Reihe: Das Warten endet nach 50 ms, dazu kommt
/// höchstens ein Takt des Windows-Zeitgebers (15,6 ms).
pub const LATE_WAIT: u64 = 700_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadTiming {
    wait: u64,
    packets: u64,
}

impl CaptureTiming {
    fn observe(
        &mut self,
        read: u64,
        between_reads: Option<u64>,
        write: u64,
        previous_write: Option<u64>,
        has_gap: bool,
        read_timing: Option<ReadTiming>,
    ) {
        self.longest_read = self.longest_read.max(read);
        if let Some(read_timing) = read_timing {
            self.longest_wait = self.longest_wait.max(read_timing.wait);
            self.longest_packet_read = self.longest_packet_read.max(read_timing.packets);
            self.late_waits += u32::from(read_timing.wait > LATE_WAIT);
        }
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
            if let Some(read_timing) = read_timing {
                if let Some(slot) = self.gap_waits.iter_mut().find(|wait| wait.is_none()) {
                    *slot = Some(read_timing.wait);
                }
                self.gap_wait = Some(
                    self.gap_wait
                        .map_or(read_timing.wait, |current| current.max(read_timing.wait)),
                );
                self.gap_packet_read =
                    Some(self.gap_packet_read.map_or(read_timing.packets, |current| {
                        current.max(read_timing.packets)
                    }));
            }
            if let Some(previous) = previous_write {
                self.gap_previous_write = Some(
                    self.gap_previous_write
                        .map_or(previous, |current| current.max(previous)),
                );
            }
        }
    }
}

/// Fehler der Prozessaufnahme. Bei jedem Fehler nach dem Anlegen der Datei
/// ist die Teildatei schon entfernt, außer bei [`Error::Leftover`].
#[derive(Debug)]
pub enum Error {
    /// PID 0 oder kein laufender, zugänglicher Prozess.
    InvalidTarget(u32),
    /// Das Ziel gehört nicht zum eigenen Prozessbaum.
    ForeignTarget(u32),
    /// `ActivateAudioInterfaceAsync` oder sein Ergebnis meldet einen Fehler.
    Activation(windows::core::Error),
    /// Die Aktivierung meldet sich nicht innerhalb von 10 s.
    ActivationTimeout,
    /// Nach dem Start kam innerhalb der Wartezeit kein einziges Paket.
    NoFirstPacket,
    /// Ein WASAPI-Schritt ist gescheitert.
    Capture(&'static str, windows::core::Error),
    /// Dateifehler.
    Io(io::Error),
    /// Die Zeitachse ist nicht widerspruchsfrei; die Datei wäre nicht zeitgetreu.
    Timeline(TimelineError),
    /// Die Aufnahmeuhr lief rückwärts.
    ClockWentBackwards,
    /// Der Rückstau vor dem Schreibthread ist voll.
    WriterQueueFull {
        /// Laufzeiten bis dahin, wenn bekannt.
        timing: Option<Box<CaptureTiming>>,
    },
    /// Der Schreibthread hat schon geendet.
    WriterUnavailable,
    /// Der Schreibthread ist abgestürzt.
    WriterPanicked,
    /// Der Aufnahmethread ist abgestürzt.
    CapturePanicked,
    /// Die Aufnahme wurde schon beendet.
    AlreadyFinished,
    /// Fehler beim Lesen und beim Schreiben zugleich.
    CaptureAndWriter {
        /// Fehler der Abholung.
        capture: Box<Error>,
        /// Fehler des Schreibthreads.
        writer: Box<Error>,
    },
    /// Die Aufnahme brach ab und ihre Teildatei ließ sich nicht entfernen.
    Leftover {
        /// Grund des Abbruchs.
        cause: Box<Error>,
        /// Verbliebene Teildatei.
        partial: PathBuf,
        /// Fehler beim Entfernen.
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
            Error::NoFirstPacket => {
                write!(f, "Audio-Engine liefert nach dem Start keine Pakete")
            }
            Error::Capture(step, e) => write!(f, "{step} fehlgeschlagen: {e}"),
            Error::Io(e) => write!(f, "Dateifehler: {e}"),
            Error::Timeline(e) => write!(f, "Zeitachse unsicher: {e}"),
            Error::ClockWentBackwards => write!(f, "Aufnahmeuhr ist rückwärts gelaufen"),
            Error::WriterQueueFull { timing } => {
                write!(f, "Schreibpuffer der Prozessaufnahme ist voll")?;
                if let Some(timing) = timing {
                    let milliseconds =
                        |ticks: u64| format!("{}.{:03}", ticks / 10_000, ticks % 10_000 / 10);
                    write!(
                        f,
                        " (längste erfasste Paketabholung {} ms, längste Zeit zwischen Abholungen {} ms, längstes erfolgreiches Schreiben {} ms; einschließlich Verarbeitung bereits eingereihter Pakete)",
                        milliseconds(timing.longest_read),
                        milliseconds(timing.longest_between_reads),
                        milliseconds(timing.longest_write)
                    )?;
                }
                Ok(())
            }
            Error::WriterUnavailable => write!(f, "Schreibthread der Prozessaufnahme ist beendet"),
            Error::WriterPanicked => write!(f, "Schreibthread der Prozessaufnahme ist abgestürzt"),
            Error::CapturePanicked => write!(f, "Aufnahmethread ist abgestürzt"),
            Error::AlreadyFinished => write!(f, "Aufnahme ist bereits beendet"),
            Error::CaptureAndWriter { capture, writer } => {
                write!(f, "{capture}; zusätzlich Schreibfehler: {writer}")
            }
            Error::Leftover {
                cause,
                partial,
                error,
            } => write!(
                f,
                "{cause}; Teildatei {} konnte nicht entfernt werden: {error}",
                partial.display()
            ),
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
    fn read_timing(&self) -> Option<ReadTiming> {
        None
    }
    /// Tatsächliche Puffergröße in Frames, sofern bekannt.
    fn buffer_frames(&self) -> Option<u32> {
        None
    }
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

/// Verwirft die Teildatei nach einem Abbruch; was sich nicht entfernen
/// lässt, steht im Fehler.
fn discard_after(cause: Error, wav: WavFile) -> Error {
    let partial = wav.temp_path().to_path_buf();
    match wav.discard() {
        Ok(()) => cause,
        Err(error) => Error::Leftover {
            cause: Box::new(cause),
            partial,
            error,
        },
    }
}

struct PacketBatch {
    packets: Vec<Packet>,
    read: u64,
    between_reads: Option<u64>,
    read_timing: Option<ReadTiming>,
}

const MAX_DEFERRED_BATCHES: usize = 8192;
const MAX_DEFERRED_SAMPLES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Deferred {
    batches: VecDeque<PacketBatch>,
    samples: usize,
}

fn sample_count(batch: &PacketBatch) -> Result<usize, Error> {
    batch.packets.iter().try_fold(0usize, |total, packet| {
        if !packet.flags.silent && packet.samples.len() != packet.frames as usize * 2 {
            return Err(Error::Timeline(TimelineError::SampleCount {
                frames: packet.frames,
                samples: packet.samples.len(),
            }));
        }
        total
            .checked_add(packet.samples.len())
            .ok_or(Error::WriterQueueFull { timing: None })
    })
}

fn flush_deferred(sender: &SyncSender<PacketBatch>, deferred: &mut Deferred) -> Result<(), Error> {
    while let Some(batch) = deferred.batches.pop_front() {
        let samples = sample_count(&batch)?;
        match sender.try_send(batch) {
            Ok(()) => deferred.samples -= samples,
            Err(TrySendError::Full(batch)) => {
                deferred.batches.push_front(batch);
                break;
            }
            Err(TrySendError::Disconnected(_)) => return Err(Error::WriterUnavailable),
        }
    }
    Ok(())
}

fn queue_batch(
    sender: &SyncSender<PacketBatch>,
    deferred: &mut Deferred,
    mut batch: PacketBatch,
) -> Result<(), Error> {
    let samples = sample_count(&batch)?;
    if deferred.batches.is_empty() {
        batch = match sender.try_send(batch) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Full(batch)) => batch,
            Err(TrySendError::Disconnected(_)) => return Err(Error::WriterUnavailable),
        };
    }
    let total = deferred
        .samples
        .checked_add(samples)
        .ok_or(Error::WriterQueueFull { timing: None })?;
    if deferred.batches.len() >= MAX_DEFERRED_BATCHES || total > MAX_DEFERRED_SAMPLES {
        return Err(Error::WriterQueueFull { timing: None });
    }
    deferred.batches.push_back(batch);
    deferred.samples = total;
    Ok(())
}

fn with_queue_timing(cause: Error, timing: CaptureTiming) -> Error {
    match cause {
        Error::WriterQueueFull { .. } => Error::WriterQueueFull {
            timing: Some(Box::new(timing)),
        },
        Error::CaptureAndWriter { capture, writer } => Error::CaptureAndWriter {
            capture: Box::new(with_queue_timing(*capture, timing)),
            writer,
        },
        other => other,
    }
}

/// Schreibt Pakete zeitgetreu, bis gestoppt wird, das Ziel endet oder ein
/// Fehler auftritt. Eine unsichere Zeitachse ist ein Fehler. Bei Erfolg ist
/// die Datei versiegelt, aber nicht veröffentlicht; bei einem Fehler ist sie
/// entfernt.
#[cfg(test)]
fn pump(source: &mut dyn Source, stop: &AtomicBool, wav: WavFile) -> Result<Captured, Error> {
    pump_with(source, stop, wav, store)
}

#[cfg(test)]
fn pump_with(
    source: &mut dyn Source,
    stop: &AtomicBool,
    wav: WavFile,
    write_batch: impl FnMut(&mut Timeline, &mut WavFile, Vec<Packet>) -> Result<(), Error> + Send,
) -> Result<Captured, Error> {
    pump_reporting(source, stop, wav, &GapFeed::default(), write_batch)
}

/// Wie [`pump_with`]; jede ergänzte Lücke kommt zusätzlich sofort in `gaps`.
fn pump_reporting(
    source: &mut dyn Source,
    stop: &AtomicBool,
    mut wav: WavFile,
    gaps: &GapFeed,
    mut write_batch: impl FnMut(&mut Timeline, &mut WavFile, Vec<Packet>) -> Result<(), Error> + Send,
) -> Result<Captured, Error> {
    let mut timeline = Timeline::new(wav::SAMPLE_RATE, source.start_time());
    let buffer_frames = source.buffer_frames();
    let mut timing = CaptureTiming::default();
    let mut empty_timing = CaptureTiming::default();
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
                    let new_gaps = timeline.take_new_gaps();
                    if !new_gaps.is_empty() {
                        // Ein vergifteter Mutex heißt nur, dass ein Leser
                        // abgestürzt ist; die Liste selbst bleibt gültig.
                        let mut feed = gaps.lock().unwrap_or_else(|e| e.into_inner());
                        let room = timeline::NEW_GAPS_LIMIT.saturating_sub(feed.len());
                        feed.extend(new_gaps.into_iter().take(room));
                    }
                    let ticks = (start.elapsed().as_nanos() / 100).min(u128::from(u64::MAX));
                    let write = ticks as u64;
                    timing.observe(
                        batch.read,
                        batch.between_reads,
                        write,
                        previous_write,
                        timeline.report().gaps > before_gaps,
                        batch.read_timing,
                    );
                    previous_write = Some(write);
                }
                Ok::<(), Error>(())
            });
        let writer = writer.map_err(Error::Io)?;
        let mut previous_read_finished = None;
        let mut deferred = Deferred::default();
        let capture: Result<(EndReason, u64), Error> = (|| loop {
            if writer.is_finished() {
                return Err(Error::WriterUnavailable);
            }
            flush_deferred(&sender, &mut deferred)?;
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
            let read_timing = source.read_timing();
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
            flush_deferred(&sender, &mut deferred)?;
            if packets.is_empty() {
                empty_timing.observe(read, between_reads, 0, None, false, read_timing);
            } else {
                queue_batch(
                    &sender,
                    &mut deferred,
                    PacketBatch {
                        packets,
                        read,
                        between_reads,
                        read_timing,
                    },
                )?;
            }
            if let Some(reason) = reason {
                break Ok((reason, end));
            }
        })();
        let flushed = deferred
            .batches
            .drain(..)
            .try_for_each(|batch| sender.send(batch).map_err(|_| Error::WriterUnavailable));
        let capture = match (capture, flushed) {
            (Ok(result), Ok(())) => Ok(result),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        };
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
    timing.longest_read = timing.longest_read.max(empty_timing.longest_read);
    timing.longest_between_reads = timing
        .longest_between_reads
        .max(empty_timing.longest_between_reads);
    timing.longest_wait = timing.longest_wait.max(empty_timing.longest_wait);
    timing.longest_packet_read = timing
        .longest_packet_read
        .max(empty_timing.longest_packet_read);
    timing.late_waits += empty_timing.late_waits;
    let outcome = (|| {
        let (reason, end) = capture?;
        for write in timeline.finish(end).map_err(Error::Timeline)? {
            apply(&mut wav, write)?;
        }
        Ok(reason)
    })();
    match outcome {
        Ok(reason) => {
            let wav = wav.finish()?;
            Ok(Captured {
                summary: Summary {
                    frames: wav.frames(),
                    reason,
                    timeline: timeline.report(),
                    timing,
                    buffer_frames,
                    mmcss: Mmcss::NotTried,
                },
                wav,
            })
        }
        Err(cause) => Err(discard_after(with_queue_timing(cause, timing), wav)),
    }
}

/// Laufende Aufnahme eines eigenen Prozessbaums in einem eigenen Thread.
pub struct Recording {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<Captured, Error>>>,
    started: u64,
    gaps: GapFeed,
    levels: levels::LevelFeed,
}

impl Recording {
    /// Startet erst nach ausdrücklichem Aufruf; kehrt zurück, wenn die
    /// Aufnahme läuft oder gescheitert ist. Ohne Erfolg entsteht keine Datei.
    ///
    /// # Errors
    ///
    /// Fremdes oder ungültiges Ziel, vorhandenes Ziel, Aktivierungs- und
    /// Dateifehler, Absturz des Aufnahmethreads.
    pub fn start(pid: u32, destination: &Path) -> Result<Self, Error> {
        // Das Handle hält die PID fest, solange aufgenommen wird.
        let target = target::open_own(pid)?;
        if destination.symlink_metadata().is_ok() {
            return Err(Error::Io(io::Error::from(io::ErrorKind::AlreadyExists)));
        }
        let destination = destination.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let gaps = GapFeed::default();
        let feed = gaps.clone();
        let levels = levels::LevelFeed::default();
        let level_feed = levels.clone();
        let (ready, started) = sync_channel::<Result<u64, Error>>(1);
        let thread = std::thread::Builder::new()
            .name("process-loopback".into())
            .spawn(move || {
                let fail = |e: Error| {
                    let _ = ready.send(Err(e));
                    Err(Error::ActivationTimeout)
                };
                // Bevorzugte Rechenzeit, damit das Abholen der Pakete nicht
                // hinter anderer Arbeit zurückbleibt; die Anmeldung gilt bis
                // zum Ende dieses Threads.
                let (_priority, mmcss) = wasapi::ProAudio::register();
                let _com = match wasapi::Com::start() {
                    Ok(com) => com,
                    Err(e) => return fail(e),
                };
                let mut source = match wasapi::LoopbackSource::open(target) {
                    Ok(source) => source,
                    Err(e) => return fail(e),
                };
                let mut wav = match WavFile::create(&destination) {
                    Ok(wav) => wav,
                    Err(e) => return fail(Error::Io(e)),
                };
                wav.measure(level_feed);
                let _ = ready.send(Ok(source.start_time()));
                pump_reporting(&mut source, &flag, wav, &feed, store).map(|mut captured| {
                    captured.summary.mmcss = mmcss;
                    captured
                })
            })?;
        match started.recv() {
            Ok(Ok(started)) => Ok(Recording {
                stop,
                thread: Some(thread),
                started,
                gaps,
                levels,
            }),
            other => {
                let joined = thread.join();
                match other {
                    Ok(Err(e)) => Err(e),
                    _ => match joined {
                        Err(_) => Err(Error::CapturePanicked),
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

    /// Zeitstempel des ersten Pakets (100 ns, Basis `QueryPerformanceCounter`).
    pub fn start_time(&self) -> u64 {
        self.started
    }

    /// Lücken, die seit dem letzten Aufruf ergänzt wurden. Jede Lücke wird
    /// einmal geliefert; die Kennzahlen am Ende zählen trotzdem alle.
    pub fn take_gaps(&self) -> Vec<Gap> {
        std::mem::take(&mut *self.gaps.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Pegelblöcke, die seit dem letzten Aufruf geschrieben wurden.
    pub fn take_levels(&self) -> Vec<Level> {
        std::mem::take(&mut *self.levels.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Beendet die Aufnahme und liefert die versiegelte, nicht
    /// veröffentlichte Datei.
    ///
    /// # Errors
    ///
    /// Jeder Aufnahme- oder Dateifehler und ein Absturz des
    /// Aufnahmethreads; die Teildatei ist dann entfernt, außer bei
    /// [`Error::Leftover`] oder einem Absturz.
    pub fn stop(mut self) -> Result<Captured, Error> {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return Err(Error::AlreadyFinished);
        };
        thread.join().map_err(|_| Error::CapturePanicked)?
    }
}

impl Drop for Recording {
    /// Eine nicht mit `stop` beendete Aufnahme wird verworfen; ihre Datei
    /// wird nicht veröffentlicht.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let message = match thread.join() {
            Ok(Ok(captured)) => match captured.wav.discard() {
                Ok(()) => "Aufnahme verworfen; die Datei wurde entfernt".to_owned(),
                Err(error) => format!("Aufnahme verworfen; Datei nicht entfernt: {error}"),
            },
            Ok(Err(error)) => format!("Aufnahme verworfen: {error}"),
            Err(_) => {
                "Aufnahmethread ist abgestürzt; eine Teildatei (.part) kann verbleiben".to_owned()
            }
        };
        crate::app_log::info(crate::app_log::Area::Recording, message);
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
        timing.observe(500, None, 300, None, false, None);
        timing.observe(
            400,
            Some(150),
            50,
            Some(300),
            true,
            Some(ReadTiming {
                wait: 220,
                packets: 70,
            }),
        );
        timing.observe(
            100,
            Some(900),
            800,
            Some(50),
            false,
            Some(ReadTiming {
                wait: 900,
                packets: 900,
            }),
        );
        timing.observe(
            600,
            Some(250),
            70,
            Some(800),
            true,
            Some(ReadTiming {
                wait: 100,
                packets: 300,
            }),
        );
        assert_eq!(
            timing,
            CaptureTiming {
                longest_read: 600,
                longest_between_reads: 900,
                longest_write: 800,
                longest_wait: 900,
                longest_packet_read: 900,
                late_waits: 0,
                gap_read: Some(600),
                gap_between_reads: Some(250),
                gap_previous_write: Some(800),
                gap_wait: Some(220),
                gap_packet_read: Some(300),
                gap_waits: [Some(220), Some(100), None, None, None, None, None, None],
            }
        );
    }

    /// Veröffentlicht eine gelungene Testaufnahme und liefert ihre Kennzahlen.
    fn published(result: Result<Captured, Error>) -> Result<Summary, Error> {
        result.map(|captured| {
            captured.wav.publish().unwrap();
            captured.summary
        })
    }

    #[test]
    fn leftover_partial_is_named_with_its_cause() {
        let error = Error::Leftover {
            cause: Box::new(Error::InvalidTarget(12)),
            partial: PathBuf::from("teil.wav.part"),
            error: io::Error::other("gesperrt"),
        };
        let message = error.to_string();
        assert!(message.contains("Zielprozess: 12"));
        assert!(message.contains("teil.wav.part"));
        assert!(message.contains("gesperrt"));
    }

    #[test]
    fn discarding_after_an_error_removes_the_partial_file() {
        let dir = dir("discard");
        let path = dir.join("a.wav");
        let mut wav = WavFile::create(&path).unwrap();
        wav.write(&[1, 2]).unwrap();
        let cause = discard_after(Error::ClockWentBackwards, wav);
        assert!(matches!(cause, Error::ClockWentBackwards));
        assert_eq!(entries(&dir), 0);
        cleanup(&path);
    }

    #[test]
    fn full_queue_preserves_packets_and_reports_disconnection() {
        let (sender, receiver) = sync_channel(1);
        let mut deferred = Deferred::default();
        queue_batch(
            &sender,
            &mut deferred,
            PacketBatch {
                packets: vec![packet(0, 480, 1)],
                read: 0,
                between_reads: None,
                read_timing: None,
            },
        )
        .unwrap();
        queue_batch(
            &sender,
            &mut deferred,
            PacketBatch {
                packets: vec![packet(480, 480, 2)],
                read: 0,
                between_reads: None,
                read_timing: None,
            },
        )
        .unwrap();
        assert_eq!(deferred.samples, 960);
        assert_eq!(
            deferred.batches.front().unwrap().packets[0].samples,
            vec![2; 960]
        );
        assert!(!receiver.recv().unwrap().packets[0].flags.silent);
        flush_deferred(&sender, &mut deferred).unwrap();
        assert_eq!(deferred.samples, 0);
        assert_eq!(receiver.recv().unwrap().packets[0].samples, vec![2; 960]);
        drop(receiver);
        assert!(matches!(
            queue_batch(
                &sender,
                &mut deferred,
                PacketBatch {
                    packets: vec![],
                    read: 0,
                    between_reads: None,
                    read_timing: None,
                },
            ),
            Err(Error::WriterUnavailable)
        ));
    }

    #[test]
    fn overloaded_queue_rejects_malformed_samples() {
        let (sender, _receiver) = sync_channel(0);
        let mut malformed = packet(0, 480, 1);
        malformed.samples.pop();
        let result = queue_batch(
            &sender,
            &mut Deferred::default(),
            PacketBatch {
                packets: vec![malformed],
                read: 0,
                between_reads: None,
                read_timing: None,
            },
        );
        assert!(matches!(
            result,
            Err(Error::Timeline(TimelineError::SampleCount { .. }))
        ));
    }

    #[test]
    fn saturated_writer_preserves_timeline_and_resumes_audio() {
        struct SaturatedSource {
            step: u64,
            writer_started: std::sync::mpsc::Receiver<()>,
            release_writer: std::sync::mpsc::Sender<()>,
            writer_caught_up: std::sync::mpsc::Receiver<()>,
        }

        impl Source for SaturatedSource {
            fn start_time(&self) -> u64 {
                START
            }
            fn now(&self) -> u64 {
                START + ticks(2200 * 480)
            }
            fn next(&mut self) -> Result<Step, Error> {
                self.step += 1;
                if self.step == 2 {
                    self.writer_started
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                }
                if self.step == 2198 {
                    self.release_writer
                        .send(())
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                    self.writer_caught_up
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                }
                let packet = packet((self.step - 1) * 480, 480, 7);
                if self.step == 2200 {
                    Ok(Step::TargetExited(vec![packet]))
                } else {
                    Ok(Step::Data(vec![packet]))
                }
            }
            fn drain(&mut self) -> Result<Vec<Packet>, Error> {
                Ok(Vec::new())
            }
        }

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (caught_tx, caught_rx) = std::sync::mpsc::channel();
        let mut source = SaturatedSource {
            step: 0,
            writer_started: started_rx,
            release_writer: release_tx,
            writer_caught_up: caught_rx,
        };
        let dir = dir("writer-saturated");
        let path = dir.join("a.wav");
        let mut batches = 0;
        let result = pump_with(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            move |timeline, wav, packets| {
                batches += 1;
                if batches == 1 {
                    started_tx
                        .send(())
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                    release_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                }
                store(timeline, wav, packets)?;
                if batches == 257 {
                    caught_tx
                        .send(())
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                }
                Ok(())
            },
        );
        let result = published(result).unwrap();
        let samples = left(&path);
        assert_eq!(result.frames, 2200 * 480);
        assert!(samples.iter().all(|&value| value == 7));
        cleanup(&path);
    }

    #[test]
    fn deferred_sample_limit_reports_overflow_without_dropping_queued_audio() {
        let (sender, _receiver) = sync_channel(0);
        let mut deferred = Deferred::default();
        queue_batch(
            &sender,
            &mut deferred,
            PacketBatch {
                packets: vec![packet(0, (MAX_DEFERRED_SAMPLES / 2) as u32, 7)],
                read: 0,
                between_reads: None,
                read_timing: None,
            },
        )
        .unwrap();
        let result = queue_batch(
            &sender,
            &mut deferred,
            PacketBatch {
                packets: vec![packet(0, 480, 1)],
                read: 0,
                between_reads: None,
                read_timing: None,
            },
        );
        assert!(matches!(result, Err(Error::WriterQueueFull { .. })));
        assert_eq!(deferred.batches.len(), 1);
        assert_eq!(deferred.batches.front().unwrap().packets[0].samples[0], 7);
        assert_eq!(deferred.samples, MAX_DEFERRED_SAMPLES);
    }

    #[test]
    fn full_queue_reports_timing_even_with_a_writer_error() {
        let timing = CaptureTiming {
            longest_read: 12_500,
            longest_between_reads: 20_000,
            longest_write: 25_000,
            ..CaptureTiming::default()
        };
        let cause = Error::CaptureAndWriter {
            capture: Box::new(Error::WriterQueueFull { timing: None }),
            writer: Box::new(Error::Io(io::Error::other("Schreibfehler"))),
        };
        let message = with_queue_timing(cause, timing).to_string();
        assert!(message.contains("Paketabholung 1.250 ms"));
        assert!(message.contains("Abholungen 2.000 ms"));
        assert!(message.contains("Schreiben 2.500 ms"));
        assert!(message.contains("Schreibfehler"));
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
        assert_eq!(published(result).unwrap().frames, 960);
        let samples = left(&path);
        assert!(samples[..480].iter().all(|&value| value == 1));
        assert!(samples[480..].iter().all(|&value| value == 2));
        cleanup(&path);
    }

    #[test]
    fn empty_reads_do_not_exhaust_the_writer_queue() {
        struct SourceWithEmptyReads {
            step: usize,
            writer_started: std::sync::mpsc::Receiver<()>,
            release_writer: std::sync::mpsc::Sender<()>,
        }

        impl Source for SourceWithEmptyReads {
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
                if self.step == 2 {
                    self.writer_started
                        .recv_timeout(std::time::Duration::from_secs(2))
                        .map_err(|error| Error::Io(io::Error::other(error)))?;
                }
                if self.step <= 301 {
                    return Ok(Step::Data(Vec::new()));
                }
                self.release_writer
                    .send(())
                    .map_err(|error| Error::Io(io::Error::other(error)))?;
                Ok(Step::TargetExited(vec![packet(480, 480, 2)]))
            }
            fn read_timing(&self) -> Option<ReadTiming> {
                // Nur eine Abholung ohne Pakete wartet zu lange.
                (self.step == 5).then_some(ReadTiming {
                    wait: LATE_WAIT + 1,
                    packets: 7,
                })
            }
            fn drain(&mut self) -> Result<Vec<Packet>, Error> {
                Ok(Vec::new())
            }
        }

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut source = SourceWithEmptyReads {
            step: 0,
            writer_started: started_rx,
            release_writer: release_tx,
        };
        let dir = dir("writer-empty-reads");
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
        let summary = match published(result) {
            Ok(summary) => summary,
            Err(error) => {
                cleanup(&path);
                panic!("{error}");
            }
        };
        assert_eq!(summary.timing.longest_wait, LATE_WAIT + 1);
        assert_eq!(summary.timing.longest_packet_read, 7);
        assert_eq!(summary.timing.late_waits, 1);
        assert_eq!(summary.frames, 960);
        let samples = left(&path);
        assert!(samples[..480].iter().all(|&value| value == 1));
        assert!(samples[480..].iter().all(|&value| value == 2));
        cleanup(&path);
    }

    #[test]
    fn writer_error_removes_the_partial_file() {
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 480, 1)]))], 480);
        let dir = dir("writer-error");
        let path = dir.join("a.wav");
        let result = pump_with(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            |_, _, _| Err(Error::Io(io::Error::other("Schreibfehler"))),
        );
        let Err(cause) = result else {
            panic!("Schreibfehler wurde nicht gemeldet");
        };
        assert!(cause.to_string().contains("Schreibfehler"));
        assert_eq!(entries(&dir), 0);
        cleanup(&path);
    }

    #[test]
    fn writer_panic_is_reported_and_removes_the_partial_file() {
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 480, 1)]))], 480);
        let dir = dir("writer-panic");
        let path = dir.join("a.wav");
        let result = pump_with(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            |_, _, _| panic!("simulierter Absturz"),
        );
        assert!(matches!(result, Err(Error::WriterPanicked)), "{result:?}");
        assert_eq!(entries(&dir), 0);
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
        step_timings: VecDeque<Option<ReadTiming>>,
        last_timing: Option<ReadTiming>,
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
                step_timings: VecDeque::new(),
                last_timing: None,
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
            self.last_timing = self.step_timings.pop_front().flatten();
            let step = self.steps.pop_front().expect("Testfolge zu kurz");
            if self.steps.is_empty() {
                if let Some(flag) = &self.stop_after {
                    flag.store(true, Ordering::Release);
                }
            }
            step
        }

        fn read_timing(&self) -> Option<ReadTiming> {
            self.last_timing
        }

        fn drain(&mut self) -> Result<Vec<Packet>, Error> {
            self.last_timing = None;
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
        let result = published(pump(&mut source, &flag, WavFile::create(&path).unwrap()));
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
    fn gap_reports_the_wait_and_packet_read_of_its_batch() {
        let mut source = Fake::new(
            vec![
                Ok(Step::Data(vec![packet(0, 480, 1)])),
                Ok(Step::TargetExited(vec![packet(960, 480, 2)])),
            ],
            1440,
        );
        source.step_timings = VecDeque::from([
            Some(ReadTiming {
                wait: 900,
                packets: 800,
            }),
            Some(ReadTiming {
                wait: 200,
                packets: 50,
            }),
        ]);
        let (result, path) = run(source, false, "gap-read-stages");
        let summary = result.unwrap();
        assert_eq!(summary.timeline.gap_frames, 480);
        assert_eq!(summary.timing.gap_wait, Some(200));
        assert_eq!(summary.timing.gap_packet_read, Some(50));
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
        assert!(
            matches!(result, Err(Error::ClockWentBackwards)),
            "Rückwärtssprung zwischen Abholungen wurde nicht gemeldet: {result:?}"
        );
        assert_eq!(entries(path.parent().unwrap()), 0);
        cleanup(&path);
    }

    /// Unsichere Zeitachse: sichtbarer Fehler, kein Ziel, keine Teildatei.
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
            assert!(
                matches!(result, Err(Error::Timeline(_))),
                "{name}: {result:?}"
            );
            assert_eq!(
                entries(path.parent().unwrap()),
                0,
                "{name}: nichts darf bleiben"
            );
            cleanup(&path);
        }
    }

    #[test]
    fn capture_error_leaves_no_file() {
        let failure = Error::Capture("GetBuffer", windows::core::Error::empty());
        let source = Fake::new(
            vec![Ok(Step::Data(vec![packet(0, 10, 9)])), Err(failure)],
            10,
        );
        let (result, path) = run(source, false, "error");
        assert!(
            matches!(result, Err(Error::Capture("GetBuffer", _))),
            "{result:?}"
        );
        assert_eq!(entries(path.parent().unwrap()), 0);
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
        assert!(matches!(result, Err(Error::ClockWentBackwards)));
        assert_eq!(entries(&dir), 0);
        cleanup(&path);
    }

    #[test]
    fn gaps_reach_the_feed_while_recording() {
        let dir = dir("feed");
        let path = dir.join("a.wav");
        let mut source = Fake::new(
            vec![
                Ok(Step::Data(vec![packet(0, 480, 5)])),
                Ok(Step::TargetExited(vec![packet(480 + 9600, 480, 6)])),
            ],
            480 + 9600 + 480,
        );
        let feed = GapFeed::default();
        let captured = pump_reporting(
            &mut source,
            &AtomicBool::new(false),
            WavFile::create(&path).unwrap(),
            &feed,
            store,
        )
        .unwrap();
        assert_eq!(captured.summary.timeline.gaps, 1);
        assert_eq!(
            *feed.lock().unwrap(),
            vec![Gap {
                start: 480,
                frames: 9600
            }]
        );
        drop(captured);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn destination_appearing_late_is_not_overwritten() {
        let dir = dir("late");
        let path = dir.join("a.wav");
        let wav = WavFile::create(&path).unwrap();
        std::fs::write(&path, b"fremd").unwrap();
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 10, 1)]))], 10);
        let captured = pump(&mut source, &AtomicBool::new(false), wav).unwrap();
        assert!(captured.wav.publish().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"fremd");
        assert_eq!(entries(&dir), 1);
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
        stop_time: Option<u64>,
    }

    impl Stalling {
        // Der Stautest beginnt nach dem ersten Paket; die produktive
        // Prüfung des unbestätigten Aufnahmebeginns bleibt unverändert.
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
        fn read_timing(&self) -> Option<ReadTiming> {
            self.inner.read_timing()
        }
        fn drain(&mut self) -> Result<Vec<Packet>, Error> {
            self.stop_time = Some(self.inner.now());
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
                stop_time: None,
            };
            let dir = tempfile::tempdir().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let timer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(25));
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
                        std::thread::sleep(Duration::from_secs(22));
                    }
                    store(timeline, wav, packets)
                },
            )
            .map(|captured| captured.summary);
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
        assert!(summary.timing.longest_write >= 220_000_000);
        assert_eq!(summary.timeline.gap_frames, 0);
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
                stop_time: None,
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
            )
            .map(|captured| captured.summary);
            let elapsed = clock.elapsed().as_secs_f64();
            timer.join().unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            (
                summary,
                elapsed,
                source.packets,
                source.start,
                source.stop_time,
            )
        })
        .join()
        .unwrap();
        let (summary, elapsed, packets, start, stop_time) = result;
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
        let capture_seconds = (stop_time.expect("Stoppzeit") - start) as f64 / 10_000_000.0;
        println!(
            "WAV {seconds:.3} s, Abweichung {:+.1} ms",
            (seconds - capture_seconds) * 1000.0
        );
        assert!(
            (seconds - capture_seconds).abs() < 0.1,
            "Zeitachse verkürzt oder verlängert"
        );
        // Jeder Stau ergibt eine gemeldete Lücke; zusammen mindestens die
        // Hälfte der Stauzeit (gemessen wurde etwas weniger als die Stauzeit).
        assert!(summary.timeline.gaps >= 3, "{:?}", summary.timeline);
        assert!(summary.timing.gap_wait.is_some());
        assert!(summary.timing.gap_packet_read.is_some());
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

    /// Verlorene Zeit je angeforderter Pufferdauer und Stau des Lesers.
    #[test]
    #[ignore = "Messung: verschiedene Pufferdauern mit absichtlich gestautem Leser"]
    fn buffer_duration_against_stalled_reader() {
        const STALLS: [u64; 6] = [20, 40, 80, 150, 300, 600];
        for requested_ms in [0, 20, 200, 500, 1000, 2000] {
            std::thread::spawn(move || {
                let _com = wasapi::Com::start().unwrap();
                let target = target::open_own(std::process::id()).unwrap();
                let inner =
                    match wasapi::LoopbackSource::open_with_buffer(target, requested_ms * 10_000) {
                        Ok(inner) => inner,
                        Err(error) => {
                            println!("{requested_ms} ms angefordert: {error}");
                            return;
                        }
                    };
                let buffer = inner.buffer_frames();
                let mut source = Stalling {
                    start: inner.start_time(),
                    inner,
                    stalls: STALLS
                        .iter()
                        .enumerate()
                        .map(|(index, &length)| {
                            (
                                Duration::from_secs(1 + index as u64),
                                Duration::from_millis(length),
                            )
                        })
                        .collect(),
                    began: Instant::now(),
                    packets: Vec::new(),
                    first: None,
                    stop_time: None,
                };
                source.start_with_first_packet();
                let dir = tempfile::tempdir().unwrap();
                let stop = Arc::new(AtomicBool::new(false));
                let flag = stop.clone();
                let timer = std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(7500));
                    flag.store(true, Ordering::Release);
                });
                let wav = WavFile::create(&dir.path().join("a.wav")).unwrap();
                let summary = pump(&mut source, &stop, wav).unwrap().summary;
                timer.join().unwrap();
                let gaps: Vec<String> = summary
                    .timeline
                    .gap_list
                    .iter()
                    .flatten()
                    .map(|gap| format!("{:.1}", gap.frames as f64 / 48.0))
                    .collect();
                println!(
                    "{requested_ms} ms angefordert, {buffer:?} Frames gemeldet: Stau {STALLS:?} ms, Lücken {} [{}] ms",
                    summary.timeline.gaps,
                    gaps.join(", ")
                );
            })
            .join()
            .unwrap();
        }
    }
}
