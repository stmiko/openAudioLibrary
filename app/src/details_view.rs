//! Liest fehlende Angaben zu vorgemerkten Titeln von deren Titelseite.
//!
//! Nicht jeder Weg in die Liste nennt Künstler, Album, Jahr und Cover: Die
//! Kacheln der Suche zeigen nur den Künstler. Die Titelseite `/tracks/<ID>`
//! nennt alles (gemessen am 11-12-2026). Eine eigene Webansicht lädt sie
//! außerhalb des Fensters, stumm und mit gesperrter Wiedergabe, einen Titel
//! nach dem anderen.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use wry::WebViewBuilderExtWindows;

use crate::browse_view;
use crate::tracks::{self, Message};

/// Kennung für `webplayer_tracks.js`; muss vor diesem Skript laufen.
const LOOKUP: &str = "window.__audioLibraryLookup = true;";
/// Versuche je Titel, danach bleibt er, wie er ist.
const ATTEMPTS: u8 = 2;
/// Das Skript meldet sich spätestens nach 20 s; danach zählt der Versuch als
/// gescheitert.
const TIMEOUT: Duration = Duration::from_secs(40);

/// Was noch zu lesen ist. Die Ansicht selbst gehört dem Aufrufer.
#[derive(Default)]
pub struct Queue {
    current: Option<(String, Instant)>,
    attempts: HashMap<String, u8>,
    complete: HashSet<String>,
}

impl Queue {
    /// Nächster Titel aus `ids`, zu dem `missing` noch etwas vermisst; `None`,
    /// solange einer gelesen wird. Vollständige Titel werden nur einmal
    /// geprüft, denn `missing` liest das Cover von der Platte.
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

    /// Die Seite zu `id` hat geantwortet; wahr, wenn darauf gewartet wurde.
    pub fn answered(&mut self, id: &str) -> bool {
        let expected = self.current.as_ref().is_some_and(|(wait, _)| wait == id);
        if expected {
            self.current = None;
        }
        expected
    }

    /// Titel, dessen Seite zu lange nicht geantwortet hat.
    pub fn expired(&mut self, now: Instant) -> Option<String> {
        let since = self.current.as_ref()?.1;
        if now.saturating_duration_since(since) < TIMEOUT {
            return None;
        }
        self.current.take().map(|(id, _)| id)
    }

    pub fn waiting(&self) -> bool {
        self.current.is_some()
    }

    /// Entfernte Titel werden beim nächsten Vormerken neu geprüft.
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

pub fn address(id: &str) -> String {
    format!("{}tracks/{id}", browse_view::HOME)
}

/// Öffnet die Ansicht. Lässt sie sich nicht stummschalten, wird sie wieder
/// geschlossen.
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
        .with_initialization_script(LOOKUP)
        .with_initialization_script(include_str!("webplayer_tracks.js"))
        .with_ipc_handler(move |request| {
            if !tracks::from_webplayer(request.uri().scheme_str(), request.uri().host()) {
                return;
            }
            // Nur diese beiden Meldungen; alles andere gehört zum Webplayer.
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
    browse_view::mute(&view).map_err(|error| format!("Stummschalten fehlgeschlagen: {error}"))?;
    Ok(view)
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
        assert!(!queue.answered("C"), "nicht gefragt");
        assert!(queue.answered("A"));
        // Fehlt danach noch etwas, folgt genau ein weiterer Versuch.
        assert_eq!(queue.next(ids(), missing, now).as_deref(), Some("A"));
        assert_eq!(queue.expired(now + TIMEOUT / 2), None);
        assert_eq!(queue.expired(now + TIMEOUT).as_deref(), Some("A"));
        assert_eq!(queue.next(ids(), missing, now).as_deref(), Some("C"));
        assert!(queue.answered("C"));
        // Vollständige Titel kosten keine weitere Prüfung.
        let checked = std::cell::RefCell::new(Vec::new());
        let complete = |id: &str| {
            checked.borrow_mut().push(id.to_owned());
            false
        };
        assert_eq!(queue.next(ids(), complete, now), None);
        assert_eq!(queue.next(ids(), complete, now), None);
        assert_eq!(*checked.borrow(), ["C"]);
        // Neu vorgemerkt beginnt der Titel von vorn.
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
