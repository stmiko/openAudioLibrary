//! Activation and reading of the process loopback according to Microsoft's
//! `ApplicationLoopback` procedure.

#![allow(unsafe_code, reason = "WASAPI process loopback and COM calls")]

use windows::core::{implement, w, ComObject, IUnknown, Interface, HRESULT};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, _AUDCLNT_BUFFERFLAGS,
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};

use super::target::Target;
use super::timeline::{Flags, Packet};
use super::wav::{CHANNELS, SAMPLE_RATE};
use super::{Error, Mmcss, ReadTiming, Source, Step};
use crate::tr;

/// Format identifier for PCM in `WAVEFORMATEX`. The binding carries the constant as `u32`,
/// the field is `u16`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "WAVE_FORMAT_PCM is 1 (mmreg.h)"
)]
const PCM_FORMAT_TAG: u16 = WAVE_FORMAT_PCM as u16;

/// Registration of the calling thread as “Pro Audio” to the Multimedia Class Scheduler
/// Service. As long as it exists, Windows prefers to assign computing time to the thread;
/// `Drop` logs it back out on the same thread.
pub struct ProAudio(Option<HANDLE>);

impl ProAudio {
    /// Sign up the calling thread. If the registration fails, the recording continues with
    /// normal priority; the result is in the second value.
    pub fn register() -> (Self, Mmcss) {
        let mut task_index = 0u32;
        // SAFETY: Constant task name, output value on the stack.
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut task_index) } {
            Ok(handle) => (Self(Some(handle)), Mmcss::Registered { task_index }),
            Err(error) => (
                Self(None),
                Mmcss::Failed {
                    code: error.code().0,
                },
            ),
        }
    }
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: The handle comes from `register` on this thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

/// COM initialization (MTA) for the duration of recording on this thread.
pub struct Com;

impl Com {
    /// Initializes COM on the current thread.
    ///
    /// # Errors
    ///
    /// Error of `CoInitializeEx`, for example, if the thread is already STA.
    pub fn start() -> Result<Self, Error> {
        // SAFETY: Pairwise with `CoUninitialize` on the same thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(Error::Activation)?;
        Ok(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: Counterpart of `start`.
        unsafe { CoUninitialize() }
    }
}

struct Event(HANDLE);

impl Event {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: Unnamed, self-resetting event.
        unsafe { CreateEventW(None, false, false, None) }.map(Event)
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: The handle belongs to this value.
        if let Err(e) = unsafe { CloseHandle(self.0) } {
            crate::app_log::info(
                crate::app_log::Area::Recording,
                format!("Event handle of the capture not closed: {e}"),
            );
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completion {
    done: std::sync::Arc<Event>,
    params: AUDIOCLIENT_ACTIVATION_PARAMS,
    variant: BlobVariant,
}

// SAFETY: Event handles may be set by any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        // SAFETY: The event lives through the `Arc`.
        unsafe { SetEvent(self.done.0) }
    }
}

/// `PROPVARIANT` with `VT_BLOB` in the memory layout of 64-bit Windows.
#[repr(C)]
struct BlobVariant {
    vt: u16,
    reserved: [u16; 3],
    size: u32,
    data: *const u8,
}

const VT_BLOB: u16 = 65;
const _: () = assert!(std::mem::size_of::<BlobVariant>() == 24);
const _: () = assert!(std::mem::size_of::<windows::core::PROPVARIANT>() == 24);

impl Completion {
    fn new(activation_type: i32, pid: u32) -> Result<ComObject<Self>, Error> {
        let params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE(activation_type),
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let variant = BlobVariant {
            vt: VT_BLOB,
            reserved: [0; 3],
            size: crate::numeric::size_u32(&params),
            data: std::ptr::null(),
        };
        let mut completion = ComObject::new(Self {
            done: std::sync::Arc::new(Event::new().map_err(Error::Activation)?),
            params,
            variant,
        });
        let inner = completion
            .get_mut()
            .ok_or_else(|| Error::Capture("callback reference", windows::core::Error::empty()))?;
        inner.variant.data = std::ptr::addr_of!(inner.params).cast();
        Ok(completion)
    }
}

/// Activates the process loopback. `activation_type` is always
/// `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` except in the error test.
pub(crate) fn activate_raw(activation_type: i32, pid: u32) -> Result<IAudioClient, Error> {
    let completion = Completion::new(activation_type, pid)?;
    let done = completion.done.clone();
    let variant_ptr = std::ptr::from_ref(&completion.variant).cast();
    let handler: IActivateAudioInterfaceCompletionHandler = completion.to_interface();
    // SAFETY: The callback owns both parameters and Windows retains it until completion.
    // Windows does not free the variant.
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(variant_ptr),
            &handler,
        )
        .map_err(Error::Activation)?;
        if WaitForSingleObject(done.0, 10_000) != WAIT_OBJECT_0 {
            return Err(Error::ActivationTimeout);
        }

        // Check the result of activation separately from the immediate HRESULT.
        let mut status = HRESULT(0);
        let mut interface: Option<IUnknown> = None;
        operation
            .GetActivateResult(&raw mut status, &raw mut interface)
            .map_err(Error::Activation)?;
        status.ok().map_err(Error::Activation)?;
        interface
            .ok_or_else(|| Error::Activation(windows::core::Error::empty()))?
            .cast()
            .map_err(Error::Activation)
    }
}

/// Packet source of the process loopback.
pub struct LoopbackSource {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: Event,
    target: Target,
    started: u64,
    /// Packets already read at launch, which `next` delivers first.
    pending: Vec<Packet>,
    read_timing: Option<ReadTiming>,
    /// Buffer size reported by `GetBufferSize` in frames.
    buffer_frames: Option<u32>,
    #[cfg(test)]
    wait_timeout_ms: u32,
}

/// Maximum waiting time for the first packet after `Start`. Measured by then, 20 to a good
/// 50 ms, depending on the system load; the boundary separates only a hanging audio engine
/// from a slowly starting one.
const FIRST_PACKET_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Requested buffer time at `Initialize`: 200 ms in 100 ns units. Windows awards 480 frames
/// independently; measured with `buffer_duration_against_stalled_reader` from 0 to 2000 ms.
const BUFFER_DURATION: i64 = 2_000_000;

impl LoopbackSource {
    /// Activates, initializes and starts the process loopback for `target` and waits for the
    /// first packet.
    ///
    /// # Errors
    ///
    /// Activation and WASAPI errors and [`Error::NoFirstPacket`].
    pub fn open(target: Target) -> Result<Self, Error> {
        Self::open_with_buffer(target, BUFFER_DURATION)
    }

    /// Like [`Self::open`] with its own buffer duration in 100-ns units.
    pub(super) fn open_with_buffer(target: Target, buffer: i64) -> Result<Self, Error> {
        let client = activate_raw(AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK.0, target.pid)?;
        let align = CHANNELS * 2;
        // The virtual process loopback does not have a mix format; the caller sets it.
        let format = WAVEFORMATEX {
            wFormatTag: PCM_FORMAT_TAG,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(align),
            nBlockAlign: align,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let ready = Event::new().map_err(|e| Error::Capture("CreateEvent", e))?;
        let step = |name| move |e| Error::Capture(name, e);
        // SAFETY: Usual WASAPI sequence in shared mode.
        unsafe {
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                    buffer,
                    0,
                    &raw const format,
                    None,
                )
                .map_err(step("Initialize"))?;
            // Only for information in the log; an error here does not prevent the recording.
            let buffer_frames = client.GetBufferSize().ok();
            let capture: IAudioCaptureClient = client.GetService().map_err(step("GetService"))?;
            client
                .SetEventHandle(ready.0)
                .map_err(step("SetEventHandle"))?;
            client.Start().map_err(step("Start"))?;
            let mut source = LoopbackSource {
                client,
                capture,
                ready,
                target,
                started: 0,
                pending: Vec::new(),
                read_timing: None,
                buffer_frames,
                #[cfg(test)]
                wait_timeout_ms: 50,
            };
            source.await_first_packet()?;
            Ok(source)
        }
    }

    /// Sets the recording start to the timestamp of the first packet. Until the audio engine
    /// delivers packets to `Start`, a lot of time varies depending on the system load;
    /// nothing is recorded in this start-up time, so it is not a gap in the recording. Frame
    /// 0 of the file thus corresponds to the first frame actually delivered.
    fn await_first_packet(&mut self) -> Result<(), Error> {
        let deadline = std::time::Instant::now() + FIRST_PACKET_WAIT;
        loop {
            let packets = self.read()?;
            if let Some(first) = packets.first() {
                self.started = first.time;
                self.pending = packets;
                return Ok(());
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err(Error::NoFirstPacket);
            }
            let millis = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
            // SAFETY: The event lives in `self`.
            let waited = unsafe { WaitForSingleObject(self.ready.0, millis) };
            if waited == WAIT_FAILED {
                return Err(Error::Capture(
                    tr!("Warten", "Wait"),
                    windows::core::Error::from_win32(),
                ));
            }
        }
    }

    fn read(&mut self) -> Result<Vec<Packet>, Error> {
        let step = |name| move |e| Error::Capture(name, e);
        let mut packets = Vec::new();
        // SAFETY: Each buffer received is read in the reported length and released
        // immediately.
        unsafe {
            while self
                .capture
                .GetNextPacketSize()
                .map_err(step("GetNextPacketSize"))?
                > 0
            {
                let mut data = std::ptr::null_mut();
                let (mut frames, mut flags) = (0u32, 0u32);
                let (mut position, mut time) = (0u64, 0u64);
                self.capture
                    .GetBuffer(
                        &raw mut data,
                        &raw mut frames,
                        &raw mut flags,
                        Some(&raw mut position),
                        Some(&raw mut time),
                    )
                    .map_err(step("GetBuffer"))?;
                let has = |flag: _AUDCLNT_BUFFERFLAGS| flags & flag.0.cast_unsigned() != 0;
                let flags = Flags {
                    silent: has(AUDCLNT_BUFFERFLAGS_SILENT),
                    discontinuity: has(AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY),
                    timestamp_error: has(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR),
                };
                let count = frames as usize * usize::from(CHANNELS);
                let samples = if flags.silent {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(data, count * 2)
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&bytes| i16::from_le_bytes(bytes))
                        .collect()
                };
                self.capture
                    .ReleaseBuffer(frames)
                    .map_err(step("ReleaseBuffer"))?;
                packets.push(Packet {
                    position,
                    time,
                    frames,
                    flags,
                    samples,
                });
            }
        }
        Ok(packets)
    }

    #[cfg(test)]
    pub(super) fn set_wait_timeout(&mut self, millis: u32) {
        self.wait_timeout_ms = millis;
    }
}

/// Current time in 100-ns units based on `QueryPerformanceCounter`, like the timestamps of
/// `GetBuffer`.
pub fn now() -> u64 {
    let (mut counter, mut frequency) = (0i64, 0i64);
    // SAFETY: Both outputs are on the stack. Neither call can fail on Windows XP or later.
    unsafe {
        let _ = QueryPerformanceCounter(&raw mut counter);
        let _ = QueryPerformanceFrequency(&raw mut frequency);
    }
    // According to Microsoft documentation, meters and frequency are never negative.
    let (counter, frequency) = (
        u128::from(counter.unsigned_abs()),
        u128::from(frequency.max(1).unsigned_abs()),
    );
    u64::try_from(counter * 10_000_000 / frequency).unwrap_or(u64::MAX)
}

impl Source for LoopbackSource {
    fn start_time(&self) -> u64 {
        self.started
    }

    fn buffer_frames(&self) -> Option<u32> {
        self.buffer_frames
    }

    fn now(&self) -> u64 {
        now()
    }

    fn next(&mut self) -> Result<Step, Error> {
        self.read_timing = None;
        if !self.pending.is_empty() {
            return Ok(Step::Data(std::mem::take(&mut self.pending)));
        }
        // The short waiting time ensures that a stop is noticed even without audio packets.
        #[cfg(test)]
        let timeout = self.wait_timeout_ms;
        #[cfg(not(test))]
        let timeout = 50;
        let started = std::time::Instant::now();
        // SAFETY: Both handles live in `self` and remain open until after the call.
        let waited =
            unsafe { WaitForMultipleObjects(&[self.target.handle, self.ready.0], false, timeout) };
        let wait = u64::try_from(started.elapsed().as_nanos() / 100).unwrap_or(u64::MAX);
        if waited == WAIT_FAILED {
            return Err(Error::Capture(
                tr!("Warten", "Wait"),
                windows::core::Error::from_win32(),
            ));
        }
        let started = std::time::Instant::now();
        let packets = self.read()?;
        let packet_read = u64::try_from(started.elapsed().as_nanos() / 100).unwrap_or(u64::MAX);
        self.read_timing = Some(ReadTiming {
            wait,
            packets: packet_read,
        });
        Ok(if waited == WAIT_OBJECT_0 {
            Step::TargetExited(packets)
        } else {
            Step::Data(packets)
        })
    }

    fn read_timing(&self) -> Option<ReadTiming> {
        self.read_timing
    }

    fn drain(&mut self) -> Result<Vec<Packet>, Error> {
        self.read_timing = None;
        let mut packets = std::mem::take(&mut self.pending);
        packets.extend(self.read()?);
        Ok(packets)
    }
}

impl Drop for LoopbackSource {
    fn drop(&mut self) {
        // SAFETY: The client has been started.
        if let Err(e) = unsafe { self.client.Stop() } {
            crate::app_log::info(
                crate::app_log::Area::Recording,
                format!("IAudioClient::Stop failed: {e}"),
            );
        }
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
    use super::*;

    #[test]
    fn read_timing_describes_only_the_latest_wait_and_read() {
        std::thread::spawn(|| {
            let _com = Com::start().unwrap();
            let target = super::super::target::open_own(std::process::id()).unwrap();
            let mut source = LoopbackSource::open(target).unwrap();
            source.next().unwrap();
            assert_eq!(source.read_timing(), None);
            source.next().unwrap();
            assert!(source.read_timing().is_some());
            source.drain().unwrap();
            assert_eq!(source.read_timing(), None);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn late_callback_keeps_activation_data_owned() {
        let completion =
            Completion::new(AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK.0, 123).unwrap();
        assert_eq!(
            completion.variant.data,
            std::ptr::from_ref(&completion.params).cast()
        );
        let variant_ptr = std::ptr::from_ref(&completion.variant);
        let done = std::sync::Arc::downgrade(&completion.done);
        let handler: IActivateAudioInterfaceCompletionHandler = completion.to_interface();
        let late_callback = handler.clone();
        drop(completion);
        drop(handler);
        // SAFETY: The retained callback owns both fields.
        let variant = unsafe { &*variant_ptr };
        // SAFETY: The pointer still refers to the original parameter field.
        #[expect(
            clippy::cast_ptr_alignment,
            reason = "The pointer comes from a reference to AUDIOCLIENT_ACTIVATION_PARAMS"
        )]
        let params = unsafe { &*variant.data.cast::<AUDIOCLIENT_ACTIVATION_PARAMS>() };
        assert_eq!(
            params.ActivationType,
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
        );
        let event = done.upgrade().unwrap();
        // SAFETY: Our callback ignores the optional operation pointer.
        unsafe { late_callback.ActivateCompleted(None) }.unwrap();
        // SAFETY: The retained reference keeps the event alive.
        assert_eq!(unsafe { WaitForSingleObject(event.0, 0) }, WAIT_OBJECT_0);
        drop(event);
        drop(late_callback);
        assert!(done.upgrade().is_none());
    }
}
