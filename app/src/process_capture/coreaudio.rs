//! Capture of the app's own audio processes on macOS through a Core Audio process tap.
//!
//! The web player's sound does not come from the app process but from `WebKit` helper
//! processes (`com.apple.WebKit.GPU`) that launchd starts. They are assigned to the app
//! through the process that macOS holds responsible for them. Only audio objects whose
//! responsible process is this app end up in the tap; objects that cannot be assigned are
//! left out. Without at least one assigned object nothing is recorded. See ADR 0010.

#![allow(
    unsafe_code,
    reason = "Core Audio, Objective-C and libSystem calls for the process tap"
)]

use super::timeline::{Flags, Packet};
use super::wav::{CHANNELS, SAMPLE_RATE};
use super::{Error, ReadTiming, Source, Step};
use crate::macos::core_audio::{
    self, address, code, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectId,
    OsStatus, SCOPE_GLOBAL, SYSTEM_OBJECT,
};
use crate::{tr, trf};
use objc2::msg_send;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

type IoProcId = *mut c_void;

#[repr(C)]
struct SmpteTime {
    subframes: i16,
    subframe_divisor: i16,
    counter: u32,
    kind: u32,
    flags: u32,
    hours: i16,
    minutes: i16,
    seconds: i16,
    frames: i16,
}

#[repr(C)]
struct AudioTimeStamp {
    sample_time: f64,
    host_time: u64,
    rate_scalar: f64,
    word_clock_time: u64,
    smpte_time: SmpteTime,
    flags: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    channels: u32,
    byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    count: u32,
    buffers: [AudioBuffer; 1],
}

#[repr(C)]
#[derive(Default)]
struct StreamDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Default)]
struct TimebaseInfo {
    numer: u32,
    denom: u32,
}

type IoProc = unsafe extern "C" fn(
    device: AudioObjectId,
    now: *const AudioTimeStamp,
    input: *const AudioBufferList,
    input_time: *const AudioTimeStamp,
    output: *mut AudioBufferList,
    output_time: *const AudioTimeStamp,
    client: *mut c_void,
) -> OsStatus;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioHardwareCreateProcessTap(
        description: *mut AnyObject,
        tap: *mut AudioObjectId,
    ) -> OsStatus;
    fn AudioHardwareDestroyProcessTap(tap: AudioObjectId) -> OsStatus;
    fn AudioHardwareCreateAggregateDevice(
        description: *const c_void,
        device: *mut AudioObjectId,
    ) -> OsStatus;
    fn AudioHardwareDestroyAggregateDevice(device: AudioObjectId) -> OsStatus;
    fn AudioDeviceCreateIOProcID(
        device: AudioObjectId,
        procedure: IoProc,
        client: *mut c_void,
        id: *mut IoProcId,
    ) -> OsStatus;
    fn AudioDeviceDestroyIOProcID(device: AudioObjectId, id: IoProcId) -> OsStatus;
    fn AudioDeviceStart(device: AudioObjectId, id: IoProcId) -> OsStatus;
    fn AudioDeviceStop(device: AudioObjectId, id: IoProcId) -> OsStatus;
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut TimebaseInfo) -> i32;
    /// Sets the quality-of-service class of the calling thread (`pthread/qos.h`).
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: libc::c_int)
        -> libc::c_int;
}

/// `QOS_CLASS_USER_INTERACTIVE` from `sys/qos.h`.
const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;

const PROCESS_OBJECT_LIST: u32 = code(*b"prs#");
const PROCESS_PID: u32 = code(*b"ppid");
const TAP_FORMAT: u32 = code(*b"tfmt");
const FORMAT_LINEAR_PCM: u32 = code(*b"lpcm");
const FORMAT_FLAG_FLOAT: u32 = 1;
const FORMAT_FLAG_NON_INTERLEAVED: u32 = 1 << 5;
const TIME_STAMP_HOST_TIME_VALID: u32 = 1 << 1;
/// `CATapUnmuted`: the tapped processes stay audible.
const TAP_UNMUTED: isize = 0;

/// Waiting time for the first packet after the start.
const FIRST_PACKET_WAIT: Duration = Duration::from_secs(10);
/// Longest wait for packets in one read, so that a stop is noticed without audio.
const READ_WAIT: Duration = Duration::from_millis(50);
/// How often the tapped processes are checked for having ended.
const ALIVE_CHECK: Duration = Duration::from_millis(500);

/// Current time of the recording clock in 100 ns, on the base of `mach_absolute_time`.
pub fn now() -> u64 {
    host_to_ticks(unsafe_host_time())
}

fn unsafe_host_time() -> u64 {
    // SAFETY: No arguments; the call cannot fail.
    unsafe { mach_absolute_time() }
}

/// Converts a host time (`mach_absolute_time` units) to 100 ns.
fn host_to_ticks(host: u64) -> u64 {
    let mut info = TimebaseInfo::default();
    // SAFETY: `info` is a valid output value on the stack.
    let status = unsafe { mach_timebase_info(&raw mut info) };
    if status != 0 || info.denom == 0 {
        return 0;
    }
    let nanos = u128::from(host) * u128::from(info.numer) / u128::from(info.denom);
    u64::try_from(nanos / 100).unwrap_or(u64::MAX)
}

fn check(step: &'static str, status: OsStatus) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(TapError::CoreAudio(step, status).into())
    }
}

/// Reads a global property of fixed size.
fn property<T: Default>(
    object: AudioObjectId,
    selector: u32,
    step: &'static str,
) -> Result<T, Error> {
    core_audio::get(object, &address(selector, SCOPE_GLOBAL))
        .map_err(|status| TapError::CoreAudio(step, status).into())
}

/// Number of object IDs in a list property, or the `OSStatus` if it cannot be read.
fn list_len(object: AudioObjectId, selector: u32, scope: u32) -> String {
    let list = address(selector, scope);
    let mut size = 0u32;
    // SAFETY: `size` is a valid output on the stack.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(object, &raw const list, 0, std::ptr::null(), &raw mut size)
    };
    if status == 0 {
        (size / 4).to_string()
    } else {
        format!("error {status}")
    }
}

/// A `UInt32` flag of the device, or the `OSStatus` if it cannot be read.
fn flag(object: AudioObjectId, selector: u32) -> String {
    match core_audio::get::<u32>(object, &address(selector, SCOPE_GLOBAL)) {
        Ok(value) => value.to_string(),
        Err(status) => format!("error {status}"),
    }
}

/// State of the aggregate device for the log: whether Core Audio runs it and what it consists of.
fn aggregate_state(aggregate: AudioObjectId, io_proc: IoProcId) -> String {
    format!(
        "running {}, running somewhere {}, taps {}, active sub devices {}, input streams {}, \
         output streams {}, IOProc set {}",
        flag(aggregate, code(*b"goin")),
        flag(aggregate, code(*b"gone")),
        list_len(aggregate, code(*b"tap#"), SCOPE_GLOBAL),
        list_len(aggregate, code(*b"agrp"), SCOPE_GLOBAL),
        list_len(aggregate, code(*b"stm#"), code(*b"inpt")),
        list_len(aggregate, code(*b"stm#"), core_audio::SCOPE_OUTPUT),
        !io_proc.is_null()
    )
}

/// All audio process objects that Core Audio currently lists.
fn process_objects() -> Result<Vec<AudioObjectId>, Error> {
    let list = address(PROCESS_OBJECT_LIST, SCOPE_GLOBAL);
    let mut size = 0u32;
    // SAFETY: `size` is a valid output on the stack.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            SYSTEM_OBJECT,
            &raw const list,
            0,
            std::ptr::null(),
            &raw mut size,
        )
    };
    check("kAudioHardwarePropertyProcessObjectList", status)?;
    let mut objects =
        vec![0 as AudioObjectId; size as usize / std::mem::size_of::<AudioObjectId>()];
    // SAFETY: `objects` holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &raw const list,
            0,
            std::ptr::null(),
            &raw mut size,
            objects.as_mut_ptr().cast(),
        )
    };
    check("kAudioHardwarePropertyProcessObjectList", status)?;
    objects.truncate(size as usize / std::mem::size_of::<AudioObjectId>());
    Ok(objects)
}

type ResponsibleFn = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

/// The undocumented `responsibility_get_pid_responsible_for_pid` from libSystem, if present.
fn responsible_function() -> Option<ResponsibleFn> {
    // SAFETY: The name is a null-terminated string; `RTLD_DEFAULT` searches all loaded images.
    let symbol = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        )
    };
    if symbol.is_null() {
        return None;
    }
    // SAFETY: The function takes a pid and returns a pid, as the earlier measurements on
    // macOS 27 showed (ADR 0010).
    Some(unsafe { std::mem::transmute::<*mut c_void, ResponsibleFn>(symbol) })
}

/// An audio process object assigned to this app.
#[derive(Debug, Clone, Copy)]
struct OwnProcess {
    object: AudioObjectId,
    pid: libc::pid_t,
}

/// Audio process objects whose responsible process is `own`. Objects that cannot be
/// assigned (for example processes of other users) are left out and logged.
fn own_processes(own: libc::pid_t) -> Result<Vec<OwnProcess>, Error> {
    let responsible = responsible_function().ok_or(TapError::ResponsibleUnavailable)?;
    let mut found = Vec::new();
    let mut unassigned = 0usize;
    for object in process_objects()? {
        let pid: libc::pid_t = property(object, PROCESS_PID, "kAudioProcessPropertyPID")?;
        // SAFETY: The function only reads the process table.
        let owner = unsafe { responsible(pid) };
        if owner <= 0 {
            unassigned += 1;
        } else if owner == own {
            found.push(OwnProcess { object, pid });
        }
    }
    crate::app_log::info(
        crate::app_log::Area::Recording,
        format!(
            "Core Audio process objects of this app: {found:?}; {unassigned} object(s) without a known responsible process were left out"
        ),
    );
    Ok(found)
}

/// UID of the default output device; the aggregate device runs on its clock.
fn default_output_uid() -> Result<Retained<NSString>, Error> {
    core_audio::default_output()
        .and_then(core_audio::device_uid)
        .map_err(|message| TapError::Device(message).into())
}

/// Tap description for exactly the given process objects. Returns the description and the
/// UUID the aggregate device refers to.
fn tap_description(
    processes: &[OwnProcess],
) -> Result<(Retained<AnyObject>, Retained<NSString>), Error> {
    let class =
        AnyClass::get(c"CATapDescription").ok_or(TapError::CoreAudio("CATapDescription", 0))?;
    let numbers: Vec<Retained<NSNumber>> = processes
        .iter()
        .map(|process| NSNumber::numberWithUnsignedInt(process.object))
        .collect();
    let objects = NSArray::from_retained_slice(&numbers);
    // SAFETY: `CATapDescription` implements `initStereoMixdownOfProcesses:` with an array of
    // numbers (`CATapDescription.h`).
    let description: Option<Retained<AnyObject>> = unsafe {
        let allocated: Allocated<AnyObject> = msg_send![class, alloc];
        msg_send![allocated, initStereoMixdownOfProcesses: &*objects]
    };
    let description = description.ok_or(TapError::CoreAudio("initStereoMixdownOfProcesses", 0))?;
    // SAFETY: Properties declared in `CATapDescription.h`.
    let uuid: Option<Retained<NSUUID>> = unsafe {
        let () = msg_send![&*description, setPrivate: true];
        let () = msg_send![&*description, setMuteBehavior: TAP_UNMUTED];
        msg_send![&*description, UUID]
    };
    let uuid = uuid.ok_or(TapError::CoreAudio("CATapDescription.UUID", 0))?;
    Ok((description, uuid.UUIDString()))
}

fn aggregate_description(
    output: &NSString,
    tap: &NSString,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let key = NSString::from_str;
    let sub_device = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key("uid")], &[output]);
    let yes = NSNumber::numberWithBool(true);
    let no = NSNumber::numberWithBool(false);
    let sub_tap = NSDictionary::<NSString, AnyObject>::from_slices(
        &[&*key("uid"), &*key("drift")],
        &[tap, &yes],
    );
    let sub_devices = NSArray::from_retained_slice(&[sub_device]);
    let taps = NSArray::from_retained_slice(&[sub_tap]);
    let name = key("openAudioLibrary capture");
    let uid = NSUUID::new().UUIDString();
    // Keys from `AudioHardware.h`: name, uid, master (main sub device), private, stacked,
    // tapautostart, subdevices, taps. Without tapautostart the device runs from the start and
    // delivers silence while nothing plays; with it the start would wait for the first sound,
    // but the automatic recording only starts playback once the capture runs.
    NSDictionary::from_slices(
        &[
            &*key("name"),
            &*key("uid"),
            &*key("master"),
            &*key("private"),
            &*key("stacked"),
            &*key("tapautostart"),
            &*key("subdevices"),
            &*key("taps"),
        ],
        &[&*name, &*uid, output, &yes, &no, &no, &*sub_devices, &*taps],
    )
}

/// Inputs the ring holds at most: about 44 s at 512 frames per `IOProc` call.
const RING_PACKETS: usize = 4096;
/// Samples the ring holds at most: 8 s of 48 kHz stereo.
const RING_SAMPLES: usize = 8 * SAMPLE_RATE as usize * CHANNELS as usize;
/// Pause of the reading thread while the ring is empty.
const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// One `IOProc` input in the ring; its samples follow those of the input before.
#[derive(Default)]
struct Slot {
    position: AtomicU64,
    time: AtomicU64,
    frames: AtomicU32,
    timestamp_error: AtomicBool,
}

/// Hands the `IOProc` input to the reading thread without a lock and without allocating
/// memory in Core Audio's real-time thread; one writer (the `IOProc`) and one reader. A
/// lock shared with the normal-priority reader, or an allocation, can delay the `IOProc`,
/// and Core Audio then skips a cycle, which the recording shows as a gap.
struct Ring {
    slots: Box<[Slot]>,
    samples: Box<[AtomicI16]>,
    /// Counters of written and read inputs and samples; the writer advances the first two,
    /// the reader the last two.
    written_packets: AtomicUsize,
    written_samples: AtomicUsize,
    read_packets: AtomicUsize,
    read_samples: AtomicUsize,
    /// Inputs that did not fit; the device positions show the loss as a gap.
    dropped: AtomicU64,
}

impl Ring {
    fn new() -> Self {
        Self {
            slots: (0..RING_PACKETS).map(|_| Slot::default()).collect(),
            samples: (0..RING_SAMPLES).map(|_| AtomicI16::new(0)).collect(),
            written_packets: AtomicUsize::new(0),
            written_samples: AtomicUsize::new(0),
            read_packets: AtomicUsize::new(0),
            read_samples: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// Writes one input of `count` samples; only the `IOProc` calls this.
    fn push(
        &self,
        position: u64,
        time: u64,
        frames: u32,
        timestamp_error: bool,
        count: usize,
        samples: impl Iterator<Item = i16>,
    ) {
        let packets = self.written_packets.load(Ordering::Relaxed);
        let first = self.written_samples.load(Ordering::Relaxed);
        let full = packets - self.read_packets.load(Ordering::Acquire) >= self.slots.len()
            || first + count - self.read_samples.load(Ordering::Acquire) > self.samples.len();
        if full {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        for (offset, sample) in samples.take(count).enumerate() {
            if let Some(cell) = self.sample(first + offset) {
                cell.store(sample, Ordering::Relaxed);
            }
        }
        let Some(slot) = self.slot(packets) else {
            return;
        };
        slot.position.store(position, Ordering::Relaxed);
        slot.time.store(time, Ordering::Relaxed);
        slot.frames.store(frames, Ordering::Relaxed);
        slot.timestamp_error
            .store(timestamp_error, Ordering::Relaxed);
        self.written_samples.store(first + count, Ordering::Relaxed);
        self.written_packets.store(packets + 1, Ordering::Release);
    }

    /// Cell of sample counter `index`; the modulo keeps it inside the ring.
    fn sample(&self, index: usize) -> Option<&AtomicI16> {
        self.samples.get(index % self.samples.len())
    }

    /// Slot of input counter `index`; the modulo keeps it inside the ring.
    fn slot(&self, index: usize) -> Option<&Slot> {
        self.slots.get(index % self.slots.len())
    }

    fn is_empty(&self) -> bool {
        self.written_packets.load(Ordering::Acquire) == self.read_packets.load(Ordering::Relaxed)
    }

    /// Takes all inputs written so far; only the reading thread calls this.
    fn take(&self) -> Vec<Packet> {
        let end = self.written_packets.load(Ordering::Acquire);
        let mut packets = self.read_packets.load(Ordering::Relaxed);
        let mut next = self.read_samples.load(Ordering::Relaxed);
        let mut result = Vec::with_capacity(end - packets);
        while packets < end {
            let Some(slot) = self.slot(packets) else {
                break;
            };
            let frames = slot.frames.load(Ordering::Relaxed);
            let count = usize::try_from(frames).unwrap_or(0) * usize::from(CHANNELS);
            let samples = (next..next + count)
                .map(|index| {
                    self.sample(index)
                        .map_or(0, |cell| cell.load(Ordering::Relaxed))
                })
                .collect();
            result.push(Packet {
                position: slot.position.load(Ordering::Relaxed),
                time: slot.time.load(Ordering::Relaxed),
                frames,
                flags: Flags {
                    silent: false,
                    discontinuity: false,
                    timestamp_error: slot.timestamp_error.load(Ordering::Relaxed),
                },
                samples,
            });
            next += count;
            packets += 1;
            self.read_samples.store(next, Ordering::Release);
            self.read_packets.store(packets, Ordering::Release);
        }
        result
    }
}

struct Feed {
    ring: Ring,
    /// Input that does not match the format; the recording stops with it.
    error: Mutex<Option<String>>,
    interleaved: bool,
    /// Calls of the `IOProc`, for the log when no packet arrives.
    calls: AtomicU64,
    /// Calls that delivered no usable samples.
    empty: AtomicU64,
    /// Layout of the first input the `IOProc` received.
    first_input: Mutex<Option<String>>,
}

impl Feed {
    fn new(interleaved: bool) -> Self {
        Self {
            ring: Ring::new(),
            error: Mutex::new(None),
            interleaved,
            calls: AtomicU64::new(0),
            empty: AtomicU64::new(0),
            first_input: Mutex::new(None),
        }
    }

    /// What the `IOProc` has received so far, for the log.
    fn summary(&self) -> String {
        let first = self
            .first_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| "none".to_owned());
        format!(
            "IOProc calls {}, without samples {}, not taken because the ring was full {}, first input: {first}",
            self.calls.load(Ordering::Relaxed),
            self.empty.load(Ordering::Relaxed),
            self.ring.dropped.load(Ordering::Relaxed)
        )
    }

    /// Records the first error; it ends the recording, so the lock here does not matter.
    fn fail(&self, message: String) {
        let mut error = self.error.lock().unwrap_or_else(PoisonError::into_inner);
        if error.is_none() {
            *error = Some(message);
        }
    }

    fn take_error(&self) -> Option<String> {
        self.error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

fn to_sample(value: f32) -> i16 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "The value is clamped to the i16 range before the conversion"
    )]
    let sample = (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
    sample
}

/// Writes one `IOProc` input into the ring; `Ok(false)` if it holds no samples. Runs in
/// Core Audio's real-time thread: no allocation and no lock except on an error.
///
/// # Safety
///
/// `input` and `time` come from Core Audio and are valid for the duration of the call.
unsafe fn push_input(
    feed: &Feed,
    input: *const AudioBufferList,
    time: *const AudioTimeStamp,
) -> Result<bool, String> {
    if input.is_null() || time.is_null() {
        return Ok(false);
    }
    // SAFETY: See the function contract.
    let (list, time) = unsafe { (&*input, &*time) };
    let count = list.count as usize;
    if count == 0 {
        return Ok(false);
    }
    // SAFETY: `AudioBufferList` holds `count` buffers one after the other.
    let buffers = unsafe { std::slice::from_raw_parts(list.buffers.as_ptr(), count) };
    let channels = usize::from(CHANNELS);
    let float = std::mem::size_of::<f32>();
    let frames = if feed.interleaved {
        let [buffer] = buffers else {
            return Err(format!(
                "{count} input buffers, expected 1 interleaved buffer"
            ));
        };
        if buffer.channels as usize != channels {
            return Err(format!(
                "{} channels in the input buffer, expected {channels}",
                buffer.channels
            ));
        }
        buffer.byte_size as usize / (float * channels)
    } else {
        if count != channels || buffers.iter().any(|buffer| buffer.channels != 1) {
            return Err(format!(
                "{count} input buffers, expected {channels} mono buffers"
            ));
        }
        buffers
            .iter()
            .map(|buffer| buffer.byte_size as usize / float)
            .min()
            .unwrap_or(0)
    };
    if frames == 0 || buffers.iter().any(|buffer| buffer.data.is_null()) {
        return Ok(false);
    }
    let valid_time = time.flags & TIME_STAMP_HOST_TIME_VALID != 0 && time.host_time != 0;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The device sample time counts frames from zero upwards"
    )]
    let position = time.sample_time.max(0.0) as u64;
    let host = if valid_time {
        host_to_ticks(time.host_time)
    } else {
        0
    };
    let packet_frames = u32::try_from(frames).unwrap_or(u32::MAX);
    if let (true, [buffer]) = (feed.interleaved, buffers) {
        // SAFETY: The buffer holds `frames * channels` floats.
        let data =
            unsafe { std::slice::from_raw_parts(buffer.data.cast::<f32>(), frames * channels) };
        let samples = data.iter().map(|&value| to_sample(value));
        feed.ring.push(
            position,
            host,
            packet_frames,
            !valid_time,
            frames * channels,
            samples,
        );
    } else {
        let [left, right] = buffers else {
            return Err(format!("{count} input buffers, expected 2 mono buffers"));
        };
        // SAFETY: Each buffer holds at least `frames` floats.
        let (left, right) = unsafe {
            (
                std::slice::from_raw_parts(left.data.cast::<f32>(), frames),
                std::slice::from_raw_parts(right.data.cast::<f32>(), frames),
            )
        };
        let samples = left
            .iter()
            .zip(right)
            .flat_map(|(&left, &right)| [to_sample(left), to_sample(right)]);
        feed.ring.push(
            position,
            host,
            packet_frames,
            !valid_time,
            frames * channels,
            samples,
        );
    }
    Ok(true)
}

/// Layout of an `IOProc` input: buffers with channels, bytes and whether data is there, and the
/// flags of the time stamp.
///
/// # Safety
///
/// `input` and `time` come from Core Audio and are valid for the duration of the call.
unsafe fn describe_input(input: *const AudioBufferList, time: *const AudioTimeStamp) -> String {
    if input.is_null() {
        return "no buffer list".to_owned();
    }
    // SAFETY: See the function contract.
    let list = unsafe { &*input };
    // SAFETY: `AudioBufferList` holds `count` buffers one after the other.
    let buffers = unsafe { std::slice::from_raw_parts(list.buffers.as_ptr(), list.count as usize) };
    let buffers: Vec<String> = buffers
        .iter()
        .map(|buffer| {
            format!(
                "{} ch/{} bytes/{}",
                buffer.channels,
                buffer.byte_size,
                if buffer.data.is_null() {
                    "no data"
                } else {
                    "data"
                }
            )
        })
        .collect();
    let flags = if time.is_null() {
        "no time stamp".to_owned()
    } else {
        // SAFETY: See the function contract.
        let time = unsafe { &*time };
        format!("time flags {:#x}, host time {}", time.flags, time.host_time)
    };
    format!("{} buffer(s) [{}], {flags}", list.count, buffers.join(", "))
}

unsafe extern "C" fn io_proc(
    _device: AudioObjectId,
    _now: *const AudioTimeStamp,
    input: *const AudioBufferList,
    input_time: *const AudioTimeStamp,
    _output: *mut AudioBufferList,
    _output_time: *const AudioTimeStamp,
    client: *mut c_void,
) -> OsStatus {
    if client.is_null() {
        return 0;
    }
    // SAFETY: `client` is the `Feed` that `TapSource` keeps alive until the IOProc is destroyed.
    let feed = unsafe { &*client.cast::<Feed>() };
    if feed.calls.fetch_add(1, Ordering::Relaxed) == 0 {
        // SAFETY: Core Audio's arguments are valid during the call.
        let layout = unsafe { describe_input(input, input_time) };
        *feed
            .first_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(layout);
    }
    // SAFETY: Core Audio's arguments are valid during the call.
    match unsafe { push_input(feed, input, input_time) } {
        Ok(true) => {}
        Ok(false) => {
            feed.empty.fetch_add(1, Ordering::Relaxed);
        }
        Err(message) => feed.fail(message),
    }
    0
}

/// Running process tap with its aggregate device.
pub(super) struct TapSource {
    tap: AudioObjectId,
    aggregate: AudioObjectId,
    io_proc: IoProcId,
    feed: Arc<Feed>,
    processes: Vec<OwnProcess>,
    started: u64,
    pending: Vec<Packet>,
    last_alive_check: Instant,
    /// The reading thread runs at the quality-of-service class user-interactive.
    reader_priority_set: bool,
}

// SAFETY: The Core Audio handles are plain object IDs; `io_proc` is only used for stop and
// destroy, which Core Audio allows from any thread.
unsafe impl Send for TapSource {}

impl TapSource {
    /// Taps the audio objects of the own process `own` and waits for the first packet.
    pub(super) fn open(own: libc::pid_t) -> Result<Self, Error> {
        let processes = own_processes(own)?;
        if processes.is_empty() {
            return Err(TapError::NoAudioProcess.into());
        }
        let (description, tap_uid) = tap_description(&processes)?;
        let mut tap = 0;
        // SAFETY: `description` is a valid `CATapDescription`; `tap` is an output on the stack.
        let status = unsafe {
            AudioHardwareCreateProcessTap(Retained::as_ptr(&description).cast_mut(), &raw mut tap)
        };
        check("AudioHardwareCreateProcessTap", status)?;
        let mut source = TapSource {
            tap,
            aggregate: 0,
            io_proc: std::ptr::null_mut(),
            feed: Arc::new(Feed::new(true)),
            processes,
            started: 0,
            pending: Vec::new(),
            last_alive_check: Instant::now(),
            reader_priority_set: false,
        };
        let format: StreamDescription = property(tap, TAP_FORMAT, "kAudioTapPropertyFormat")?;
        let interleaved = format.format_flags & FORMAT_FLAG_NON_INTERLEAVED == 0;
        #[expect(
            clippy::float_cmp,
            reason = "Core Audio reports the nominal rate exactly"
        )]
        let supported = format.format_id == FORMAT_LINEAR_PCM
            && format.format_flags & FORMAT_FLAG_FLOAT != 0
            && format.bits_per_channel == 32
            && format.channels_per_frame == u32::from(CHANNELS)
            && format.sample_rate == f64::from(SAMPLE_RATE);
        if !supported {
            return Err(TapError::Format {
                rate: format.sample_rate,
                channels: format.channels_per_frame,
                bits: format.bits_per_channel,
            }
            .into());
        }
        source.feed = Arc::new(Feed::new(interleaved));
        let output = default_output_uid()?;
        let aggregate = aggregate_description(&output, &tap_uid);
        // SAFETY: `NSDictionary` is toll-free bridged to `CFDictionaryRef`.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(
                Retained::as_ptr(&aggregate).cast(),
                &raw mut source.aggregate,
            )
        };
        check("AudioHardwareCreateAggregateDevice", status)?;
        crate::app_log::debug(
            crate::app_log::Area::Recording,
            format!(
                "Process tap {} ({} Hz, {} channels, {} bit, flags {:#x}) in aggregate device {} on output {output}",
                source.tap,
                format.sample_rate,
                format.channels_per_frame,
                format.bits_per_channel,
                format.format_flags,
                source.aggregate
            ),
        );
        let client = Arc::as_ptr(&source.feed).cast_mut().cast::<c_void>();
        // SAFETY: `client` stays valid while `source` holds the feed; the IOProc is destroyed in
        // `Drop` before the feed.
        let status = unsafe {
            AudioDeviceCreateIOProcID(source.aggregate, io_proc, client, &raw mut source.io_proc)
        };
        check("AudioDeviceCreateIOProcID", status)?;
        // SAFETY: Device and IOProc were created above.
        check("AudioDeviceStart", unsafe {
            AudioDeviceStart(source.aggregate, source.io_proc)
        })?;
        crate::app_log::debug(
            crate::app_log::Area::Recording,
            format!(
                "Aggregate device started: {}",
                aggregate_state(source.aggregate, source.io_proc)
            ),
        );
        source.await_first_packet()?;
        Ok(source)
    }

    /// Sets the recording start to the timestamp of the first packet, as the Windows capture
    /// does: nothing is lost in the start-up time, so it is not a gap.
    fn await_first_packet(&mut self) -> Result<(), Error> {
        let deadline = Instant::now() + FIRST_PACKET_WAIT;
        loop {
            let packets = self.take(deadline.saturating_duration_since(Instant::now()))?;
            if let Some(first) = packets.first() {
                crate::app_log::debug(
                    crate::app_log::Area::Recording,
                    format!(
                        "First packet from the process tap: {} frames; {}",
                        first.frames,
                        self.feed.summary()
                    ),
                );
                self.started = first.time;
                self.pending = packets;
                return Ok(());
            }
            if Instant::now() >= deadline {
                crate::app_log::info(
                    crate::app_log::Area::Recording,
                    format!(
                        "No packet from the process tap: {}; aggregate device: {}",
                        self.feed.summary(),
                        aggregate_state(self.aggregate, self.io_proc)
                    ),
                );
                return Err(Error::NoFirstPacket);
            }
        }
    }

    /// Packets that arrived until now, waiting up to `wait` for the first.
    fn take(&self, wait: Duration) -> Result<Vec<Packet>, Error> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(message) = self.feed.take_error() {
                return Err(TapError::Input(message).into());
            }
            let now = Instant::now();
            if !self.feed.ring.is_empty() || now >= deadline {
                return Ok(self.feed.ring.take());
            }
            std::thread::sleep(POLL_INTERVAL.min(deadline - now));
        }
    }

    /// Raises the reading thread once to the quality-of-service class user-interactive, so
    /// that it empties the ring in time; the `IOProc` itself runs in Core Audio's real-time
    /// thread.
    fn raise_reader_priority(&mut self) {
        if std::mem::replace(&mut self.reader_priority_set, true) {
            return;
        }
        // SAFETY: Changes only the quality-of-service class of the calling thread.
        let status = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
        crate::app_log::debug(
            crate::app_log::Area::Recording,
            if status == 0 {
                "Reading thread of the process tap runs at QoS user-interactive".to_owned()
            } else {
                format!("Reading thread of the process tap keeps its QoS class (error {status})")
            },
        );
    }

    /// True while at least one tapped process is still running.
    fn any_alive(&self) -> bool {
        self.processes.iter().any(|process| {
            // SAFETY: Signal 0 only checks whether the process exists.
            let result = unsafe { libc::kill(process.pid, 0) };
            result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        })
    }
}

impl Source for TapSource {
    fn start_time(&self) -> u64 {
        self.started
    }

    fn now(&self) -> u64 {
        now()
    }

    fn next(&mut self) -> Result<Step, Error> {
        self.raise_reader_priority();
        if !self.pending.is_empty() {
            return Ok(Step::Data(std::mem::take(&mut self.pending)));
        }
        let packets = self.take(READ_WAIT)?;
        if self.last_alive_check.elapsed() >= ALIVE_CHECK {
            self.last_alive_check = Instant::now();
            if !self.any_alive() {
                return Ok(Step::TargetExited(packets));
            }
        }
        Ok(Step::Data(packets))
    }

    fn read_timing(&self) -> Option<ReadTiming> {
        None
    }

    fn drain(&mut self) -> Result<Vec<Packet>, Error> {
        let mut packets = std::mem::take(&mut self.pending);
        packets.extend(self.take(Duration::ZERO)?);
        Ok(packets)
    }
}

impl Drop for TapSource {
    fn drop(&mut self) {
        let mut failures = Vec::new();
        // SAFETY: Each handle was created by this source and is released once.
        unsafe {
            if !self.io_proc.is_null() {
                let status = AudioDeviceStop(self.aggregate, self.io_proc);
                if status != 0 {
                    failures.push(format!("AudioDeviceStop {status}"));
                }
                let status = AudioDeviceDestroyIOProcID(self.aggregate, self.io_proc);
                if status != 0 {
                    failures.push(format!("AudioDeviceDestroyIOProcID {status}"));
                }
            }
            if self.aggregate != 0 {
                let status = AudioHardwareDestroyAggregateDevice(self.aggregate);
                if status != 0 {
                    failures.push(format!("AudioHardwareDestroyAggregateDevice {status}"));
                }
            }
            let status = AudioHardwareDestroyProcessTap(self.tap);
            if status != 0 {
                failures.push(format!("AudioHardwareDestroyProcessTap {status}"));
            }
        }
        if !failures.is_empty() {
            crate::app_log::info(
                crate::app_log::Area::Recording,
                format!("Process tap not released cleanly: {}", failures.join(", ")),
            );
        }
    }
}

/// Why the process tap cannot record.
#[derive(Debug)]
pub enum TapError {
    /// A Core Audio step failed with the given `OSStatus`.
    CoreAudio(&'static str, i32),
    /// Core Audio lists no audio process object whose responsible process is this app.
    NoAudioProcess,
    /// The lookup of the responsible process is not available.
    ResponsibleUnavailable,
    /// The tap delivers a format other than 48 kHz stereo float.
    Format { rate: f64, channels: u32, bits: u32 },
    /// The tap delivered input that does not match its format.
    Input(String),
    /// The output device for the aggregate device is not available.
    Device(String),
}

impl From<TapError> for Error {
    fn from(error: TapError) -> Self {
        Error::Tap(error)
    }
}

impl std::fmt::Display for TapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TapError::CoreAudio(step, status) => f.write_str(&trf!(
                "{step} fehlgeschlagen (OSStatus {status})",
                "{step} failed (OSStatus {status})"
            )),
            TapError::NoAudioProcess => f.write_str(tr!(
                "Core Audio führt keinen Audioprozess dieser App; ohne eindeutige Zuordnung wird nicht aufgenommen",
                "Core Audio lists no audio process of this app; without a clear assignment nothing is recorded"
            )),
            TapError::ResponsibleUnavailable => f.write_str(tr!(
                "Die Zuordnung der WebKit-Prozesse zur App ist auf diesem macOS nicht möglich; es wird nicht aufgenommen",
                "The WebKit processes cannot be assigned to the app on this macOS; nothing is recorded"
            )),
            TapError::Format {
                rate,
                channels,
                bits,
            } => f.write_str(&trf!(
                "Format des Ausgabegeräts wird nicht unterstützt ({rate} Hz, {channels} Kanäle, {bits} Bit); nötig sind 48000 Hz Stereo",
                "Output device format is not supported ({rate} Hz, {channels} channels, {bits} bit); 48000 Hz stereo is required"
            )),
            TapError::Input(message) => f.write_str(&trf!(
                "Eingabe des Prozess-Taps passt nicht zum Format: {message}",
                "input of the process tap does not match its format: {message}"
            )),
            TapError::Device(message) => f.write_str(message),
        }
    }
}

#[cfg(test)]
mod ring_tests {
    use super::{Ordering, Ring, CHANNELS, RING_PACKETS, RING_SAMPLES};

    fn push(ring: &Ring, position: u64, frames: u32, value: i16) {
        let count = frames as usize * usize::from(CHANNELS);
        ring.push(
            position,
            position * 10,
            frames,
            false,
            count,
            std::iter::repeat_n(value, count),
        );
    }

    #[test]
    fn inputs_come_out_in_order_with_their_samples() {
        let ring = Ring::new();
        push(&ring, 0, 512, 1);
        push(&ring, 512, 256, 2);
        let packets = ring.take();
        assert_eq!(packets.len(), 2);
        assert_eq!(
            (packets[0].position, packets[0].time, packets[0].frames),
            (0, 0, 512)
        );
        assert_eq!(packets[0].samples, vec![1; 1024]);
        assert_eq!((packets[1].position, packets[1].frames), (512, 256));
        assert_eq!(packets[1].samples, vec![2; 512]);
        assert!(ring.is_empty());
        assert!(ring.take().is_empty());
    }

    #[test]
    fn samples_wrap_around_the_end_of_the_ring() {
        let ring = Ring::new();
        let frames = 4096_u32;
        let per_input = frames as usize * usize::from(CHANNELS);
        // Several passes over the whole sample ring, read in between.
        let inputs = 3 * RING_SAMPLES / per_input + 7;
        for index in 0..inputs {
            let value = i16::try_from(index % 1000).unwrap();
            push(&ring, index as u64 * u64::from(frames), frames, value);
            let packets = ring.take();
            assert_eq!(packets.len(), 1);
            assert_eq!(packets[0].samples, vec![value; per_input]);
        }
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_full_ring_drops_the_input_and_counts_it() {
        let ring = Ring::new();
        for index in 0..RING_PACKETS {
            push(&ring, index as u64, 1, 0);
        }
        push(&ring, 9999, 1, 0);
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 1);
        assert_eq!(ring.take().len(), RING_PACKETS);
        // Too many samples for the free space.
        let ring = Ring::new();
        push(&ring, 0, u32::try_from(RING_SAMPLES / 2).unwrap(), 5);
        push(&ring, 1, 1, 6);
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 1);
        let packets = ring.take();
        assert_eq!(packets.len(), 1);
        // After reading there is room again.
        push(&ring, 2, 1, 7);
        assert_eq!(ring.take()[0].samples, vec![7, 7]);
    }
}
