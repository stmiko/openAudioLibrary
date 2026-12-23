//! Capture audio from **the app's own process tree** using Windows process loopback.
//!
//! The goal must be the calling process itself or one of its descendants. There is no way to
//! the system mix: this module does not open an audio endpoint and uses only
//! `INCLUDE_TARGET_PROCESS_TREE`.

use crate::{tr, trf};

#[cfg(target_os = "macos")]
mod coreaudio;
pub mod levels;
#[cfg(target_os = "windows")]
pub mod target;
pub mod timeline;
#[cfg(target_os = "windows")]
mod wasapi;
pub mod wav;

#[cfg(test)]
#[cfg(target_os = "windows")]
mod runtime_tests;

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;

use timeline::{Packet, Timeline, Write};
use wav::WavFile;

pub use levels::Level;
pub use timeline::{Gap, Report, TimelineError};

/// Gaps that the write thread reports during the recording and that another thread picks up.
type GapFeed = Arc<std::sync::Mutex<Vec<Gap>>>;
#[cfg(target_os = "macos")]
pub use coreaudio::now as clock_now;
#[cfg(target_os = "windows")]
pub use wasapi::now as clock_now;
pub use wav::SealedWav;
pub use wav::{CHANNELS, SAMPLE_RATE};

/// Why a recording ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// On request via [`Recording::stop`] or `Drop`.
    Stopped,
    /// The targeting process has ended.
    TargetExited,
}

/// Characteristics of a completed recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Length of file in frames.
    pub frames: u64,
    /// Reason for the end.
    pub reason: EndReason,
    /// Complemented silence and reported disturbances. Unequally zero means: The file is
    /// true to the times, but contains inserted zero frames.
    pub timeline: Report,
    /// Durations of collection and writing.
    pub timing: CaptureTiming,
    /// Size of recording buffer that Windows actually assigned.
    pub buffer_frames: Option<u32>,
    /// Register the recording thread with the Multimedia Class Scheduler.
    pub mmcss: Mmcss,
}

/// Result of the registration of the recording thread as “Pro Audio” at the Multimedia Class
/// Scheduler Service (MMCSS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mmcss {
    /// No registration attempts, for example, at test sources.
    #[default]
    NotTried,
    /// Logged in; `task_index` is the task number assigned by Windows.
    Registered { task_index: u32 },
    /// Rejected with the reported HRESULT.
    Failed { code: i32 },
}

/// Completed recording that is not yet under its target name.
#[derive(Debug)]
pub struct Captured {
    /// Characteristics of recording.
    pub summary: Summary,
    /// The sealed file; it is removed without publication.
    pub wav: SealedWav,
}

/// propagation times in 100 ns units, measured on the recording clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaptureTiming {
    /// Longest parcel collection.
    pub longest_read: u64,
    /// Longest time between two pickups.
    pub longest_between_reads: u64,
    /// Longest writing of a packet pile.
    pub longest_write: u64,
    /// Longest event wait, including reads that return no packets.
    pub longest_wait: u64,
    /// Longest time spent reading packets after a wait, including empty reads.
    pub longest_packet_read: u64,
    /// How many times the wait took longer than [`LATE_WAIT`].
    pub late_waits: u32,
    /// Longest pickup, after which a gap arose.
    pub gap_read: Option<u64>,
    /// Longest time since the previous pickup in case of a gap.
    pub gap_between_reads: Option<u64>,
    /// Longest preceding letter in case of a gap.
    pub gap_previous_write: Option<u64>,
    /// Longest waiting for the event in a gap.
    pub gap_wait: Option<u64>,
    /// Longest time spent reading packets after a wait associated with a gap.
    pub gap_packet_read: Option<u64>,
    /// Waiting for the event before the first pickups with gap, in order. A pickup can
    /// contain several gaps.
    pub gap_waits: [Option<u64>; timeline::LISTED_GAPS],
}

/// From this waiting time (70 ms in 100 ns units) came the recording thread too late again:
/// The wait ends after 50 ms, plus at most one clock of the Windows timer (15.6 ms).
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

/// Error of process initiation. For every error after the file is created, the partial file
/// is already removed, except for [`Error::Leftover`].
#[derive(Debug)]
pub enum Error {
    /// PID 0 or no running, accessible process.
    InvalidTarget(u32),
    /// The goal does not belong to your own process tree.
    ForeignTarget(u32),
    /// `ActivateAudioInterfaceAsync` or its result reports an error.
    #[cfg(target_os = "windows")]
    Activation(windows::core::Error),
    /// Activation does not occur within 10 seconds.
    ActivationTimeout,
    /// After the start, not a single packet came within the waiting period.
    NoFirstPacket,
    /// A WASAPI step has failed.
    #[cfg(target_os = "windows")]
    Capture(&'static str, windows::core::Error),
    /// The Core Audio process tap could not be set up or delivered unusable input.
    #[cfg(target_os = "macos")]
    Tap(coreaudio::TapError),
    /// File error.
    Io(io::Error),
    /// The timeline is not without contradiction; the file would not be true to time.
    Timeline(TimelineError),
    /// The recording clock ran backwards.
    ClockWentBackwards,
    /// The backlog before the write thread is full.
    WriterQueueFull {
        /// Terms until then, if known.
        timing: Option<Box<CaptureTiming>>,
    },
    /// The writing thread has already ended.
    WriterUnavailable,
    /// The write thread has crashed.
    WriterPanicked,
    /// The recording thread has crashed.
    CapturePanicked,
    /// The recording has already ended.
    AlreadyFinished,
    /// Mistakes in reading and writing at the same time.
    CaptureAndWriter {
        /// Error of collection.
        capture: Box<Error>,
        /// Error of the write thread.
        writer: Box<Error>,
    },
    /// The recording broke off and their partial file could not be removed.
    Leftover {
        /// Reason for termination.
        cause: Box<Error>,
        /// Remaining partial file.
        partial: PathBuf,
        /// Error in removal.
        error: io::Error,
    },
}

/// Timing details appended to [`Error::WriterQueueFull`].
fn queue_full_timing(timing: &CaptureTiming) -> String {
    let milliseconds = |ticks: u64| format!("{}.{:03}", ticks / 10_000, ticks % 10_000 / 10);
    trf!(
        " (längste erfasste Paketabholung {} ms, längste Zeit zwischen Abholungen {} ms, \
         längstes erfolgreiches Schreiben {} ms; einschließlich Verarbeitung bereits \
         eingereihter Pakete)",
        " (longest recorded packet read {} ms, longest time between reads {} ms, longest \
         successful write {} ms; including processing of packets already queued)",
        milliseconds(timing.longest_read),
        milliseconds(timing.longest_between_reads),
        milliseconds(timing.longest_write)
    )
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidTarget(pid) => f.write_str(&trf!(
                "kein gültiger Zielprozess: {pid}",
                "not a valid target process: {pid}"
            )),
            Error::ForeignTarget(pid) => f.write_str(&trf!(
                "Prozess {pid} gehört nicht zum eigenen Prozessbaum",
                "process {pid} does not belong to the own process tree"
            )),
            #[cfg(target_os = "windows")]
            Error::Activation(e) => write!(
                f,
                "{}",
                trf!("Aktivierung fehlgeschlagen: {e}", "activation failed: {e}")
            ),
            Error::ActivationTimeout => f.write_str(tr!(
                "Aktivierung antwortet nicht",
                "activation does not respond"
            )),
            Error::NoFirstPacket => f.write_str(tr!(
                "Audio-Engine liefert nach dem Start keine Pakete",
                "audio engine delivers no packets after the start"
            )),
            #[cfg(target_os = "windows")]
            Error::Capture(step, e) => write!(
                f,
                "{}",
                trf!("{step} fehlgeschlagen: {e}", "{step} failed: {e}")
            ),
            #[cfg(target_os = "macos")]
            Error::Tap(e) => e.fmt(f),
            Error::Io(e) => write!(f, "{}", trf!("Dateifehler: {e}", "file error: {e}")),
            Error::Timeline(e) => write!(
                f,
                "{}",
                trf!("Zeitachse unsicher: {e}", "timeline uncertain: {e}")
            ),
            Error::ClockWentBackwards => f.write_str(tr!(
                "Aufnahmeuhr ist rückwärts gelaufen",
                "recording clock ran backwards"
            )),
            Error::WriterQueueFull { timing } => {
                f.write_str(tr!(
                    "Schreibpuffer der Prozessaufnahme ist voll",
                    "write buffer of the process recording is full"
                ))?;
                if let Some(timing) = timing {
                    f.write_str(&queue_full_timing(timing))?;
                }
                Ok(())
            }
            Error::WriterUnavailable => f.write_str(tr!(
                "Schreibthread der Prozessaufnahme ist beendet",
                "write thread of the process recording has ended"
            )),
            Error::WriterPanicked => f.write_str(tr!(
                "Schreibthread der Prozessaufnahme ist abgestürzt",
                "write thread of the process recording crashed"
            )),
            Error::CapturePanicked => f.write_str(tr!(
                "Aufnahmethread ist abgestürzt",
                "recording thread crashed"
            )),
            Error::AlreadyFinished => f.write_str(tr!(
                "Aufnahme ist bereits beendet",
                "recording has already ended"
            )),
            Error::CaptureAndWriter { capture, writer } => {
                write!(
                    f,
                    "{}",
                    trf!(
                        "{capture}; zusätzlich Schreibfehler: {writer}",
                        "{capture}; additionally write error: {writer}"
                    )
                )
            }
            Error::Leftover {
                cause,
                partial,
                error,
            } => write!(
                f,
                "{}",
                trf!(
                    "{cause}; Teildatei {} konnte nicht entfernt werden: {error}",
                    "{cause}; partial file {} could not be removed: {error}",
                    partial.display()
                )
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

/// What the packet source reports after a waiting step.
enum Step {
    /// Zero or more packets.
    Data(Vec<Packet>),
    TargetExited(Vec<Packet>),
}

trait Source {
    /// Time of the recording start (100 ns, base of packet timestamps).
    fn start_time(&self) -> u64;
    fn now(&self) -> u64;
    fn next(&mut self) -> Result<Step, Error>;
    fn read_timing(&self) -> Option<ReadTiming> {
        None
    }
    /// Actual buffer size in frames, if known.
    fn buffer_frames(&self) -> Option<u32> {
        None
    }
    /// Existing packets at the stop.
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

/// Rejects the partial file after a termination; what cannot be removed is in the error.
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

/// Writes packets faithfully until it stops, the destination ends or an error occurs. An
/// uncertain timeline is a mistake. If successful, the file is sealed but not published; if
/// an error occurs, it is removed.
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

/// Writes packets faithfully until it stops, the destination ends or an error occurs; any
/// supplemented gap comes immediately in `gaps`. An uncertain timeline is a mistake. If
/// successful, the file is sealed but not published; if an error occurs, it is removed.
#[expect(
    clippy::too_many_lines,
    reason = "Read and write loop of the capture thread in one piece, so the order of reading, timing and hand-over stays visible"
)]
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
                        // A poisoned mutex only means that a reader has crashed; the list
                        // itself remains valid.
                        let mut feed = gaps
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let room = timeline::NEW_GAPS_LIMIT.saturating_sub(feed.len());
                        feed.extend(new_gaps.into_iter().take(room));
                    }
                    let write = u64::try_from(start.elapsed().as_nanos() / 100).unwrap_or(u64::MAX);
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
            let next_step = if stopping {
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
            let (packets, reason, end) = match next_step {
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
            (Err(Error::WriterUnavailable) | Ok(_), Err(writer)) => Err(writer),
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

/// Ongoing recording of your own process tree in your own thread.
pub struct Recording {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<Captured, Error>>>,
    started: u64,
    gaps: GapFeed,
    levels: levels::LevelFeed,
}

impl Recording {
    /// Starts only after explicit call; returns when the recording is running or has failed.
    /// Without success, no file is created.
    ///
    /// # Errors
    ///
    /// Foreign or invalid target, existing target, activation and file error, crash of the
    /// recording thread.
    pub fn start(pid: u32, destination: &Path) -> Result<Self, Error> {
        // The handle holds the PID as long as it is picked up.
        #[cfg(target_os = "windows")]
        let target = target::open_own(pid)?;
        // On macOS the own process is the only target; its WebKit helpers are found through
        // their responsible process when the tap opens.
        #[cfg(target_os = "macos")]
        let target = match libc::pid_t::try_from(pid) {
            Ok(0) | Err(_) => return Err(Error::InvalidTarget(pid)),
            Ok(own) if pid == std::process::id() => own,
            Ok(_) => return Err(Error::ForeignTarget(pid)),
        };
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
                // Prioritize packet reads over other work. Registration lasts until this
                // thread exits.
                #[cfg(target_os = "windows")]
                let (_priority, mmcss) = wasapi::ProAudio::register();
                #[cfg(target_os = "windows")]
                let _com = match wasapi::Com::start() {
                    Ok(com) => com,
                    Err(e) => return fail(e),
                };
                #[cfg(target_os = "windows")]
                let opened = wasapi::LoopbackSource::open(target);
                #[cfg(target_os = "macos")]
                let (opened, mmcss) = (coreaudio::TapSource::open(target), Mmcss::NotTried);
                let mut source = match opened {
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

    /// True, as soon as the recording has ended by itself.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// timestamp of the first packet (100 ns, base `QueryPerformanceCounter`).
    pub fn start_time(&self) -> u64 {
        self.started
    }

    /// Gaps that have been added since the last call. Each gap is delivered once; the key
    /// figures at the end still count all.
    pub fn take_gaps(&self) -> Vec<Gap> {
        std::mem::take(
            &mut *self
                .gaps
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Signal level blocks written since the last call.
    pub fn take_levels(&self) -> Vec<Level> {
        std::mem::take(
            &mut *self
                .levels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Finishes the recording and delivers the sealed, unpublished file.
    ///
    /// # Errors
    ///
    /// Any recording or file error and a crash of the recording thread; the partial file is
    /// then removed, except for [`Error::Leftover`] or a crash.
    pub fn stop(mut self) -> Result<Captured, Error> {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return Err(Error::AlreadyFinished);
        };
        thread.join().map_err(|_| Error::CapturePanicked)?
    }
}

impl Drop for Recording {
    /// A recording not completed with `stop` is discarded; its file is not published.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let message = match thread.join() {
            Ok(Ok(captured)) => match captured.wav.discard() {
                Ok(()) => "Recording discarded; the file was removed".to_owned(),
                Err(error) => format!("Recording discarded; file not removed: {error}"),
            },
            Ok(Err(error)) => format!("Recording discarded: {error}"),
            Err(_) => "Capture thread crashed; a part file (.part) may remain".to_owned(),
        };
        crate::app_log::info(crate::app_log::Area::Recording, message);
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::items_after_statements,
    reason = "Test signals and measurements with value ranges fixed in the tests; helpers stay next to their use"
)]
mod tests {
    use super::timeline::Flags;
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::path::Path;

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

    /// Publishes a successful test recording and provides their key figures.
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
            partial: PathBuf::from("part.wav.part"),
            error: io::Error::other("locked"),
        };
        let message = error.to_string();
        assert!(message.contains("target process: 12"), "{message}");
        assert!(message.contains("part.wav.part"), "{message}");
        assert!(message.contains("locked"), "{message}");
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
            writer: Box::new(Error::Io(io::Error::other("write error"))),
        };
        let message = with_queue_timing(cause, timing).to_string();
        assert!(message.contains("packet read 1.250 ms"), "{message}");
        assert!(message.contains("between reads 2.000 ms"), "{message}");
        assert!(message.contains("write 2.500 ms"), "{message}");
        assert!(message.contains("write error"), "{message}");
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
                // Only one empty read waits too long.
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
            |_, _, _| Err(Error::Io(io::Error::other("write error"))),
        );
        let Err(cause) = result else {
            panic!("write error was not reported");
        };
        assert!(cause.to_string().contains("write error"));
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
            |_, _, _| panic!("simulated crash"),
        );
        assert!(matches!(result, Err(Error::WriterPanicked)), "{result:?}");
        assert_eq!(entries(&dir), 0);
        cleanup(&path);
    }

    const START: u64 = 1_000_000_000;

    fn ticks(frames: u64) -> u64 {
        frames * 10_000_000 / u64::from(wav::SAMPLE_RATE)
    }

    /// Packet with `frames` frames of value `value` at position `position`.
    fn packet(position: u64, frames: u32, value: i16) -> Packet {
        Packet {
            position,
            time: START + ticks(position),
            frames,
            flags: Flags::default(),
            samples: vec![value; frames as usize * 2],
        }
    }

    /// Synthetic packet source with its own watch.
    struct Fake {
        steps: VecDeque<Result<Step, Error>>,
        tail: Vec<Packet>,
        /// The time at the stop, or Targeted in frames.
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
                return times
                    .borrow_mut()
                    .pop_front()
                    .expect("test clock exhausted");
            }
            START + ticks(self.end_frames)
        }

        fn next(&mut self) -> Result<Step, Error> {
            self.last_timing = self.step_timings.pop_front().flatten();
            let step = self.steps.pop_front().expect("test sequence too short");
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

    /// Link channel; checks the WAV header.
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

    /// Missing packets in the middle of the recording: The file keeps the timeline, the gap
    /// is in the report.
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
            "backward jump between reads was not reported: {result:?}"
        );
        assert_eq!(entries(path.parent().unwrap()), 0);
        cleanup(&path);
    }

    /// Insecure timeline: visible error, no destination, no partial file.
    #[test]
    fn unsafe_timeline_is_an_error_not_a_success() {
        let mut flagged = packet(480, 480, 1);
        flagged.flags.timestamp_error = true;
        let cases: Vec<(&str, Vec<Packet>, u64)> = vec![
            ("timestamp error", vec![packet(0, 480, 1), flagged], 960),
            ("overlap", vec![packet(0, 480, 1), packet(240, 480, 1)], 960),
            ("end unconfirmed", vec![packet(0, 480, 1)], 48_000),
            ("no packets at all", vec![], 48_000),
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
                "{name}: nothing may remain"
            );
            cleanup(&path);
        }
    }

    #[cfg(target_os = "windows")]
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
        std::fs::write(&path, b"foreign").unwrap();
        let mut source = Fake::new(vec![Ok(Step::TargetExited(vec![packet(0, 10, 1)]))], 10);
        let captured = pump(&mut source, &AtomicBool::new(false), wav).unwrap();
        assert!(captured.wav.publish().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign");
        assert_eq!(entries(&dir), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Real activation error of Windows due to invalid parameters.
    #[cfg(target_os = "windows")]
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

/// Real Gaps: The read thread stops intentionally to make the Windows buffer (200 ms)
/// overflow. The goal is the own test process.
#[cfg(test)]
#[cfg(target_os = "windows")]
#[allow(
    clippy::cast_precision_loss,
    reason = "Measurements in seconds and milliseconds for the output"
)]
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
        // The backlog test starts after the first packet and leaves the production check for
        // an unconfirmed recording start intact.
        fn start_with_first_packet(&mut self) {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                assert!(Instant::now() < deadline, "no first audio packet");
                match self.inner.next().expect("first audio packet") {
                    Step::Data(packets) if !packets.is_empty() => {
                        self.start = packets[0].time;
                        self.first = Some(packets);
                        self.began = Instant::now();
                        break;
                    }
                    Step::Data(_) => {}
                    Step::TargetExited(_) => panic!("test process ended"),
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
    #[ignore = "Windows runtime test with a deliberately delayed writer thread"]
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
            "writing at most {:.3} ms; largest packet step {largest_step_ms} ms; gaps {:?}",
            summary.timing.longest_write as f64 / 10_000.0,
            summary.timeline
        );
        assert!(stalled);
        assert!(summary.timing.longest_write >= 220_000_000);
        assert_eq!(summary.timeline.gap_frames, 0);
        assert!(largest_step_ms < 200, "packets were not read in time");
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
        println!("packets {}, steps in ms: {steps:?}", packets.len());
        println!("packets with flags: {flagged:?}");
        println!("result: {summary:?}, clock {elapsed:.3} s");
        let summary = summary.expect("recording");
        let seconds = summary.frames as f64 / 48_000.0;
        let capture_seconds = (stop_time.expect("stop time") - start) as f64 / 10_000_000.0;
        println!(
            "WAV {seconds:.3} s, deviation {:+.1} ms",
            (seconds - capture_seconds) * 1000.0
        );
        assert!(
            (seconds - capture_seconds).abs() < 0.1,
            "timeline shortened or lengthened"
        );
        // Each traffic jam gives a reported gap; together, at least half of the traffic jam
        // time (measured was slightly less than the traffic jam time).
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

    /// Lost time per requested buffer time and traffic jam of the reader.
    #[test]
    #[ignore = "Measurement: different buffer durations with a deliberately stalled reader"]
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
                            println!("{requested_ms} ms requested: {error}");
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
                    "{requested_ms} ms requested, {buffer:?} frames reported: stall {STALLS:?} ms, gaps {} [{}] ms",
                    summary.timeline.gaps,
                    gaps.join(", ")
                );
            })
            .join()
            .unwrap();
        }
    }
}
