//! Explicitly started system-output loopback. The caller must have recording rights.
//! The caller must poll events until `Finished`, including after requesting stop.

use std::{
    fs::{File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::Duration,
};

use windows::{
    core::GUID,
    Win32::{
        Media::Audio::{
            eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
            WAVEFORMATEXTENSIBLE,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    },
};

type CaptureResult<T> = Result<T, String>;

#[derive(Debug, Clone)]
pub struct RecordingInfo {
    pub path: PathBuf,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug)]
pub struct RecordingSummary {
    pub info: RecordingInfo,
    pub frames: u64,
}

#[derive(Debug)]
pub enum LoopbackEvent {
    Started(RecordingInfo),
    Finished(CaptureResult<RecordingSummary>),
}

pub struct LoopbackRecording {
    stop: Sender<()>,
    events: Receiver<LoopbackEvent>,
}

impl LoopbackRecording {
    /// Starts a worker; initialization and recording errors arrive as `Finished(Err(...))`.
    /// The output path must not already exist. Only the default render endpoint is recorded.
    pub fn start(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let path = path.into();
        let (stop, stop_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        thread::Builder::new()
            .name("wasapi-loopback".into())
            .spawn(move || {
                let result = run(&path, stop_rx, &event_tx);
                if let Err(error) = event_tx.send(LoopbackEvent::Finished(result)) {
                    eprintln!("Loopback: Ergebnis nicht zugestellt: {:?}", error.0);
                }
            })?;
        Ok(Self { stop, events })
    }

    /// Requests stop without blocking. Continue polling until `Finished`.
    pub fn request_stop(&self) -> CaptureResult<()> {
        self.stop
            .send(())
            .map_err(|_| "Aufnahmearbeiter ist bereits beendet".into())
    }

    /// `Disconnected` without a preceding `Finished` indicates a worker failure or panic.
    pub fn try_event(&self) -> Result<LoopbackEvent, TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for LoopbackRecording {
    fn drop(&mut self) {
        // A dropped receiver also stops the worker; final errors must normally be polled.
        let _ = self.stop.send(());
    }
}

struct ComGuard;
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct MixFormat(*mut WAVEFORMATEX);
impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

#[derive(Debug, Clone, Copy)]
enum SampleFormat {
    Float32,
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
}

#[derive(Debug, Clone, Copy)]
struct Format {
    sample_rate: u32,
    channels: u16,
    input_block_align: usize,
    sample: SampleFormat,
}

impl Format {
    unsafe fn from_mix(ptr: *const WAVEFORMATEX) -> CaptureResult<Self> {
        if ptr.is_null() {
            return Err("WASAPI lieferte kein Audioformat".into());
        }
        let wave = ptr.read_unaligned();
        let (tag, valid_bits) = if wave.wFormatTag == 0xfffe {
            if wave.cbSize < 22 {
                return Err("Unvollständiges WAVEFORMATEXTENSIBLE".into());
            }
            let ext = ptr.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
            let pcm = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
            let float = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
            let subformat = ext.SubFormat;
            let tag = if subformat == pcm {
                1
            } else if subformat == float {
                3
            } else {
                return Err("Nicht unterstütztes WASAPI-Subformat".into());
            };
            (tag, ext.Samples.wValidBitsPerSample)
        } else {
            (wave.wFormatTag, wave.wBitsPerSample)
        };
        let channels = wave.nChannels;
        if !(1..=2).contains(&channels) || wave.nSamplesPerSec == 0 {
            return Err("Nur Mono/Stereo mit gültiger Samplerate wird unterstützt".into());
        }
        if valid_bits == 0 || valid_bits > wave.wBitsPerSample {
            return Err("Ungültige Anzahl gültiger Sample-Bits".into());
        }
        let sample = match (tag, wave.wBitsPerSample, valid_bits) {
            (3, 32, 32) => SampleFormat::Float32,
            (1, 8, 8) => SampleFormat::Pcm8,
            (1, 16, _) => SampleFormat::Pcm16,
            (1, 24, _) => SampleFormat::Pcm24,
            (1, 32, _) => SampleFormat::Pcm32,
            _ => return Err("Nicht unterstütztes WASAPI-Mixformat".into()),
        };
        let expected = usize::from(wave.nChannels) * usize::from(wave.wBitsPerSample / 8);
        if usize::from(wave.nBlockAlign) != expected {
            return Err("Ungültige Blockausrichtung des Mixformats".into());
        }
        Ok(Self {
            sample_rate: wave.nSamplesPerSec,
            channels: wave.nChannels,
            input_block_align: expected,
            sample,
        })
    }
}

struct Wav {
    file: File,
    bytes: u32,
    info: RecordingInfo,
}

impl Wav {
    fn create(path: &Path, format: Format) -> CaptureResult<Self> {
        let byte_rate = format
            .sample_rate
            .checked_mul(u32::from(format.channels) * 2)
            .ok_or("Samplerate für WAV zu groß")?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| format!("WAV-Datei erstellen: {e}"))?;
        let mut header = Vec::with_capacity(44);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&36u32.to_le_bytes());
        header.extend_from_slice(b"WAVEfmt ");
        header.extend_from_slice(&16u32.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&format.channels.to_le_bytes());
        header.extend_from_slice(&format.sample_rate.to_le_bytes());
        header.extend_from_slice(&byte_rate.to_le_bytes());
        header.extend_from_slice(&(format.channels * 2).to_le_bytes());
        header.extend_from_slice(&16u16.to_le_bytes());
        header.extend_from_slice(b"data");
        header.extend_from_slice(&0u32.to_le_bytes());
        file.write_all(&header)
            .map_err(|e| format!("WAV-Header schreiben: {e}"))?;
        Ok(Self {
            file,
            bytes: 0,
            info: RecordingInfo {
                path: path.to_owned(),
                sample_rate: format.sample_rate,
                channels: format.channels,
            },
        })
    }

    fn write_packet(
        &mut self,
        input: Option<&[u8]>,
        frames: u32,
        format: Format,
    ) -> CaptureResult<()> {
        let samples = (frames as usize)
            .checked_mul(format.channels as usize)
            .ok_or("Zu viele Samples")?;
        let bytes = samples.checked_mul(2).ok_or("WAV-Paket zu groß")?;
        let packet_bytes = u32::try_from(bytes).map_err(|_| "WAV-Paket zu groß")?;
        let new_len = self
            .bytes
            .checked_add(packet_bytes)
            .filter(|n| *n <= u32::MAX - 36)
            .ok_or("WAV-Größenlimit erreicht")?;
        let converted = convert_samples(input, samples, format.sample)?;
        self.file
            .write_all(&converted)
            .map_err(|e| format!("WAV-Daten schreiben: {e}"))?;
        self.bytes = new_len;
        Ok(())
    }

    fn finish(mut self) -> CaptureResult<RecordingSummary> {
        self.file
            .set_len(44 + u64::from(self.bytes))
            .map_err(|e| format!("WAV-Datei kürzen: {e}"))?;
        self.file
            .seek(SeekFrom::Start(4))
            .and_then(|_| self.file.write_all(&(36 + self.bytes).to_le_bytes()))
            .and_then(|_| self.file.seek(SeekFrom::Start(40)).map(|_| ()))
            .and_then(|_| self.file.write_all(&self.bytes.to_le_bytes()))
            .and_then(|_| self.file.flush())
            .map_err(|e| format!("WAV abschließen: {e}"))?;
        Ok(RecordingSummary {
            frames: u64::from(self.bytes) / (u64::from(self.info.channels) * 2),
            info: self.info,
        })
    }
}

fn convert_samples(
    input: Option<&[u8]>,
    samples: usize,
    format: SampleFormat,
) -> CaptureResult<Vec<u8>> {
    let output_len = samples.checked_mul(2).ok_or("Zu viele Samples")?;
    let mut output = Vec::with_capacity(output_len);
    let Some(input) = input else {
        output.resize(output_len, 0);
        return Ok(output);
    };
    let width = match format {
        SampleFormat::Pcm8 => 1,
        SampleFormat::Pcm16 => 2,
        SampleFormat::Pcm24 => 3,
        SampleFormat::Pcm32 | SampleFormat::Float32 => 4,
    };
    if input.len() != samples.checked_mul(width).ok_or("Eingabepaket zu groß")? {
        return Err("Ungültige Länge des Audio-Pakets".into());
    }
    for data in input.chunks_exact(width) {
        let value = match format {
            SampleFormat::Pcm8 => (i16::from(data[0]) - 128) << 8,
            SampleFormat::Pcm16 => i16::from_le_bytes([data[0], data[1]]),
            SampleFormat::Pcm24 => i16::from_le_bytes([data[1], data[2]]),
            SampleFormat::Pcm32 => i16::from_le_bytes([data[2], data[3]]),
            SampleFormat::Float32 => {
                let value = f32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                if !value.is_finite() {
                    return Err("Nicht-endliches Float-Audiosample".into());
                }
                (value.clamp(-1.0, 1.0) * 32768.0).clamp(-32768.0, 32767.0) as i16
            }
        };
        output.extend_from_slice(&value.to_le_bytes());
    }
    Ok(output)
}

fn run(
    path: &Path,
    stop: Receiver<()>,
    events: &Sender<LoopbackEvent>,
) -> CaptureResult<RecordingSummary> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|e| format!("COM initialisieren: {e}"))?;
        let _com = ComGuard;
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("Audiogeräte auflisten: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("Standard-Ausgabegerät: {e}"))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Audiogerät aktivieren: {e}"))?;
        let mix = MixFormat(
            client
                .GetMixFormat()
                .map_err(|e| format!("Mixformat lesen: {e}"))?,
        );
        let format = Format::from_mix(mix.0)?;
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                10_000_000,
                0,
                mix.0,
                None,
            )
            .map_err(|e| format!("Loopback initialisieren: {e}"))?;
        let capture: IAudioCaptureClient = client
            .GetService()
            .map_err(|e| format!("Aufnahmedienst öffnen: {e}"))?;
        let buffer_frames = client
            .GetBufferSize()
            .map_err(|e| format!("Audiopuffergröße lesen: {e}"))?;
        let mut period = 0i64;
        client
            .GetDevicePeriod(Some(&mut period), None)
            .map_err(|e| format!("Geräteperiode lesen: {e}"))?;
        let interval = Duration::from_millis(((period.max(1) as u64) / 20_000).clamp(1, 50));
        let mut wav = Wav::create(path, format)?;
        let mut started = false;
        let mut first_packet = true;
        let result = (|| -> CaptureResult<()> {
            match stop.try_recv() {
                Ok(()) | Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("Aufnahme vor dem Start abgebrochen".into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            client
                .Start()
                .map_err(|e| format!("Loopback starten: {e}"))?;
            started = true;
            events
                .send(LoopbackEvent::Started(wav.info.clone()))
                .map_err(|_| "UI empfängt keine Aufnahmeereignisse mehr")?;
            loop {
                match stop.recv_timeout(interval) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                drain(&capture, &mut wav, format, buffer_frames, &mut first_packet)?;
            }
            drain(&capture, &mut wav, format, buffer_frames, &mut first_packet)
        })();
        let stop_result = if started {
            client.Stop().map_err(|e| format!("Loopback stoppen: {e}"))
        } else {
            Ok(())
        };
        let finished = wav.finish();
        match (result, stop_result, finished) {
            (Ok(()), Ok(()), Ok(summary)) => Ok(summary),
            (capture, stop, finish) => {
                let errors = [capture.err(), stop.err(), finish.err()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                Err(errors.join("; "))
            }
        }
    }
}

unsafe fn drain(
    capture: &IAudioCaptureClient,
    wav: &mut Wav,
    format: Format,
    buffer_frames: u32,
    first: &mut bool,
) -> CaptureResult<()> {
    for _ in 0..64 {
        let pending = capture
            .GetNextPacketSize()
            .map_err(|e| format!("Audiopaket abfragen: {e}"))?;
        if pending == 0 {
            return Ok(());
        }
        let mut data = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        capture
            .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
            .map_err(|e| format!("Audiopaket lesen: {e}"))?;
        let result = (|| {
            if frames == 0 || frames > buffer_frames || frames != pending {
                return Err("Ungültige WASAPI-Paketgröße".into());
            }
            if !*first && flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                return Err("Audio-Unterbrechung erkannt; Aufnahme unvollständig".into());
            }
            *first = false;
            let size = (frames as usize)
                .checked_mul(format.input_block_align)
                .ok_or("Audiopaket zu groß")?;
            if size > isize::MAX as usize {
                return Err("Audiopaket überschreitet die Adressgrenze".into());
            }
            let input = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                None
            } else if data.is_null() {
                return Err("WASAPI lieferte einen leeren Audiozeiger".into());
            } else {
                Some(std::slice::from_raw_parts(data, size))
            };
            wav.write_packet(input, frames, format)
        })();
        let released = capture
            .ReleaseBuffer(frames)
            .map_err(|e| format!("Audiopaket freigeben: {e}"));
        match (result, released) {
            (Ok(()), Ok(())) => {}
            (Err(a), Err(b)) => return Err(format!("{a}; {b}")),
            (Err(e), _) | (_, Err(e)) => return Err(e),
        }
    }
    if capture
        .GetNextPacketSize()
        .map_err(|e| format!("Audiopaket abfragen: {e}"))?
        == 0
    {
        Ok(())
    } else {
        Err("Audiopuffer konnte nicht rechtzeitig geleert werden".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_synthetic_samples_and_silence() {
        let input = [-1.0f32, 0.0, 0.5, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let expected = [-32768i16, 0, 16384, 32767]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(
            convert_samples(Some(&input), 4, SampleFormat::Float32).unwrap(),
            expected
        );
        assert_eq!(
            convert_samples(None, 2, SampleFormat::Pcm16).unwrap(),
            [0; 4]
        );
        assert_eq!(
            convert_samples(
                Some(&[0, 0, 0x80, 0xff, 0xff, 0x7f]),
                2,
                SampleFormat::Pcm24
            )
            .unwrap(),
            [0, 0x80, 0xff, 0x7f]
        );
        assert!(convert_samples(Some(&[0]), 1, SampleFormat::Pcm16).is_err());
        assert!(convert_samples(Some(&f32::NAN.to_le_bytes()), 1, SampleFormat::Float32).is_err());
    }

    #[test]
    fn validates_synthetic_extensible_format() {
        let mut ext = WAVEFORMATEXTENSIBLE::default();
        ext.Format.wFormatTag = 0xfffe;
        ext.Format.nChannels = 2;
        ext.Format.nSamplesPerSec = 48_000;
        ext.Format.nBlockAlign = 8;
        ext.Format.wBitsPerSample = 32;
        ext.Format.cbSize = 22;
        ext.Samples.wValidBitsPerSample = 32;
        ext.SubFormat = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
        let ptr = std::ptr::addr_of!(ext).cast::<WAVEFORMATEX>();
        let parsed = unsafe { Format::from_mix(ptr) }.unwrap();
        assert!(matches!(parsed.sample, SampleFormat::Float32));
        ext.Format.cbSize = 0;
        let ptr = std::ptr::addr_of!(ext).cast::<WAVEFORMATEX>();
        assert!(unsafe { Format::from_mix(ptr) }.is_err());
        ext.Format.cbSize = 22;
        ext.Format.nChannels = 6;
        let ptr = std::ptr::addr_of!(ext).cast::<WAVEFORMATEX>();
        assert!(unsafe { Format::from_mix(ptr) }.is_err());
    }

    #[test]
    fn writes_and_finalizes_pcm_wave() {
        let path = std::env::temp_dir().join(
            format!(
                "loopback-test-{}-{:?}.wav",
                std::process::id(),
                thread::current().id()
            )
            .replace(['(', ')'], ""),
        );
        let format = Format {
            sample_rate: 48000,
            channels: 2,
            input_block_align: 4,
            sample: SampleFormat::Pcm16,
        };
        let mut wav = Wav::create(&path, format).unwrap();
        assert!(Wav::create(&path, format).is_err());
        wav.write_packet(Some(&[1, 0, 2, 0]), 1, format).unwrap();
        wav.file.write_all(&[9, 9]).unwrap();
        assert_eq!(wav.finish().unwrap().frames, 1);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&data[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(data[4..8].try_into().unwrap()), 40);
        assert_eq!(u32::from_le_bytes(data[40..44].try_into().unwrap()), 4);
        assert_eq!(&data[44..], &[1, 0, 2, 0]);
    }

    #[test]
    fn rejects_riff_overflow_before_writing() {
        let path = std::env::temp_dir().join(format!("loopback-limit-{}.wav", std::process::id()));
        let format = Format {
            sample_rate: 48000,
            channels: 2,
            input_block_align: 4,
            sample: SampleFormat::Pcm16,
        };
        let mut wav = Wav::create(&path, format).unwrap();
        wav.bytes = u32::MAX - 36;
        assert!(wav.write_packet(None, 1, format).is_err());
        drop(wav);
        std::fs::remove_file(path).unwrap();
    }
}
