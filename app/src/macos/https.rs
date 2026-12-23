//! HTTPS requests of the macOS build through the system's `/usr/bin/curl`. macOS ships it
//! with its own TLS and certificate store; the app adds no network library of its own.
//!
//! `curl` writes the header blocks of all responses (one per redirect) and the body to the
//! standard output (`--include`); the last header block belongs to the body.

#![forbid(unsafe_code)]

use std::io;
use std::process::Command;
use std::time::Duration;

use crate::{tr, trf};

/// Response from a server.
#[derive(Debug)]
pub struct Response {
    pub status: u32,
    /// `Retry-After` in seconds, if the server sent it as a number.
    pub retry_after: Option<u32>,
    pub body: Vec<u8>,
}

/// Waiting time for the connection and for the whole transfer.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Get `https://{host}{path}` with `GET`, following redirects to HTTPS addresses only.
/// Longer responses than `max_bytes` are rejected.
///
/// # Errors
///
/// `curl` does not start, or reports a network, TLS or timeout error, or the response is too
/// long or not readable. An HTTP error status is not an error, but is in
/// [`Response::status`].
pub fn get(host: &str, path: &str, user_agent: &str, max_bytes: usize) -> io::Result<Response> {
    if host.contains(['/', '@', ':', ' ']) || !path.starts_with('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!("Ungültige Adresse", "Invalid address"),
        ));
    }
    let seconds = TIMEOUT.as_secs().to_string();
    let output = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--include",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            &seconds,
            "--max-time",
            &seconds,
            "--max-filesize",
            &max_bytes.to_string(),
            "--user-agent",
            user_agent,
            "--url",
            &format!("https://{host}{path}"),
        ])
        .output()?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let kind = match output.status.code() {
            Some(28) => io::ErrorKind::TimedOut,
            _ => io::ErrorKind::Other,
        };
        return Err(io::Error::new(
            kind,
            trf!("Netzwerkfehler: {message}", "Network error: {message}"),
        ));
    }
    let response = parse(&output.stdout)?;
    if response.body.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            trf!(
                "Antwort größer als {max_bytes} Bytes",
                "Response larger than {max_bytes} bytes"
            ),
        ));
    }
    Ok(response)
}

/// Splits the output of `curl --include` into the last status, `Retry-After` and body.
fn parse(output: &[u8]) -> io::Result<Response> {
    let unreadable = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            tr!(
                "Antwort ohne lesbaren Kopf",
                "Response without a readable header"
            ),
        )
    };
    let mut rest = output;
    let mut last_head = None;
    while rest.starts_with(b"HTTP/") {
        let end = rest
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(unreadable)?;
        let (head, after) = rest.split_at(end);
        last_head = Some(head);
        rest = after.get(4..).unwrap_or_default();
    }
    let head = std::str::from_utf8(last_head.ok_or_else(unreadable)?).map_err(|_| unreadable())?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(unreadable)?;
    let retry_after = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, value)| value.trim().parse().ok());
    Ok(Response {
        status,
        retry_after,
        body: rest.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn the_last_header_block_belongs_to_the_body() {
        let output = b"HTTP/1.1 307 Temporary Redirect\r\nLocation: https://b/\r\n\r\nHTTP/2 429\r\nretry-after: 12\r\n\r\nbody";
        let response = parse(output).unwrap();
        assert_eq!(response.status, 429);
        assert_eq!(response.retry_after, Some(12));
        assert_eq!(response.body, b"body");
    }

    #[test]
    fn output_without_header_is_rejected() {
        assert!(parse(b"body").is_err());
    }
}
