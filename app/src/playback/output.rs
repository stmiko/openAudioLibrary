//! Shared-mode WASAPI output on the default render device.

use std::io;

use windows::Win32::{
    Media::{
        Audio::{
            eConsole, eRender, IAudioClient, IAudioClock, IAudioRenderClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
        },
        MediaFoundation::{MFShutdown, MFStartup, MFSTARTUP_FULL, MF_VERSION},
    },
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    },
};

/// `WAVE_FORMAT_IEEE_FLOAT` from mmreg.h.
const IEEE_FLOAT_TAG: u16 = 3;

/// Buffer length in 100-ns units: 200 ms, as in the render helper of the
/// capture runtime tests.
const BUFFER_TICKS: i64 = 2_000_000;

/// COM and Media Foundation for the player thread; `Drop` stops both on
/// the same thread.
pub struct Runtime {
    com: bool,
    media_foundation: bool,
    /// Keeps `Runtime` on the thread that started it.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Runtime {
    /// Starts COM (multithreaded) and Media Foundation for this thread.
    ///
    /// # Errors
    ///
    /// COM or Media Foundation cannot be started.
    pub fn start() -> io::Result<Self> {
        let mut runtime = Self {
            com: false,
            media_foundation: false,
            _thread: std::marker::PhantomData,
        };
        // SAFETY: Starting COM has no preconditions; it is undone in `Drop`
        // on the same thread because `Runtime` is not `Send`.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(io::Error::other)?;
        runtime.com = true;
        // SAFETY: COM is running on this thread.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(io::Error::other)?;
        runtime.media_foundation = true;
        Ok(runtime)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: Each call undoes a successful start on this thread.
        unsafe {
            if self.media_foundation {
                let _ = MFShutdown();
            }
            if self.com {
                CoUninitialize();
            }
        }
    }
}

/// An initialised render stream; not started until [`Output::start`].
pub struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    /// Units of the clock position per second.
    frequency: u64,
    rate: u32,
    /// Buffer size in frames.
    size: u32,
    channels: u16,
}

impl Output {
    /// Opens the default render device for 32-bit float samples at `rate`
    /// and `channels`. With `AUTOCONVERTPCM` the audio engine converts rate
    /// and channel layout to its mix format (`AUDCLNT_STREAMFLAGS`
    /// documentation).
    ///
    /// # Errors
    ///
    /// No render device or the format is refused.
    pub fn open(rate: u32, channels: u16) -> io::Result<Self> {
        let block = channels * 4;
        let format = WAVEFORMATEX {
            wFormatTag: IEEE_FLOAT_TAG,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: COM is running on this thread (`Runtime`); the format is a
        // local that outlives `Initialize`.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(io::Error::other)?;
            let device = devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(io::Error::other)?;
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(io::Error::other)?;
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER_TICKS,
                    0,
                    &raw const format,
                    None,
                )
                .map_err(io::Error::other)?;
            let render: IAudioRenderClient = client.GetService().map_err(io::Error::other)?;
            let clock: IAudioClock = client.GetService().map_err(io::Error::other)?;
            let frequency = clock.GetFrequency().map_err(io::Error::other)?.max(1);
            let size = client.GetBufferSize().map_err(io::Error::other)?;
            Ok(Self {
                client,
                render,
                clock,
                frequency,
                rate,
                size,
                channels,
            })
        }
    }

    /// Frames still queued and not yet played.
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn padding(&self) -> io::Result<u32> {
        // SAFETY: Plain query on an initialised client.
        unsafe { self.client.GetCurrentPadding() }.map_err(io::Error::other)
    }

    /// Frames the device has played since the stream was opened or last
    /// reset. Unlike [`Output::padding`] this counts only what has left the
    /// audio engine (`IAudioClock::GetPosition` documentation), so the end of
    /// a file is not cut off by stopping too early.
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn played(&self) -> io::Result<u64> {
        let mut position = 0u64;
        // SAFETY: Writes one u64 to a local.
        unsafe { self.clock.GetPosition(&raw mut position, None) }.map_err(io::Error::other)?;
        let frames = u128::from(position) * u128::from(self.rate) / u128::from(self.frequency);
        Ok(u64::try_from(frames).unwrap_or(u64::MAX))
    }

    /// Frames that can be written now.
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn free(&self) -> io::Result<u32> {
        Ok(self.size.saturating_sub(self.padding()?))
    }

    /// Queues whole frames of interleaved `samples`; at most [`Output::free`]
    /// frames, anything beyond is not written.
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn write(&mut self, samples: &[f32]) -> io::Result<u32> {
        let width = usize::from(self.channels);
        let frames = u32::try_from(samples.len() / width)
            .unwrap_or(u32::MAX)
            .min(self.free()?);
        if frames == 0 {
            return Ok(0);
        }
        let count = frames as usize * width;
        // SAFETY: `GetBuffer` returns room for `frames` frames of the format
        // given to `Initialize`, `count` × 4 bytes; it is filled byte by byte
        // because WASAPI does not promise alignment, then released.
        unsafe {
            let data = self.render.GetBuffer(frames).map_err(io::Error::other)?;
            let out = std::slice::from_raw_parts_mut(data, count * 4);
            for (target, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
                *target = value.to_le_bytes();
            }
            self.render
                .ReleaseBuffer(frames, 0)
                .map_err(io::Error::other)?;
        }
        Ok(frames)
    }

    /// Starts or resumes playback of the queued frames.
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn start(&self) -> io::Result<()> {
        // SAFETY: Plain call on an initialised client.
        unsafe { self.client.Start() }.map_err(io::Error::other)
    }

    /// Pauses; queued frames stay for the next [`Output::start`].
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn stop(&self) -> io::Result<()> {
        // SAFETY: Plain call on an initialised client.
        unsafe { self.client.Stop() }.map_err(io::Error::other)
    }

    /// Drops all queued frames; only allowed while stopped.
    ///
    /// # Errors
    ///
    /// The device was removed or changed.
    pub fn reset(&self) -> io::Result<()> {
        // SAFETY: Plain call on an initialised, stopped client.
        unsafe { self.client.Reset() }.map_err(io::Error::other)
    }
}
