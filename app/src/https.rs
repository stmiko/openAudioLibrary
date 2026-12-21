//! HTTPS requests via `WinHTTP`. Windows handles proxy settings and certificate validation.

#![allow(unsafe_code, reason = "WinHTTP calls")]

use std::{ffi::c_void, io, time::Duration};

use crate::{tr, trf};
use windows::{
    core::PCWSTR,
    Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
        ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR,
        ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT,
        INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE,
    },
};

/// Response from a server.
#[derive(Debug)]
pub struct Response {
    pub status: u32,
    /// Seconds from `Retry-After`, if the server specifies it as a number.
    pub retry_after: Option<u32>,
    pub body: Vec<u8>,
}

/// Size of the read buffer in bytes.
const CHUNK: u32 = 64 * 1024;

/// Waiting time for name resolution, connection, sending and each reception.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Closes a `WinHTTP` handle upon leaving the scope.
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void, what: &str) -> io::Result<Self> {
        if raw.is_null() {
            Err(other(what, &windows::core::Error::from_win32()))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: The handle comes from WinHTTP, is not zero and is closed right here once.
        // An error in closing can no longer be dealt with sensibly.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Turns a `WinHTTP` failure into a message a user can act on.
///
/// Windows has no message text for the `WinHTTP` codes, so the error only displayed as a
/// bare number such as `0x80072EE2`. The texts follow the descriptions in Microsoft's Error
/// Messages (Winhttp.h) reference.
fn other(what: &str, error: &windows::core::Error) -> io::Error {
    let code = error.code();
    let known = [
        (
            ERROR_WINHTTP_TIMEOUT,
            io::ErrorKind::TimedOut,
            trf!(
                "Zeitüberschreitung: Der Server hat nicht innerhalb von {} s geantwortet. Bitte später erneut versuchen.", "Timeout: the server did not respond within {} s. Please try again later.",
                TIMEOUT.as_secs()
            ),
        ),
        (
            ERROR_WINHTTP_NAME_NOT_RESOLVED,
            io::ErrorKind::NotFound,
            tr!("Servername nicht gefunden. Besteht eine Internetverbindung?", "Server name not found. Is there an internet connection?").to_owned(),
        ),
        (
            ERROR_WINHTTP_CANNOT_CONNECT,
            io::ErrorKind::ConnectionRefused,
            tr!("Keine Verbindung zum Server möglich. Besteht eine Internetverbindung?", "Cannot connect to the server. Is there an internet connection?").to_owned(),
        ),
        (
            ERROR_WINHTTP_CONNECTION_ERROR,
            io::ErrorKind::ConnectionReset,
            tr!("Die Verbindung zum Server wurde unterbrochen. Bitte erneut versuchen.", "The connection to the server was interrupted. Please try again.").to_owned(),
        ),
        (
            ERROR_WINHTTP_SECURE_FAILURE,
            io::ErrorKind::Other,
            tr!("Das Zertifikat des Servers wurde nicht akzeptiert.", "The server's certificate was not accepted.").to_owned(),
        ),
    ];
    for (win32, kind, text) in known {
        if code == windows::core::HRESULT::from_win32(win32) {
            return io::Error::new(kind, text);
        }
    }
    let detail = error.message();
    if detail.trim().is_empty() {
        io::Error::other(trf!(
            "Netzwerkfehler ({what}, Code {:#010X})",
            "Network error ({what}, code {:#010X})",
            code.0
        ))
    } else {
        io::Error::other(trf!(
            "Netzwerkfehler ({what}): {detail}",
            "Network error ({what}): {detail}"
        ))
    }
}

/// Get `https://{host}{path}` with `GET`. Redirects follow `WinHTTP` itself (measured on
/// 11-12-2026: a 307 response from the Cover Art Archive ends in the image of archive.org).
/// Longer responses than `max_bytes` will be rejected.
///
/// # Errors
///
/// Network, TLS, and timeout errors, or too long a response. An HTTP error status is not an
/// error, but is in [`Response::status`].
pub fn get(host: &str, path: &str, user_agent: &str, max_bytes: usize) -> io::Result<Response> {
    let agent = wide(user_agent);
    let host = wide(host);
    let path = wide(path);
    let verb = wide("GET");
    let timeout = i32::try_from(TIMEOUT.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: All passed strings are null-terminated and live until the end of the function.
    // The handles are closed via `Handle` in reverse order (request, connection, session)
    // because Rust releases local variables in reverse order. The buffers for
    // `WinHttpQueryHeaders` and `WinHttpReadData` are as large as the transferred length.
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            tr!("WinHTTP-Sitzung", "WinHTTP session"),
        )?;
        WinHttpSetTimeouts(session.0, timeout, timeout, timeout, timeout)
            .map_err(|error| other(tr!("Zeitgrenzen", "timeouts"), &error))?;
        let connection = Handle::new(
            WinHttpConnect(
                session.0,
                PCWSTR(host.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ),
            tr!("Verbindung", "connection"),
        )?;
        let request = Handle::new(
            WinHttpOpenRequest(
                connection.0,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            tr!("Anfrage", "request"),
        )?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
            .map_err(|error| other(tr!("Senden", "send"), &error))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|error| other(tr!("Antwort", "response"), &error))?;
        let status = number_header(&request, WINHTTP_QUERY_STATUS_CODE).ok_or_else(|| {
            io::Error::other(tr!(
                "Antwort ohne Statuscode",
                "Response without status code"
            ))
        })?;
        let retry_after = number_header(&request, WINHTTP_QUERY_RETRY_AFTER);
        let mut body = Vec::new();
        let mut buffer = vec![0u8; usize::try_from(CHUNK).unwrap_or(usize::MAX)];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), CHUNK, &raw mut read)
                .map_err(|error| other(tr!("Lesen", "read"), &error))?;
            let read = usize::try_from(read).unwrap_or(usize::MAX);
            let Some(chunk) = buffer.get(..read) else {
                return Err(io::Error::other(crate::tr!(
                    "WinHTTP meldet mehr Bytes als gelesen",
                    "WinHTTP reports more bytes than were read"
                )));
            };
            if chunk.is_empty() {
                break;
            }
            if body.len() + chunk.len() > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    trf!(
                        "Antwort größer als {max_bytes} Bytes",
                        "Response larger than {max_bytes} bytes"
                    ),
                ));
            }
            body.extend_from_slice(chunk);
        }
        Ok(Response {
            status,
            retry_after,
            body,
        })
    }
}

/// A header as a number; `None` if it is missing or not a number.
///
/// # Safety
///
/// `request` must be a request whose response has already been received.
unsafe fn number_header(request: &Handle, query: u32) -> Option<u32> {
    let mut value = 0u32;
    let mut length = crate::numeric::size_u32(&value);
    // SAFETY: `value` is a `u32` and `length` specifies its exact size. `query` selects the
    // header, so the name is empty.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            query | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut value).cast()),
            &raw mut length,
            std::ptr::null_mut(),
        )
    }
    .ok()
    .map(|()| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winhttp_codes_get_a_readable_message() {
        // 0x80072EE2 is the code the online search showed without any text.
        let timeout =
            windows::core::Error::from(windows::core::HRESULT::from_win32(ERROR_WINHTTP_TIMEOUT));
        assert_eq!(timeout.code().0.cast_unsigned(), 0x8007_2EE2);
        let error = other("response", &timeout);
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().starts_with("Timeout"), "{error}");

        let unknown = windows::core::Error::from(windows::core::HRESULT::from_win32(12_999));
        let error = other("send", &unknown).to_string();
        assert!(error.starts_with("Network error (send"), "{error}");
        // Without a system text the step and the code remain for the log.
        assert!(error.contains("code 0x800732C7"), "{error}");
    }
}
