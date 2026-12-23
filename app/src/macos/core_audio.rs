//! Core Audio declarations and property helpers shared by the process tap
//! (`process_capture/coreaudio.rs`) and the output muting (`output_mute.rs`). Constants and
//! layouts follow the macOS SDK headers `AudioHardware.h`, `AudioHardwareBase.h` and
//! `CoreAudioBaseTypes.h`.

#![allow(unsafe_code, reason = "Core Audio calls")]

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2_foundation::NSString;

use crate::trf;

pub type AudioObjectId = u32;
pub type OsStatus = i32;

#[repr(C)]
pub struct PropertyAddress {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    pub fn AudioObjectGetPropertyDataSize(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> OsStatus;
    pub fn AudioObjectGetPropertyData(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> OsStatus;
    pub fn AudioObjectSetPropertyData(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> OsStatus;
}

/// Four-character code as Core Audio writes it in its headers.
pub const fn code(text: [u8; 4]) -> u32 {
    u32::from_be_bytes(text)
}

pub const SYSTEM_OBJECT: AudioObjectId = 1;
pub const SCOPE_GLOBAL: u32 = code(*b"glob");
pub const SCOPE_OUTPUT: u32 = code(*b"outp");
pub const ELEMENT_MAIN: u32 = 0;
pub const DEFAULT_OUTPUT_DEVICE: u32 = code(*b"dOut");
pub const DEVICE_UID: u32 = code(*b"uid ");
pub const TRANSLATE_UID_TO_DEVICE: u32 = code(*b"uidd");
pub const DEVICE_MUTE: u32 = code(*b"mute");

pub fn address(selector: u32, scope: u32) -> PropertyAddress {
    PropertyAddress {
        selector,
        scope,
        element: ELEMENT_MAIN,
    }
}

/// Text for a failed step with its `OSStatus`.
pub fn failed(step: &str, status: OsStatus) -> String {
    trf!(
        "{step} fehlgeschlagen (OSStatus {status})",
        "{step} failed (OSStatus {status})"
    )
}

/// Reads a property of fixed size; `Err` holds the `OSStatus`.
pub fn get<T: Default>(object: AudioObjectId, address: &PropertyAddress) -> Result<T, OsStatus> {
    let mut value = T::default();
    let mut size = crate::numeric::size_u32(&value);
    // SAFETY: `value` is a valid output of `size` bytes on the stack.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            address,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut value).cast(),
        )
    };
    if status == 0 {
        Ok(value)
    } else {
        Err(status)
    }
}

/// Writes a property of fixed size; `Err` holds the `OSStatus`.
pub fn set<T>(object: AudioObjectId, address: &PropertyAddress, value: &T) -> Result<(), OsStatus> {
    let size = crate::numeric::size_u32(value);
    // SAFETY: `value` points to `size` readable bytes during the call.
    let status = unsafe {
        AudioObjectSetPropertyData(
            object,
            address,
            0,
            std::ptr::null(),
            size,
            std::ptr::from_ref(value).cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(status)
    }
}

/// The default output device.
pub fn default_output() -> Result<AudioObjectId, String> {
    let device: AudioObjectId =
        get(SYSTEM_OBJECT, &address(DEFAULT_OUTPUT_DEVICE, SCOPE_GLOBAL))
            .map_err(|status| failed("kAudioHardwarePropertyDefaultOutputDevice", status))?;
    if device == 0 {
        return Err(trf!(
            "Kein Standard-Ausgabegerät",
            "No default output device"
        ));
    }
    Ok(device)
}

/// Persistent UID of `device`.
pub fn device_uid(device: AudioObjectId) -> Result<Retained<NSString>, String> {
    let mut uid: *mut NSString = std::ptr::null_mut();
    let mut size = crate::numeric::size_u32(&uid);
    let address = address(DEVICE_UID, SCOPE_GLOBAL);
    // SAFETY: `uid` takes a `CFStringRef`, which is toll-free bridged to `NSString`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &raw const address,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut uid).cast(),
        )
    };
    if status != 0 {
        return Err(failed("kAudioDevicePropertyDeviceUID", status));
    }
    // SAFETY: Core Audio hands over a retained string, which `Retained` releases.
    unsafe { Retained::from_raw(uid) }.ok_or_else(|| failed("kAudioDevicePropertyDeviceUID", 0))
}

/// Device with the persistent UID `uid`.
pub fn device_with_uid(uid: &str) -> Result<AudioObjectId, String> {
    let uid = NSString::from_str(uid);
    let pointer: *const NSString = &raw const *uid;
    let mut device: AudioObjectId = 0;
    let mut size = crate::numeric::size_u32(&device);
    let address = address(TRANSLATE_UID_TO_DEVICE, SCOPE_GLOBAL);
    let qualifier_size = crate::numeric::size_u32(&pointer);
    // SAFETY: The qualifier is a `CFStringRef` (toll-free bridged), alive during the call;
    // `device` is an output on the stack.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &raw const address,
            qualifier_size,
            (&raw const pointer).cast(),
            &raw mut size,
            (&raw mut device).cast(),
        )
    };
    if status != 0 {
        return Err(failed("kAudioHardwarePropertyTranslateUIDToDevice", status));
    }
    if device == 0 {
        return Err(trf!(
            "Ausgabegerät nicht gefunden",
            "Output device not found"
        ));
    }
    Ok(device)
}
