//! Aktivierung und Lesen des Prozess-Loopbacks nach Microsofts
//! `ApplicationLoopback`-Verfahren.

use windows::core::{implement, w, ComObject, IUnknown, Interface, HRESULT};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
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

/// Anmeldung des aufrufenden Threads als „Pro Audio“ beim Multimedia Class
/// Scheduler Service. Solange sie besteht, teilt Windows dem Thread bevorzugt
/// Rechenzeit zu; `Drop` meldet ihn auf demselben Thread wieder ab.
pub struct ProAudio(Option<HANDLE>);

impl ProAudio {
    /// Meldet den aufrufenden Thread an. Scheitert die Anmeldung, läuft die
    /// Aufnahme mit normaler Priorität weiter; das Ergebnis steht im
    /// zweiten Wert.
    pub fn register() -> (Self, Mmcss) {
        let mut task_index = 0u32;
        // SAFETY: Konstanter Aufgabenname, Ausgabewert auf dem Stack.
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) } {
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
            // SAFETY: Das Handle stammt aus `register` auf diesem Thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

/// COM-Initialisierung (MTA) für die Dauer der Aufnahme auf diesem Thread.
pub struct Com;

impl Com {
    /// Initialisiert COM auf dem aktuellen Thread.
    ///
    /// # Errors
    ///
    /// Fehler von `CoInitializeEx`, etwa wenn der Thread schon STA ist.
    pub fn start() -> Result<Self, Error> {
        // SAFETY: Paarweise mit `CoUninitialize` auf demselben Thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(Error::Activation)?;
        Ok(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: Gegenstück zu `start`.
        unsafe { CoUninitialize() }
    }
}

struct Event(HANDLE);

impl Event {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: Unbenanntes, selbstrücksetzendes Ereignis.
        unsafe { CreateEventW(None, false, false, None) }.map(Event)
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: Das Handle gehört diesem Wert.
        if let Err(e) = unsafe { CloseHandle(self.0) } {
            crate::app_log::info(
                crate::app_log::Area::Recording,
                format!("Ereignis-Handle der Aufnahme nicht geschlossen: {e}"),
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

// SAFETY: Ereignis-Handles dürfen von jedem Thread gesetzt werden.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        // SAFETY: Das Ereignis lebt durch den `Arc`.
        unsafe { SetEvent(self.done.0) }
    }
}

/// `PROPVARIANT` mit `VT_BLOB` im Speicherlayout von 64-Bit-Windows.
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
            size: std::mem::size_of_val(&params) as u32,
            data: std::ptr::null(),
        };
        let mut completion = ComObject::new(Self {
            done: std::sync::Arc::new(Event::new().map_err(Error::Activation)?),
            params,
            variant,
        });
        let inner = completion
            .get_mut()
            .ok_or_else(|| Error::Capture("Callback-Referenz", windows::core::Error::empty()))?;
        inner.variant.data = std::ptr::addr_of!(inner.params).cast();
        Ok(completion)
    }
}

/// Aktiviert den Prozess-Loopback. `activation_type` ist außer im Fehlertest
/// immer `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`.
pub(crate) fn activate_raw(activation_type: i32, pid: u32) -> Result<IAudioClient, Error> {
    let completion = Completion::new(activation_type, pid)?;
    let done = completion.done.clone();
    let variant_ptr = std::ptr::from_ref(&completion.variant).cast();
    let handler: IActivateAudioInterfaceCompletionHandler = completion.to_interface();
    // SAFETY: Der Callback besitzt beide Parameter und Windows hält den
    // Callback bis zum Abschluss. Die Variante wird nicht von Windows freigegeben.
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

        // Ergebnis der Aktivierung getrennt vom unmittelbaren HRESULT prüfen.
        let mut status = HRESULT(0);
        let mut interface: Option<IUnknown> = None;
        operation
            .GetActivateResult(&mut status, &mut interface)
            .map_err(Error::Activation)?;
        status.ok().map_err(Error::Activation)?;
        interface
            .ok_or_else(|| Error::Activation(windows::core::Error::empty()))?
            .cast()
            .map_err(Error::Activation)
    }
}

/// Paketquelle des Prozess-Loopbacks.
pub struct LoopbackSource {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: Event,
    target: Target,
    started: u64,
    /// Beim Start schon gelesene Pakete, die `next` zuerst liefert.
    pending: Vec<Packet>,
    read_timing: Option<ReadTiming>,
    /// Von `GetBufferSize` gemeldete Puffergröße in Frames.
    buffer_frames: Option<u32>,
    #[cfg(test)]
    wait_timeout_ms: u32,
}

/// Höchste Wartezeit auf das erste Paket nach `Start`. Gemessen vergingen bis
/// dahin 20 bis gut 50 ms, je nach Systemlast; die Grenze trennt nur eine
/// hängende Audio-Engine von einer langsam anlaufenden.
const FIRST_PACKET_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Bei `Initialize` angeforderte Pufferdauer: 200 ms in 100-ns-Einheiten.
/// Windows vergibt unabhängig davon 480 Frames; gemessen mit
/// `buffer_duration_against_stalled_reader` von 0 bis 2000 ms.
const BUFFER_DURATION: i64 = 2_000_000;

impl LoopbackSource {
    /// Aktiviert, initialisiert und startet den Prozess-Loopback für `target`
    /// und wartet auf das erste Paket.
    ///
    /// # Errors
    ///
    /// Aktivierungs- und WASAPI-Fehler sowie [`Error::NoFirstPacket`].
    pub fn open(target: Target) -> Result<Self, Error> {
        Self::open_with_buffer(target, BUFFER_DURATION)
    }

    /// Wie [`Self::open`] mit eigener Pufferdauer in 100-ns-Einheiten.
    pub(super) fn open_with_buffer(target: Target, buffer: i64) -> Result<Self, Error> {
        let client = activate_raw(AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK.0, target.pid)?;
        let align = CHANNELS * 2;
        // Der virtuelle Prozess-Loopback hat kein Mixformat; der Aufrufer
        // legt es fest.
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(align),
            nBlockAlign: align,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let ready = Event::new().map_err(|e| Error::Capture("CreateEvent", e))?;
        let step = |name| move |e| Error::Capture(name, e);
        // SAFETY: Übliche WASAPI-Folge im Shared Mode.
        unsafe {
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                    buffer,
                    0,
                    &format,
                    None,
                )
                .map_err(step("Initialize"))?;
            // Nur zur Auskunft im Protokoll; ein Fehler hier verhindert die
            // Aufnahme nicht.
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

    /// Legt den Aufnahmestart auf den Zeitstempel des ersten Pakets. Bis die
    /// Audio-Engine nach `Start` Pakete liefert, vergeht je nach Systemlast
    /// unterschiedlich viel Zeit; in dieser Anlaufzeit wird nichts
    /// aufgenommen, sie ist also keine Lücke der Aufnahme. Frame 0 der Datei
    /// entspricht damit dem ersten tatsächlich gelieferten Frame.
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
            // SAFETY: Das Ereignis lebt in `self`.
            let waited = unsafe { WaitForSingleObject(self.ready.0, millis) };
            if waited == WAIT_FAILED {
                return Err(Error::Capture("Warten", windows::core::Error::from_win32()));
            }
        }
    }

    fn read(&mut self) -> Result<Vec<Packet>, Error> {
        let step = |name| move |e| Error::Capture(name, e);
        let mut packets = Vec::new();
        // SAFETY: Jeder erhaltene Puffer wird in der gemeldeten Länge gelesen
        // und sofort freigegeben.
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
                        &mut data,
                        &mut frames,
                        &mut flags,
                        Some(&mut position),
                        Some(&mut time),
                    )
                    .map_err(step("GetBuffer"))?;
                let has = |flag: _AUDCLNT_BUFFERFLAGS| flags & flag.0 as u32 != 0;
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

/// Aktuelle Zeit in 100-ns-Einheiten auf der Basis von `QueryPerformanceCounter`,
/// wie die Zeitstempel von `GetBuffer`.
pub fn now() -> u64 {
    let (mut counter, mut frequency) = (0i64, 0i64);
    // SAFETY: Ausgabewerte auf dem Stack; beide Aufrufe scheitern ab Windows XP nicht.
    unsafe {
        let _ = QueryPerformanceCounter(&mut counter);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (counter as u128 * 10_000_000 / frequency.max(1) as u128) as u64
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
        // Die kurze Wartezeit sorgt dafür, dass ein Stopp auch ohne
        // Audiopakete bemerkt wird.
        #[cfg(test)]
        let timeout = self.wait_timeout_ms;
        #[cfg(not(test))]
        let timeout = 50;
        let started = std::time::Instant::now();
        // SAFETY: Beide Handles leben in `self` und bleiben bis nach dem
        // Aufruf offen.
        let waited =
            unsafe { WaitForMultipleObjects(&[self.target.handle, self.ready.0], false, timeout) };
        let wait = (started.elapsed().as_nanos() / 100).min(u128::from(u64::MAX)) as u64;
        if waited == WAIT_FAILED {
            return Err(Error::Capture("Warten", windows::core::Error::from_win32()));
        }
        let started = std::time::Instant::now();
        let packets = self.read()?;
        let packet_read = (started.elapsed().as_nanos() / 100).min(u128::from(u64::MAX)) as u64;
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
        // SAFETY: Der Client wurde gestartet.
        if let Err(e) = unsafe { self.client.Stop() } {
            crate::app_log::info(
                crate::app_log::Area::Recording,
                format!("IAudioClient::Stop fehlgeschlagen: {e}"),
            );
        }
    }
}

#[cfg(test)]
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
        // SAFETY: Die gehaltene Callback-Referenz besitzt beide Felder.
        let variant = unsafe { &*variant_ptr };
        // SAFETY: Der Zeiger wurde auf das unveränderte Parameterfeld gesetzt.
        let params = unsafe { &*variant.data.cast::<AUDIOCLIENT_ACTIVATION_PARAMS>() };
        assert_eq!(
            params.ActivationType,
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
        );
        let event = done.upgrade().unwrap();
        // SAFETY: Der eigene Callback ignoriert den optionalen Operationszeiger.
        unsafe { late_callback.ActivateCompleted(None) }.unwrap();
        // SAFETY: Das Ereignis lebt über die gehaltene Referenz.
        assert_eq!(unsafe { WaitForSingleObject(event.0, 0) }, WAIT_OBJECT_0);
        drop(event);
        drop(late_callback);
        assert!(done.upgrade().is_none());
    }
}
