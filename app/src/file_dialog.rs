//! Windows dialog to open a file.

#![allow(unsafe_code, reason = "COM calls of the Windows file dialog")]

use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use windows::{
    core::{HRESULT, PCWSTR},
    Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_APARTMENTTHREADED,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
                FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
            },
        },
    },
};

/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: The user has canceled.
const CANCELLED: HRESULT = HRESULT(0x8007_04c7_u32.cast_signed());

struct ComGuard;

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: Balances the successful `CoInitializeEx` in `choose_file` on the same
        // thread; the guard is created only after this call.
        unsafe { CoUninitialize() }
    }
}

/// Shows the dialog with the track `title`. With `folder`, it always shows this folder when
/// opened, regardless of the last one used (`IFileDialog::SetFolder`, Microsoft Learn). If
/// the folder cannot be opened as a shell element, for example because it is missing, the
/// dialog appears without a specification. `Ok(None)` if the user aborts.
///
/// # Errors
///
/// COM and dialog errors, except for cancellation by the user.
pub fn choose_file(title: &str, folder: Option<&Path>) -> windows::core::Result<Option<PathBuf>> {
    let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let folder: Option<Vec<u16>> =
        folder.map(|folder| folder.as_os_str().encode_wide().chain(Some(0)).collect());
    // SAFETY: COM is initialized on this thread and released again via `ComGuard`; all
    // interfaces live only in this block. `title` and `folder` are null-terminated and live
    // until the end of the function. The memory supplied by `GetDisplayName` is released
    // exactly once with `CoTaskMemFree` after the text is copied.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _com = ComGuard;
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.SetTitle(PCWSTR(title.as_ptr()))?;
        if let Some(folder) = &folder {
            match SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(folder.as_ptr()), None) {
                Ok(item) => dialog.SetFolder(&item)?,
                Err(error) => crate::app_log::info(
                    crate::app_log::Area::Output,
                    format!("File dialog: start folder could not be set ({error})"),
                ),
            }
        }
        if let Err(error) = dialog.Show(GetActiveWindow()) {
            if error.code() == CANCELLED {
                return Ok(None);
            }
            return Err(error);
        }
        let item = dialog.GetResult()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = path.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(result?))
    }
}
