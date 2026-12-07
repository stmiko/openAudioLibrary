//! Prüft, dass das Ziel zum eigenen Prozessbaum gehört.

use std::collections::HashMap;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};

use super::Error;

/// Geöffneter Zielprozess; solange das Handle lebt, wird die PID nicht neu
/// vergeben.
pub struct Target {
    pub(crate) pid: u32,
    pub(crate) handle: HANDLE,
}

// SAFETY: Prozess-Handles dürfen von jedem Thread benutzt werden.
unsafe impl Send for Target {}

impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: Das Handle gehört ausschließlich diesem Wert.
        if let Err(e) = unsafe { CloseHandle(self.handle) } {
            crate::app_log::info(
                crate::app_log::Area::Recording,
                format!("Prozess-Handle des Aufnahmeziels nicht geschlossen: {e}"),
            );
        }
    }
}

fn open(pid: u32) -> Option<Target> {
    // SAFETY: Nur Abfrage- und Warterechte.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .ok()?;
    Some(Target { pid, handle })
}

fn created(target: &Target) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [c, e, k, u] = &mut times;
    // SAFETY: Gültiges Handle und vier Ausgabewerte.
    unsafe { GetProcessTimes(target.handle, c, e, k, u) }.ok()?;
    Some(u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime))
}

fn parents() -> windows::core::Result<HashMap<u32, u32>> {
    let mut map = HashMap::new();
    // SAFETY: Schnappschuss wird nach dem Durchlauf geschlossen; `dwSize` ist
    // gesetzt.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            map.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot)?;
    }
    Ok(map)
}

/// Öffnet `pid`, wenn es der eigene Prozess oder ein Nachfahre ist. Weil
/// Eltern-PIDs wiederverwendet werden können, muss jeder Elternprozess noch
/// laufen und älter als sein Kind sein.
pub fn open_own(pid: u32) -> Result<Target, Error> {
    if pid == 0 {
        return Err(Error::InvalidTarget(pid));
    }
    let target = open(pid).ok_or(Error::InvalidTarget(pid))?;
    // SAFETY: Gültiges Handle; Wartezeit 0.
    if unsafe { WaitForSingleObject(target.handle, 0) } != WAIT_TIMEOUT {
        return Err(Error::InvalidTarget(pid));
    }
    let me = std::process::id();
    let map = parents().map_err(|e| Error::Capture("Prozessliste", e))?;
    let mut current = pid;
    let mut current_created = created(&target).ok_or(Error::InvalidTarget(pid))?;
    for _ in 0..64 {
        if current == me {
            return Ok(target);
        }
        let parent = *map.get(&current).ok_or(Error::ForeignTarget(pid))?;
        let opened = open(parent).ok_or(Error::ForeignTarget(pid))?;
        let parent_created = created(&opened).ok_or(Error::ForeignTarget(pid))?;
        if parent_created > current_created {
            return Err(Error::ForeignTarget(pid));
        }
        current = parent;
        current_created = parent_created;
    }
    Err(Error::ForeignTarget(pid))
}
