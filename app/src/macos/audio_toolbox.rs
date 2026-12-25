//! `ExtAudioFile` declarations and helpers shared by the conversion page
//! (`macos/convert_encoders.rs`) and the player of the tag editor (`macos/playback_decoder.rs`).
//! Constants and layouts follow the macOS SDK headers `ExtendedAudioFile.h`, `AudioFile.h` and
//! `CoreAudioBaseTypes.h`.

#![allow(unsafe_code, reason = "AudioToolbox and Core Foundation calls")]

use std::{ffi::c_void, io, os::unix::ffi::OsStrExt, path::Path};

use super::core_audio::{code, OsStatus};
use crate::{tr, trf};

pub type ExtAudioFileRef = *mut c_void;
pub type CfUrlRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct StreamDescription {
    pub sample_rate: f64,
    pub format_id: u32,
    pub format_flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels_per_frame: u32,
    pub bits_per_channel: u32,
    pub reserved: u32,
}

#[repr(C)]
pub struct AudioBuffer {
    pub number_channels: u32,
    pub data_byte_size: u32,
    pub data: *mut c_void,
}

/// `AudioBufferList` with exactly one (interleaved) buffer.
#[repr(C)]
pub struct AudioBufferList {
    pub number_buffers: u32,
    pub buffers: [AudioBuffer; 1],
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn ExtAudioFileOpenURL(url: CfUrlRef, file: *mut ExtAudioFileRef) -> OsStatus;
    fn ExtAudioFileDispose(file: ExtAudioFileRef) -> OsStatus;
    fn ExtAudioFileRead(
        file: ExtAudioFileRef,
        frames: *mut u32,
        data: *mut AudioBufferList,
    ) -> OsStatus;
    fn ExtAudioFileSeek(file: ExtAudioFileRef, frame: i64) -> OsStatus;
    fn ExtAudioFileGetProperty(
        file: ExtAudioFileRef,
        property: u32,
        size: *mut u32,
        data: *mut c_void,
    ) -> OsStatus;
    fn ExtAudioFileSetProperty(
        file: ExtAudioFileRef,
        property: u32,
        size: u32,
        data: *const c_void,
    ) -> OsStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void,
        buffer: *const u8,
        length: isize,
        is_directory: u8,
    ) -> CfUrlRef;
    fn CFRelease(object: *const c_void);
}

pub const FORMAT_LINEAR_PCM: u32 = code(*b"lpcm");
pub const FLAG_IS_FLOAT: u32 = 1 << 0;
pub const FLAG_IS_PACKED: u32 = 1 << 3;
pub const PROPERTY_FILE_DATA_FORMAT: u32 = code(*b"ffmt");
pub const PROPERTY_CLIENT_DATA_FORMAT: u32 = code(*b"cfmt");
/// `kExtAudioFileProperty_FileLengthFrames`: length in frames of the file format, a `SInt64`.
pub const PROPERTY_FILE_LENGTH_FRAMES: u32 = code(*b"#frm");

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub fn failed(step: &str, status: OsStatus) -> io::Error {
    io::Error::other(super::core_audio::failed(step, status))
}

pub fn check(step: &str, status: OsStatus) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(failed(step, status))
    }
}

/// `CFURL` of a file path; released when dropped.
pub struct Url(pub CfUrlRef);

impl Url {
    pub fn new(path: &Path) -> io::Result<Self> {
        let bytes = path.as_os_str().as_bytes();
        let length = isize::try_from(bytes.len())
            .map_err(|_| invalid(tr!("Pfad zu lang", "Path too long")))?;
        // SAFETY: `bytes` is valid for `length` bytes during the call; Core Foundation copies
        // it.
        let url = unsafe {
            CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), length, 0)
        };
        if url.is_null() {
            return Err(invalid(trf!(
                "Kein Dateipfad für AudioToolbox: {}",
                "No file path for AudioToolbox: {}",
                path.display()
            )));
        }
        Ok(Self(url))
    }
}

impl Drop for Url {
    fn drop(&mut self) {
        // SAFETY: The URL was created above and is released only here.
        unsafe { CFRelease(self.0) };
    }
}

/// An open `ExtAudioFile`; disposed when dropped unless closed before.
pub struct ExtFile(pub ExtAudioFileRef);

impl ExtFile {
    /// Opens an existing file for reading.
    pub fn open(path: &Path) -> io::Result<Self> {
        let url = Url::new(path)?;
        let mut file = std::ptr::null_mut();
        // SAFETY: `url` is valid during the call.
        check("ExtAudioFileOpenURL", unsafe {
            ExtAudioFileOpenURL(url.0, &raw mut file)
        })?;
        Ok(Self(file))
    }

    /// Closes the file and reports whether writing its end succeeded.
    pub fn close(mut self) -> io::Result<()> {
        let file = std::mem::replace(&mut self.0, std::ptr::null_mut());
        // SAFETY: `file` was opened by this wrapper and is disposed exactly once.
        check("ExtAudioFileDispose", unsafe { ExtAudioFileDispose(file) })
    }

    pub fn set<T>(&self, step: &str, property: u32, value: &T) -> io::Result<()> {
        let size = u32::try_from(size_of::<T>())
            .map_err(|_| invalid(tr!("Eigenschaft zu groß", "Property too large")))?;
        // SAFETY: `value` points to `size` readable bytes of the type the property expects.
        check(step, unsafe {
            ExtAudioFileSetProperty(self.0, property, size, std::ptr::from_ref(value).cast())
        })
    }

    pub fn get<T: Copy>(&self, step: &str, property: u32, mut value: T) -> io::Result<T> {
        let mut size = u32::try_from(size_of::<T>())
            .map_err(|_| invalid(tr!("Eigenschaft zu groß", "Property too large")))?;
        // SAFETY: `value` provides `size` writable bytes of the type the property delivers.
        check(step, unsafe {
            ExtAudioFileGetProperty(self.0, property, &raw mut size, (&raw mut value).cast())
        })?;
        Ok(value)
    }

    /// Reads up to `pcm.len() / channels` interleaved frames in the client format set with
    /// [`float_format`]; 0 means the end of the file.
    pub fn read(&self, pcm: &mut [f32], channels: u16) -> io::Result<u32> {
        let width = usize::from(channels).max(1);
        let mut frames = u32::try_from(pcm.len() / width)
            .map_err(|_| invalid(tr!("Block zu groß", "Block too large")))?;
        let bytes = u32::try_from(pcm.len() * 4)
            .map_err(|_| invalid(tr!("Block zu groß", "Block too large")))?;
        let mut list = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: u32::from(channels),
                data_byte_size: bytes,
                data: pcm.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: The buffer holds `frames` interleaved frames in the client format.
        check("ExtAudioFileRead", unsafe {
            ExtAudioFileRead(self.0, &raw mut frames, &raw mut list)
        })?;
        Ok(frames)
    }

    /// Continues reading at `frame`, counted in the file's sample rate.
    pub fn seek(&self, frame: u64) -> io::Result<()> {
        let frame = i64::try_from(frame).unwrap_or(i64::MAX);
        // SAFETY: Plain call on an open file.
        check("ExtAudioFileSeek", unsafe {
            ExtAudioFileSeek(self.0, frame)
        })
    }
}

impl Drop for ExtFile {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Disposed exactly once; an error here is reported by `close` only.
            unsafe { ExtAudioFileDispose(self.0) };
        }
    }
}

/// Interleaved 32-bit float, the format in which the app hands over and reads back samples.
pub fn float_format(rate: u32, channels: u16) -> StreamDescription {
    let bytes = 4 * u32::from(channels);
    StreamDescription {
        sample_rate: f64::from(rate),
        format_id: FORMAT_LINEAR_PCM,
        format_flags: FLAG_IS_FLOAT | FLAG_IS_PACKED,
        bytes_per_packet: bytes,
        frames_per_packet: 1,
        bytes_per_frame: bytes,
        channels_per_frame: u32::from(channels),
        bits_per_channel: 32,
        reserved: 0,
    }
}
