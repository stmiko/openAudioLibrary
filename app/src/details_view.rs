//! Read missing information about queued tracks from their track page.
//!
//! Search tiles show only the artist. The track page `/tracks/<ID>` supplies the artist,
//! album, year and cover (verified on 2026-12-11). A separate muted offscreen view loads one
//! page at a time with playback blocked.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
#[cfg(target_os = "windows")]
use wry::WebViewBuilderExtWindows;

use crate::browse_view;
#[cfg(target_os = "windows")]
use crate::tracks;
use crate::tracks::Message;
#[cfg(target_os = "windows")]
use crate::trf;

/// Identifier for `webplayer_tracks.js`; must run before this script.
#[cfg(target_os = "windows")]
const LOOKUP: &str = "window.__audioLibraryLookup = true;";
/// Try each track, then he stays as he is.
const ATTEMPTS: u8 = 2;
/// The script reports at the latest after 20 s; after that, the attempt counts as a failure.
const TIMEOUT: Duration = Duration::from_secs(40);

/// What else is to be read. The view itself belongs to the caller.
#[derive(Default)]
pub struct Queue {
    current: Option<(String, Instant)>,
    attempts: HashMap<String, u8>,
    complete: HashSet<String>,
}

impl Queue {
    /// Next track from `ids`, to which `missing` still misses something; `None`, as long as
    /// one is read. Full tracks are only checked once, because `missing` reads the cover
    /// from the record.
    pub fn next<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a str>,
        missing: impl Fn(&str) -> bool,
        now: Instant,
    ) -> Option<String> {
        if self.current.is_some() {
            return None;
        }
        for id in ids {
            let used = self.attempts.get(id).copied().unwrap_or(0);
            if used >= ATTEMPTS || self.complete.contains(id) {
                continue;
            }
            if !missing(id) {
                self.complete.insert(id.to_owned());
                continue;
            }
            self.attempts.insert(id.to_owned(), used + 1);
            self.current = Some((id.to_owned(), now));
            return Some(id.to_owned());
        }
        None
    }

    /// The page to `id` responded; true if it was waited for.
    pub fn answered(&mut self, id: &str) -> bool {
        let expected = self.current.as_ref().is_some_and(|(wait, _)| wait == id);
        if expected {
            self.current = None;
        }
        expected
    }

    /// Track whose page has not responded for too long.
    pub fn expired(&mut self, now: Instant) -> Option<String> {
        let since = self.current.as_ref()?.1;
        if now.saturating_duration_since(since) < TIMEOUT {
            return None;
        }
        self.current.take().map(|(id, _)| id)
    }

    /// `true` as long as you wait for the response of a detail page.
    pub fn waiting(&self) -> bool {
        self.current.is_some()
    }

    /// Check removed tracks again the next time they are queued.
    pub fn forget(&mut self, ids: &[String]) {
        for id in ids {
            self.attempts.remove(id);
            self.complete.remove(id);
        }
        if self
            .current
            .as_ref()
            .is_some_and(|(id, _)| ids.contains(id))
        {
            self.current = None;
        }
    }
}

/// Address of the detail page of a track in the web player.
pub fn address(id: &str) -> String {
    format!("{}tracks/{id}", browse_view::HOME)
}

/// Opens the view. If it cannot be muted, it will be closed again.
#[cfg(target_os = "windows")]
pub fn open(
    frame: &eframe::Frame,
    context: &mut wry::WebContext,
    environment: &ICoreWebView2Environment,
    url: &str,
    bounds: wry::Rect,
    sender: Sender<Result<Message, String>>,
    repaint: egui::Context,
) -> Result<wry::WebView, String> {
    let view = wry::WebViewBuilder::new_with_web_context(context)
        .with_environment(environment.clone())
        .with_url(url)
        .with_bounds(bounds)
        .with_focused(false)
        .with_initialization_script(browse_view::BROWSE_ONLY)
        .with_initialization_script(crate::i18n::webplayer_script())
        .with_initialization_script(LOOKUP)
        .with_initialization_script(include_str!("webplayer_tracks.js"))
        .with_ipc_handler(move |request| {
            if !tracks::from_webplayer(request.uri().scheme_str(), request.uri().host()) {
                return;
            }
            // Only these two messages; everything else belongs to the web player.
            let message = tracks::parse(request.body());
            if matches!(
                message,
                Ok(Message::TrackDetails { .. } | Message::TrackCover { .. })
            ) && sender.send(message).is_ok()
            {
                repaint.request_repaint();
            }
        })
        .build_as_child(frame)
        .map_err(|error| error.to_string())?;
    browse_view::mute(&view).map_err(|error| {
        trf!(
            "Stummschalten fehlgeschlagen: {error}",
            "Muting failed: {error}"
        )
    })?;
    Ok(view)
}

/// The details view is not opened on macOS: so far only the browsing view has been measured
/// next to a running recording (ADR 0010).
///
/// # Errors
///
/// Always, with the reason.
#[cfg(target_os = "macos")]
pub fn open(
    _frame: &eframe::Frame,
    _context: &mut wry::WebContext,
    _environment: &crate::exclusive_webview::Environment,
    _url: &str,
    _bounds: wry::Rect,
    _sender: Sender<Result<Message, String>>,
    _repaint: egui::Context,
) -> Result<wry::WebView, String> {
    Err(crate::tr!(
        "Unter macOS werden Titelseiten nicht im Hintergrund gelesen",
        "Track pages are not read in the background on macOS"
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_read_one_after_the_other_and_at_most_twice() {
        let now = Instant::now();
        let mut queue = Queue::default();
        let missing = |id: &str| id != "B";
        let ids = || ["A", "B", "C"].into_iter();
        assert_eq!(queue.next(ids(), missing, now).as_deref(), Some("A"));
        assert!(queue.waiting());
        assert_eq!(queue.next(ids(), missing, now), None);
        assert!(!queue.answered("C"), "not asked");
        assert!(queue.answered("A"));
        // If something is missing afterwards, exactly another attempt will follow.
        assert_eq!(queue.next(ids(), missing, now).as_deref(), Some("A"));
        assert_eq!(queue.expired(now + TIMEOUT / 2), None);
        assert_eq!(queue.expired(now + TIMEOUT).as_deref(), Some("A"));
        assert_eq!(queue.next(ids(), missing, now).as_deref(), Some("C"));
        assert!(queue.answered("C"));
        // Complete track does not cost any further examination.
        let checked = std::cell::RefCell::new(Vec::new());
        let complete = |id: &str| {
            checked.borrow_mut().push(id.to_owned());
            false
        };
        assert_eq!(queue.next(ids(), complete, now), None);
        assert_eq!(queue.next(ids(), complete, now), None);
        assert_eq!(*checked.borrow(), ["C"]);
        // Newly noted, the track starts all over again.
        queue.forget(&["A".into()]);
        assert_eq!(queue.next(ids(), missing, now).as_deref(), Some("A"));
        queue.forget(&["A".into()]);
        assert!(!queue.waiting());
    }

    #[test]
    fn address_is_the_title_page_without_parameters() {
        assert_eq!(
            address("B0BTWRZPPH"),
            "https://music.amazon.de/tracks/B0BTWRZPPH"
        );
    }
}
