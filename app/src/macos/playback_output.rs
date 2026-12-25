//! Output of the tag editor's player on the default output device through the default output
//! audio unit (`kAudioUnitSubType_DefaultOutput`). Counterpart of the WASAPI output in
//! `playback/output.rs` on Windows, with the same interface: a buffer of 200 ms that the
//! player thread fills, start, pause, reset, and the frames the device has played.
//!
//! The audio unit pulls samples in its real-time thread through a render callback. That
//! callback takes no lock and allocates nothing; it reads from a ring of atomics that only the
//! player thread writes (single producer, single consumer). Constants and layouts follow the
//! macOS SDK headers `AudioComponent.h`, `AudioUnitProperties.h`, `AUComponent.h`,
//! `AudioOutputUnit.h` and `AudioHardware.h`.

#![allow(unsafe_code, reason = "AudioUnit calls and the render callback")]

use std::{
    ffi::c_void,
    io,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc,
    },
};

use crate::macos::audio_toolbox::{check, float_format, AudioBufferList};
use crate::macos::core_audio::{self, address, code, OsStatus, SCOPE_GLOBAL, SCOPE_OUTPUT};

type AudioComponent = *mut c_void;
type AudioUnit = *mut c_void;

#[repr(C)]
struct ComponentDescription {
    component_type: u32,
    sub_type: u32,
    manufacturer: u32,
    flags: u32,
    flags_mask: u32,
}

type RenderProc = unsafe extern "C" fn(
    refcon: *mut c_void,
    flags: *mut u32,
    timestamp: *const c_void,
    bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OsStatus;

#[repr(C)]
struct RenderCallback {
    procedure: RenderProc,
    refcon: *mut c_void,
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(
        after: AudioComponent,
        description: *const ComponentDescription,
    ) -> AudioComponent;
    fn AudioComponentInstanceNew(component: AudioComponent, unit: *mut AudioUnit) -> OsStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OsStatus;
    fn AudioUnitSetProperty(
        unit: AudioUnit,
        property: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> OsStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OsStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OsStatus;
    fn AudioOutputUnitStart(unit: AudioUnit) -> OsStatus;
    fn AudioOutputUnitStop(unit: AudioUnit) -> OsStatus;
}

const TYPE_OUTPUT: u32 = code(*b"auou");
const SUB_TYPE_DEFAULT_OUTPUT: u32 = code(*b"def ");
const MANUFACTURER_APPLE: u32 = code(*b"appl");
const PROPERTY_STREAM_FORMAT: u32 = 8;
const PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
const UNIT_SCOPE_INPUT: u32 = 1;
const DEVICE_LATENCY: u32 = code(*b"ltnc");
const DEVICE_SAFETY_OFFSET: u32 = code(*b"saft");
const DEVICE_BUFFER_FRAME_SIZE: u32 = code(*b"fsiz");
const DEVICE_NOMINAL_SAMPLE_RATE: u32 = code(*b"nsrt");

/// The audio unit always gets two channels: a mono file is played on both, as the audio
/// engine does on Windows.
const UNIT_CHANNELS: u16 = 2;

/// Buffer length: 200 ms, as on Windows.
const BUFFER_MS: u32 = 200;

/// Room behind the buffer for frames that were handed to the device but not heard yet when
/// playback pauses; they are played again on resume. One second covers the latency of
/// Bluetooth devices.
const REPLAY_MS: u32 = 1000;

/// Nothing to start on macOS; kept so the player runs the same on both systems. `Drop` has
/// nothing to undo.
pub struct Runtime {
    /// Keeps `Runtime` on the thread that started it, as on Windows.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Runtime {
    /// # Errors
    ///
    /// None on macOS; the signature matches Windows.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Same signature as on Windows, where starting COM can fail"
    )]
    pub fn start() -> io::Result<Self> {
        Ok(Self {
            _thread: std::marker::PhantomData,
        })
    }
}

/// State shared with the render callback.
struct Ring {
    /// Interleaved samples of the file's channel count as `f32` bits.
    samples: Box<[AtomicU32]>,
    channels: u16,
    /// Samples written and read since the stream was opened; only growing, except that a
    /// pause sets `read` back by what was not heard yet.
    written: AtomicU64,
    read: AtomicU64,
    /// Frames of the file the callback handed to the device since the last reset.
    consumed: AtomicU64,
    /// Frames the callback rendered since the last start, silence included.
    rendered: AtomicU64,
}

impl Ring {
    fn slot(&self, position: u64) -> Option<&AtomicU32> {
        let length = self.samples.len() as u64;
        self.samples
            .get(usize::try_from(position % length.max(1)).unwrap_or(0))
    }
}

/// Fills the device buffer from the ring, silence where the ring is empty.
///
/// # Safety
///
/// `refcon` is the `Ring` of an open [`Output`], `data` the buffer list the audio unit passes.
unsafe extern "C" fn render(
    refcon: *mut c_void,
    _flags: *mut u32,
    _timestamp: *const c_void,
    _bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OsStatus {
    // SAFETY: Under the contract of this function; the ring outlives the audio unit.
    let ring = unsafe { &*refcon.cast::<Ring>() };
    // SAFETY: The audio unit passes a valid list with one interleaved buffer of float samples
    // (the stream format set in `Output::open`), aligned for `f32`.
    let out = unsafe {
        let Some(list) = data.as_mut() else {
            return 0;
        };
        let buffer = &mut list.buffers[0];
        if buffer.data.is_null() {
            return 0;
        }
        std::slice::from_raw_parts_mut(
            buffer.data.cast::<f32>(),
            buffer.data_byte_size as usize / 4,
        )
    };
    let width = u64::from(ring.channels);
    let read = ring.read.load(Ordering::Relaxed);
    let available = ring.written.load(Ordering::Acquire).saturating_sub(read) / width;
    let wanted = u64::from(frames).min((out.len() / usize::from(UNIT_CHANNELS)) as u64);
    let taken = available.min(wanted);
    for (frame, target) in out.chunks_exact_mut(usize::from(UNIT_CHANNELS)).enumerate() {
        let frame = frame as u64;
        if frame < taken {
            let at = read + frame * width;
            let left = ring
                .slot(at)
                .map_or(0.0, |slot| f32::from_bits(slot.load(Ordering::Relaxed)));
            let right = if width == 1 {
                left
            } else {
                ring.slot(at + 1)
                    .map_or(0.0, |slot| f32::from_bits(slot.load(Ordering::Relaxed)))
            };
            if let [first, second] = target {
                *first = left;
                *second = right;
            }
        } else {
            target.fill(0.0);
        }
    }
    ring.read.store(read + taken * width, Ordering::Release);
    ring.consumed.fetch_add(taken, Ordering::Release);
    ring.rendered.fetch_add(wanted, Ordering::Release);
    0
}

/// An initialised output stream; not started until [`Output::start`].
pub struct Output {
    unit: AudioUnit,
    ring: Arc<Ring>,
    /// Frames of the file the buffer holds.
    size: u32,
    /// Frames between handing a frame to the device and hearing it, at the file's rate.
    latency: u64,
    /// Frames heard before the last pause since the last reset.
    heard: u64,
    /// Frames the ring keeps behind the buffer for replaying after a pause.
    replay: u64,
}

impl Output {
    /// Opens the default output device for 32-bit float samples at `rate` and `channels`. The
    /// audio unit converts the rate to the device's rate.
    ///
    /// # Errors
    ///
    /// No output device or the format is refused.
    pub fn open(rate: u32, channels: u16) -> io::Result<Self> {
        let size = rate * BUFFER_MS / 1000;
        let room = u64::from(rate) * u64::from(BUFFER_MS + REPLAY_MS) / 1000;
        let ring = Arc::new(Ring {
            samples: (0..room * u64::from(channels))
                .map(|_| AtomicU32::new(0))
                .collect(),
            channels,
            written: AtomicU64::new(0),
            read: AtomicU64::new(0),
            consumed: AtomicU64::new(0),
            rendered: AtomicU64::new(0),
        });
        let description = ComponentDescription {
            component_type: TYPE_OUTPUT,
            sub_type: SUB_TYPE_DEFAULT_OUTPUT,
            manufacturer: MANUFACTURER_APPLE,
            flags: 0,
            flags_mask: 0,
        };
        // SAFETY: The description is a local that outlives the call.
        let component =
            unsafe { AudioComponentFindNext(std::ptr::null_mut(), &raw const description) };
        if component.is_null() {
            return Err(io::Error::other(crate::tr!(
                "Keine Audioausgabe von macOS gefunden",
                "No macOS audio output found"
            )));
        }
        let mut unit = std::ptr::null_mut();
        // SAFETY: `unit` is an output on the stack.
        check("AudioComponentInstanceNew", unsafe {
            AudioComponentInstanceNew(component, &raw mut unit)
        })?;
        let mut output = Self {
            unit,
            ring,
            size,
            latency: 0,
            heard: 0,
            replay: u64::from(rate) * u64::from(REPLAY_MS) / 1000,
        };
        let format = float_format(rate, UNIT_CHANNELS);
        // SAFETY: `format` is a local that outlives the call; the unit copies it.
        check("Stream format of the output", unsafe {
            AudioUnitSetProperty(
                output.unit,
                PROPERTY_STREAM_FORMAT,
                UNIT_SCOPE_INPUT,
                0,
                (&raw const format).cast(),
                crate::numeric::size_u32(&format),
            )
        })?;
        let callback = RenderCallback {
            procedure: render,
            refcon: Arc::as_ptr(&output.ring).cast_mut().cast(),
        };
        // SAFETY: The ring lives in `output` until the unit is disposed in `Drop`.
        check("Render callback of the output", unsafe {
            AudioUnitSetProperty(
                output.unit,
                PROPERTY_SET_RENDER_CALLBACK,
                UNIT_SCOPE_INPUT,
                0,
                (&raw const callback).cast(),
                crate::numeric::size_u32(&callback),
            )
        })?;
        // SAFETY: Plain call on the configured unit.
        check("AudioUnitInitialize", unsafe {
            AudioUnitInitialize(output.unit)
        })?;
        output.latency = device_latency(rate);
        Ok(output)
    }

    /// Frames still queued and not yet handed to the device.
    ///
    /// # Errors
    ///
    /// None; the signature matches Windows.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Same signature as on Windows, where the device can disappear"
    )]
    pub fn padding(&self) -> io::Result<u32> {
        let queued = self
            .ring
            .written
            .load(Ordering::Acquire)
            .saturating_sub(self.ring.read.load(Ordering::Acquire))
            / u64::from(self.ring.channels);
        Ok(u32::try_from(queued).unwrap_or(u32::MAX))
    }

    /// Frames the device has played since the stream was opened or last reset. As on
    /// Windows this counts only what has left the device, not what was handed to it, so the
    /// end of a file is not cut off by stopping too early.
    ///
    /// # Errors
    ///
    /// None; the signature matches Windows.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Same signature as on Windows, where the device can disappear"
    )]
    pub fn played(&self) -> io::Result<u64> {
        let rendered = self.ring.rendered.load(Ordering::Acquire);
        let consumed = self.ring.consumed.load(Ordering::Acquire);
        Ok(consumed.min(self.heard + rendered.saturating_sub(self.latency)))
    }

    /// Frames that can be written now.
    ///
    /// # Errors
    ///
    /// None; the signature matches Windows.
    pub fn free(&self) -> io::Result<u32> {
        Ok(self.size.saturating_sub(self.padding()?))
    }

    /// Queues whole frames of interleaved `samples`; at most [`Output::free`] frames, anything
    /// beyond is not written.
    ///
    /// # Errors
    ///
    /// None; the signature matches Windows.
    pub fn write(&mut self, samples: &[f32]) -> io::Result<u32> {
        let width = usize::from(self.ring.channels);
        let frames = u32::try_from(samples.len() / width)
            .unwrap_or(u32::MAX)
            .min(self.free()?);
        let written = self.ring.written.load(Ordering::Relaxed);
        for (offset, value) in samples.iter().take(frames as usize * width).enumerate() {
            if let Some(slot) = self.ring.slot(written + offset as u64) {
                slot.store(value.to_bits(), Ordering::Relaxed);
            }
        }
        self.ring.written.store(
            written + u64::from(frames) * width as u64,
            Ordering::Release,
        );
        Ok(frames)
    }

    /// Starts or resumes playback of the queued frames.
    ///
    /// # Errors
    ///
    /// The device refuses to start.
    pub fn start(&self) -> io::Result<()> {
        // SAFETY: Plain call on an initialised unit.
        check("AudioOutputUnitStart", unsafe {
            AudioOutputUnitStart(self.unit)
        })
    }

    /// Pauses; queued frames stay for the next [`Output::start`]. Frames handed to the device
    /// but not heard yet are queued again, so a resume continues where playback was heard.
    ///
    /// # Errors
    ///
    /// The device refuses to stop.
    pub fn stop(&mut self) -> io::Result<()> {
        // SAFETY: Plain call on an initialised unit; it returns once the render callback has
        // finished, so the ring is not read while it is set back below.
        check("AudioOutputUnitStop", unsafe {
            AudioOutputUnitStop(self.unit)
        })?;
        let heard = self.played()?;
        let consumed = self.ring.consumed.load(Ordering::Acquire);
        // Only what the ring still holds can be played again.
        let unheard = consumed.saturating_sub(heard).min(self.replay);
        let heard = consumed - unheard;
        let width = u64::from(self.ring.channels);
        self.ring.read.fetch_sub(unheard * width, Ordering::AcqRel);
        self.ring.consumed.store(heard, Ordering::Release);
        self.ring.rendered.store(0, Ordering::Release);
        self.heard = heard;
        Ok(())
    }

    /// Drops all queued frames; only allowed while stopped.
    ///
    /// # Errors
    ///
    /// None; the signature matches Windows.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Same signature as on Windows, where the device can disappear"
    )]
    pub fn reset(&mut self) -> io::Result<()> {
        let written = self.ring.written.load(Ordering::Acquire);
        self.ring.read.store(written, Ordering::Release);
        self.ring.consumed.store(0, Ordering::Release);
        self.ring.rendered.store(0, Ordering::Release);
        self.heard = 0;
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: Each call undoes a step of `open`; the unit is disposed before the ring it
        // reads from is dropped.
        unsafe {
            AudioOutputUnitStop(self.unit);
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

/// Frames at `rate` between handing a frame to the default output device and hearing it: the
/// device's latency, safety offset and buffer size (`AudioHardware.h`). 0 for what the device
/// does not report.
fn device_latency(rate: u32) -> u64 {
    let Ok(device) = core_audio::default_output() else {
        return 0;
    };
    let frames = |selector, scope| {
        core_audio::get::<u32>(device, &address(selector, scope)).map_or(0, u64::from)
    };
    let device_frames = frames(DEVICE_LATENCY, SCOPE_OUTPUT)
        + frames(DEVICE_SAFETY_OFFSET, SCOPE_OUTPUT)
        + frames(DEVICE_BUFFER_FRAME_SIZE, SCOPE_GLOBAL);
    let device_rate =
        core_audio::get::<f64>(device, &address(DEVICE_NOMINAL_SAMPLE_RATE, SCOPE_GLOBAL))
            .unwrap_or(0.0);
    if device_rate < 1.0 {
        return device_frames;
    }
    crate::numeric::saturating_u64(
        crate::numeric::f64_from_u64(device_frames) * f64::from(rate) / device_rate,
    )
}
