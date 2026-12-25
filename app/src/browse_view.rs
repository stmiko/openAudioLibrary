//! Second web view to browse while the web player is recording.
//!
//! Both views share the `WebView2` environment and login, so this view belongs to the
//! captured process tree. Mute it and block playback in the page script. On 2026-12-11
//! (`investigation.cany/investigation/browse-view-proof`), the muted view's test tone was
//! absent from the recording and the first view continued without gaps.
//!
//! On macOS every `WKWebView` of the app plays through the same `WebKit` GPU process, and the
//! process tap cannot tell the views apart. The view is therefore muted and its media
//! playback suspended before it loads its first page; measurements in ADR 0010.

#![allow(
    unsafe_code,
    reason = "WebView2 COM call and WebKit calls to mute the view"
)]

use std::sync::mpsc::Sender;

#[cfg(target_os = "macos")]
use objc2::{msg_send, runtime::NSObjectProtocol, sel};
#[cfg(target_os = "windows")]
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Environment, ICoreWebView2_8};
#[cfg(target_os = "windows")]
use windows_webview::core::Interface;
#[cfg(target_os = "macos")]
use wry::WebViewExtMacOS;
#[cfg(target_os = "windows")]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

use crate::app_log;
use crate::tracks;
use crate::tracks::Message;
use crate::trf;

/// Home page of the web player. Only addresses underneath are taken over as starting
/// address.
pub const HOME: &str = "https://music.amazon.de/";

/// Identifier for `webplayer_tracks.js`; must run before this script.
pub const BROWSE_ONLY: &str = "window.__audioLibraryBrowseOnly = true;";

/// Address with which the view begins: the last page of the web player shown. Parameters are
/// eliminated because `do=play` would start a track.
pub fn start_address(current: Option<&str>) -> String {
    current
        .filter(|url| url.starts_with(HOME))
        .and_then(|url| url.split(['?', '#']).next())
        .unwrap_or(HOME)
        .to_owned()
}

/// Only queue requests may change the task list. Other messages describe playback.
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

/// What the view has in common on both systems: size, page scripts and message filter.
fn builder(
    context: &mut wry::WebContext,
    bounds: wry::Rect,
    sender: Sender<Result<Message, String>>,
    repaint: egui::Context,
) -> wry::WebViewBuilder<'_> {
    wry::WebViewBuilder::new_with_web_context(context)
        .with_bounds(bounds)
        .with_initialization_script(BROWSE_ONLY)
        .with_initialization_script(crate::i18n::webplayer_script())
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
    let view = builder(context, bounds, sender, repaint)
        .with_environment(environment.clone())
        .with_url(url)
        .build_as_child(frame)
        .map_err(|error| error.to_string())?;
    mute(&view).map_err(|error| {
        trf!(
            "Stummschalten fehlgeschlagen: {error}",
            "Muting failed: {error}"
        )
    })?;
    app_log::info(app_log::Area::Webplayer, "Browsing view opened");
    Ok(view)
}

/// Mute this view on the thread that created it.
#[cfg(target_os = "windows")]
pub fn mute(view: &wry::WebView) -> windows_webview::core::Result<()> {
    let core: ICoreWebView2_8 = view.webview().cast()?;
    // SAFETY: Call on the thread that created the web view.
    unsafe { core.SetIsMuted(true) }
}

/// `_WKMediaAudioMuted` of `WebKit`: only sound output, no camera or microphone.
#[cfg(target_os = "macos")]
const MEDIA_AUDIO_MUTED: usize = 1;

/// Mutes the view and suspends its media playback, both for all pages it loads later.
///
/// `setAllMediaPlaybackSuspended` stops media elements but not Web Audio (measured on
/// 25-12-2026), so the view also needs `_setPageMuted:`, which `WebKit` does not document.
///
/// # Errors
///
/// This macOS version does not have `_setPageMuted:`; the view must not be used then.
#[cfg(target_os = "macos")]
fn silence(view: &wry::WebView) -> Result<(), String> {
    let webview = view.webview();
    if !webview.respondsToSelector(sel!(_setPageMuted:))
        || !webview.respondsToSelector(sel!(_mediaMutedState))
    {
        return Err(crate::tr!(
            "WebKit bietet keine Stummschaltung für die Ansicht",
            "WebKit offers no muting for the view"
        )
        .into());
    }
    // SAFETY: Called on the main thread that created the view; both selectors exist and use
    // an `NSUInteger` option set (method encodings read on 25-12-2026). The completion
    // handler may be null (`WKWebView.h`).
    let state: usize = unsafe {
        let () = msg_send![&*webview, _setPageMuted: MEDIA_AUDIO_MUTED];
        webview.setAllMediaPlaybackSuspended_completionHandler(true, None);
        msg_send![&*webview, _mediaMutedState]
    };
    if state & MEDIA_AUDIO_MUTED == 0 {
        return Err(crate::tr!(
            "WebKit hat die Ansicht nicht stummgeschaltet",
            "WebKit did not mute the view"
        )
        .into());
    }
    Ok(())
}

/// Opens the view. It is silenced before the first page loads; if that fails, it is closed
/// again and nothing was loaded.
///
/// # Errors
///
/// The view cannot be created, silenced or loaded.
#[cfg(target_os = "macos")]
pub fn open(
    frame: &eframe::Frame,
    context: &mut wry::WebContext,
    _environment: &crate::exclusive_webview::Environment,
    url: &str,
    bounds: wry::Rect,
    sender: Sender<Result<Message, String>>,
    repaint: egui::Context,
) -> Result<wry::WebView, String> {
    // Without an address: the page is loaded only after `silence`.
    let view = builder(context, bounds, sender, repaint)
        .build_as_child(frame)
        .map_err(|error| error.to_string())?;
    silence(&view).map_err(|error| {
        trf!(
            "Stummschalten fehlgeschlagen: {error}",
            "Muting failed: {error}"
        )
    })?;
    view.load_url(url).map_err(|error| error.to_string())?;
    app_log::info(app_log::Area::Webplayer, "Browsing view opened, muted");
    Ok(view)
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
