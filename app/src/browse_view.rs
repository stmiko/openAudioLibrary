//! Zweite Webansicht zum Stöbern, während der Webplayer aufnimmt.
//!
//! Sie nutzt dieselbe WebView2-Umgebung und damit dieselbe Anmeldung. Ihr Ton
//! gehört deshalb zum aufgenommenen Prozessbaum: Die Ansicht ist stumm, und
//! ihr Seitenskript lässt keine Wiedergabe zu. Gemessen am 11-12-2026
//! (`investigation.cany/investigation/browse-view-proof`): Ein Ton aus der
//! stummen Ansicht fehlt in der Aufnahme, und die Aufnahme der ersten Ansicht
//! bleibt ohne Lücke.

use std::sync::mpsc::Sender;

use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Environment, ICoreWebView2_8};
use windows_webview::core::Interface;
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

use crate::app_log;
use crate::tracks::{self, Message};

pub const HOME: &str = "https://music.amazon.de/";

/// Kennung für `webplayer_tracks.js`; muss vor diesem Skript laufen.
pub const BROWSE_ONLY: &str = "window.__audioLibraryBrowseOnly = true;";

/// Adresse, mit der die Ansicht beginnt: die zuletzt gezeigte Seite des
/// Webplayers. Parameter entfallen, denn `do=play` würde einen Titel starten.
pub fn start_address(current: Option<&str>) -> String {
    current
        .filter(|url| url.starts_with(HOME))
        .and_then(|url| url.split(['?', '#']).next())
        .unwrap_or(HOME)
        .to_owned()
}

/// Wahr für Meldungen zum Vormerken. Alles andere beschreibt die Wiedergabe
/// und darf die laufende Aufnahme nicht beeinflussen.
fn relevant(message: &Message) -> bool {
    matches!(
        message,
        Message::Add { .. }
            | Message::TrackCover { .. }
            | Message::OpenAnalysis
            | Message::AnalysisResult { .. }
            | Message::Cover { .. }
    )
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
        .with_initialization_script(BROWSE_ONLY)
        .with_initialization_script(include_str!("webplayer_tracks.js"))
        .with_ipc_handler(move |request| {
            if !tracks::from_webplayer(request.uri().scheme_str(), request.uri().host()) {
                return;
            }
            let message = tracks::parse(request.body());
            if message.as_ref().is_ok_and(|message| !relevant(message)) {
                return;
            }
            if sender.send(message).is_ok() {
                repaint.request_repaint();
            }
        })
        .build_as_child(frame)
        .map_err(|error| error.to_string())?;
    mute(&view).map_err(|error| format!("Stummschalten fehlgeschlagen: {error}"))?;
    app_log::info(app_log::Area::Webplayer, "Ansicht zum Stöbern geöffnet");
    Ok(view)
}

pub fn mute(view: &wry::WebView) -> windows_webview::core::Result<()> {
    let core: ICoreWebView2_8 = view.webview().cast()?;
    // SAFETY: Aufruf auf dem Thread, der die Webansicht erzeugt hat.
    unsafe { core.SetIsMuted(true) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_address_keeps_the_page_but_never_starts_a_title() {
        assert_eq!(start_address(None), HOME);
        assert_eq!(
            start_address(Some("https://music.amazon.de/tracks/B0A?do=play#x")),
            "https://music.amazon.de/tracks/B0A"
        );
        for foreign in [
            "https://www.amazon.de/ap/signin",
            "https://music.amazon.de.example/",
            "about:blank",
        ] {
            assert_eq!(start_address(Some(foreign)), HOME);
        }
    }

    #[test]
    fn only_messages_about_queueing_reach_the_app() {
        let message = |json: &str| tracks::parse(json).unwrap();
        for json in [
            r#"{"type":"add","track":{"id":"A","title":"T"}}"#,
            r#"{"type":"track_cover","track":"A","bytes":[]}"#,
            r#"{"type":"open_analysis"}"#,
            r#"{"type":"analysis_result","id":1,"tracks":[]}"#,
            r#"{"type":"cover","analysis":1,"track":"A","bytes":[]}"#,
        ] {
            assert!(relevant(&message(json)), "{json}");
        }
        for json in [
            r#"{"type":"playback","state":"paused"}"#,
            r#"{"type":"now_playing","title":"T"}"#,
            r#"{"type":"current_track","track":null}"#,
            r#"{"type":"recognition_ready"}"#,
            r#"{"type":"media_position","track":{"id":"A","title":"T"},"position":1.0}"#,
            r#"{"type":"track_boundary","boundary":"end","track":{"id":"A","title":"T"},"position":1.0,"duration":1.0}"#,
        ] {
            assert!(!relevant(&message(json)), "{json}");
        }
    }
}
