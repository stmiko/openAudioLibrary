//! Placing, showing and updating the `WebView2` views of the music page.

#![forbid(unsafe_code)]

use crate::{
    app_log, browse_view, i18n, process_capture, tr, tracks, webview_bounds, AudioLibraryApp, Page,
};
use eframe::egui;

impl AudioLibraryApp {
    /// The web player is currently on the screen. The web view is its own window above the
    /// surface; as long as a dialog has to lie above it, it is parked.
    pub(crate) fn slot_shown(&self) -> bool {
        self.music_shown() && self.browse.is_none()
    }

    /// The music side is open, and no dialogue has to be above it.
    /// Moves the keyboard focus from the web views back to the main window.
    ///
    /// A parked web view keeps the Win32 keyboard focus, so key presses would still go to
    /// the web page. Clicking into the app does not take the focus back: winit handles
    /// `WM_LBUTTONDOWN` without `SetFocus` (winit 0.30.13,
    /// `platform_impl/windows/event_loop.rs`), and key messages go to the window with the
    /// focus (Win32 documentation, "About Keyboard Input"). `WebView::focus_parent` calls
    /// `SetFocus` on the parent window (wry 0.58.2, `webview2/mod.rs`).
    fn return_keyboard_focus(&self) {
        for (name, view) in [
            ("web player", self.slot.webview.as_ref()),
            ("browsing view", self.browse.as_ref()),
        ] {
            let Some(view) = view else {
                continue;
            };
            match view.focus_parent() {
                Ok(()) => app_log::debug(
                    app_log::Area::Webplayer,
                    format!("Keyboard focus returned from {name} to the main window"),
                ),
                Err(error) => app_log::info(
                    app_log::Area::Webplayer,
                    format!("Keyboard focus of {name} not returned: {error}"),
                ),
            }
        }
    }

    fn music_shown(&self) -> bool {
        self.page == Page::Music && !self.selection_open && !self.close_prompt
    }

    /// The page that the user serves: the view to browse or the web player itself.
    pub(crate) fn used_view(&self) -> Option<&wry::WebView> {
        self.browse.as_ref().or(self.slot.webview.as_ref())
    }

    /// True, if the view is missing and needed for browsing.
    pub(crate) fn browse_wanted(&self) -> bool {
        self.browse.is_none()
            && self.browse_error.is_none()
            && self.automatic_active()
            && self.music_shown()
    }

    /// Opens, shows and closes the view to browse. If it fails, the blocked web player
    /// remains to be seen.
    pub(crate) fn update_browse_view(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !self.automatic_active() && self.page != Page::Music {
            self.close_browse_view();
        }
        let Some(rect) = self.slot.webview_rect.filter(egui::Rect::is_positive) else {
            return;
        };
        let bounds = webview_bounds(rect, ctx.pixels_per_point(), false);
        if self.browse_wanted() && self.slot.webview.is_some() {
            let (Some(context), Some(environment)) = (
                self.slot.webview_context.as_mut(),
                &self.slot.recording_environment,
            ) else {
                return;
            };
            match browse_view::open(
                frame,
                context,
                environment,
                &self.browse_address,
                bounds,
                self.slot.track_sender.clone(),
                ctx.clone(),
            ) {
                Ok(view) => self.browse = Some(view),
                Err(error) => {
                    app_log::info(
                        app_log::Area::Webplayer,
                        format!("Browsing view not opened: {error}"),
                    );
                    self.browse_error = Some(error);
                }
            }
        }
        // Unlike the web player, this view plays nothing and may be hidden.
        let shown = self.music_shown();
        if let Some(view) = &self.browse {
            if let Err(error) = view
                .set_bounds(bounds)
                .and_then(|()| view.set_visible(shown))
            {
                let error = error.to_string();
                app_log::info(
                    app_log::Area::Webplayer,
                    format!("Browsing view not usable: {error}"),
                );
                self.browse_error = Some(error);
                self.close_browse_view();
            }
        }
    }

    /// Creates the web player view when needed and places it each frame: shown in the music
    /// page, otherwise parked outside the client area.
    #[expect(
        clippy::too_many_lines,
        reason = "One sequence in fixed order; splitting by line count would separate state changes that belong together"
    )]
    pub(crate) fn update_webview(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        #[cfg(target_os = "windows")]
        use wry::WebViewBuilderExtWindows;

        // Web views not shown are parked instead of hidden: same size, outside the client
        // area, `IsVisible` remains on. Measured: A media element in a hidden WebView2
        // (`IsVisible = false`) does not start after a navigation on a new document; parked
        // it starts, even in the minimized window.
        let parked = !self.slot_shown();
        if self.screenshot_path.is_some() || self.slot.webview_error.is_some() {
            return;
        }

        let result = {
            if let Some(rect) = self.slot.webview_rect.filter(egui::Rect::is_positive) {
                let bounds = webview_bounds(rect, ctx.pixels_per_point(), parked);
                if self.slot.parked != Some(parked) {
                    self.slot.parked = Some(parked);
                    app_log::debug(
                        app_log::Area::Webplayer,
                        format!("Web view {}", if parked { "parked" } else { "shown" }),
                    );
                    if parked {
                        self.return_keyboard_focus();
                    }
                }
                if let Some(webview) = &self.slot.webview {
                    webview
                        .set_bounds(bounds)
                        .and_then(|()| webview.set_visible(true))
                } else {
                    if !self.prepare_recording_environment(ctx) {
                        return;
                    }
                    if self.slot.webview_context.is_none() {
                        let Some(profile) = &self.slot.recording_profile else {
                            let message = crate::logged!(
                                info,
                                app_log::Area::Webplayer,
                                "Webplayer-Profil ist nicht verfügbar.",
                                "Web player profile is not available."
                            )
                            .to_owned();
                            self.slot.webview_error = Some(message);
                            return;
                        };
                        self.slot.webview_context =
                            Some(wry::WebContext::new(Some(profile.path().to_path_buf())));
                    }

                    let Some(context) = self.slot.webview_context.as_mut() else {
                        self.slot.webview_error = Some(
                            tr!(
                                "Webplayer-Profil ist nicht verfügbar.",
                                "Web player profile is not available."
                            )
                            .into(),
                        );
                        ctx.request_repaint();
                        return;
                    };
                    let sender = self.slot.track_sender.clone();
                    let navigation_sender = self.slot.track_sender.clone();
                    let repaint = ctx.clone();
                    let navigation_repaint = ctx.clone();
                    app_log::info(app_log::Area::Webplayer, "Creating the web view");
                    let Some(environment) = &self.slot.recording_environment else {
                        let message = crate::logged!(
                            info,
                            app_log::Area::Webplayer,
                            "Exklusive Webplayer-Umgebung ist nicht verfügbar.",
                            "Exclusive web player environment is not available."
                        )
                        .to_owned();
                        self.slot.webview_error = Some(message);
                        return;
                    };
                    let builder = wry::WebViewBuilder::new_with_web_context(context);
                    // WebView2 takes the autoplay policy from the exclusive environment;
                    // `WKWebView` gets it from the builder.
                    #[cfg(target_os = "windows")]
                    let builder = builder.with_environment(environment.clone());
                    #[cfg(target_os = "macos")]
                    let builder = {
                        let _ = environment;
                        let new_window_sender = self.slot.new_window_sender.clone();
                        let new_window_repaint = ctx.clone();
                        builder.with_autoplay(true).with_new_window_req_handler(
                            move |address, _features| {
                                // Opened in the web player's own view on the next frame.
                                if new_window_sender.send(address).is_ok() {
                                    new_window_repaint.request_repaint();
                                }
                                wry::NewWindowResponse::Deny
                            },
                        )
                    };
                    builder
                        .with_url(browse_view::HOME)
                        .with_bounds(bounds)
                        .with_navigation_handler(move |_| {
                            // The address remains outside, it can contain parameters.
                            app_log::debug(app_log::Area::Webplayer, "Page navigation");
                            let title_reset =
                                navigation_sender.send(Ok(tracks::Message::NowPlaying {
                                    title: None,
                                    artist: None,
                                    album: None,
                                    artwork: None,
                                }));
                            let playback_reset = navigation_sender
                                .send(Ok(tracks::Message::Playback { state: None }));
                            let track_reset = navigation_sender
                                .send(Ok(tracks::Message::CurrentTrack { track: None }));
                            if title_reset.is_ok() || playback_reset.is_ok() || track_reset.is_ok()
                            {
                                navigation_repaint.request_repaint();
                            }
                            true
                        })
                        .with_initialization_script(i18n::webplayer_script())
                        .with_initialization_script(include_str!("../webplayer_tracks.js"))
                        .with_ipc_handler(move |request| {
                            if !tracks::from_webplayer(
                                request.uri().scheme_str(),
                                request.uri().host(),
                            ) {
                                app_log::debug(
                                    app_log::Area::Webplayer,
                                    "Message from a foreign origin discarded",
                                );
                                return;
                            }
                            let mut message = tracks::parse(request.body());
                            if let Ok(
                                tracks::Message::TrackBoundary { received_at, .. }
                                | tracks::Message::MediaPosition { received_at, .. },
                            ) = &mut message
                            {
                                *received_at = Some(process_capture::clock_now());
                            }
                            if sender.send(message).is_ok() {
                                repaint.request_repaint();
                            }
                        })
                        .build_as_child(frame)
                        .map(|webview| self.slot.webview = Some(webview))
                }
            } else {
                Ok(())
            }
        };

        if let Err(error) = result {
            self.slot.webview = None;
            #[cfg(target_os = "windows")]
            let message = crate::logged!(
                info,
                app_log::Area::Webplayer,
                "Webplayer konnte nicht gestartet werden: {error}. WebView2 Runtime prüfen.",
                "Web player could not be started: {error}. Check the WebView2 Runtime."
            );
            // WebKit is part of macOS; there is no runtime to check.
            #[cfg(target_os = "macos")]
            let message = crate::logged!(
                info,
                app_log::Area::Webplayer,
                "Webplayer konnte nicht gestartet werden: {error}.",
                "Web player could not be started: {error}."
            );
            self.slot.webview_error = Some(message);
            ctx.request_repaint();
        }
        if self.slot.recognition_needs_sync {
            if let Some(webview) = &self.slot.webview {
                // The language goes along so that a reloaded page uses the current one.
                let script = format!(
                    "{} if (window.__audioLibrarySetRecognition) window.__audioLibrarySetRecognition({});",
                    i18n::webplayer_script(),
                    self.recognition_enabled
                );
                match webview.evaluate_script(&script) {
                    Ok(()) => {
                        self.slot.recognition_needs_sync = false;
                        app_log::debug(
                            app_log::Area::Recognition,
                            format!(
                                "Recognition handed to the page: {}",
                                if self.recognition_enabled {
                                    "on"
                                } else {
                                    "off"
                                }
                            ),
                        );
                    }
                    Err(error) => {
                        self.slot.recognition_needs_sync = false;
                        self.track_status = crate::logged!(
                            info,
                            app_log::Area::Recognition,
                            "Erkennung konnte nicht umgeschaltet werden: {error}",
                            "Recognition could not be switched: {error}"
                        );
                    }
                }
            }
        }
        #[cfg(target_os = "macos")]
        self.open_new_window_requests();
        if let Some((locked, script)) = self.page_lock_change() {
            if let Some(webview) = &self.slot.webview {
                // Treat the state as sent even on failure to avoid retrying every frame.
                self.slot.page_lock_sent = Some(locked);
                match webview.evaluate_script(&script) {
                    Ok(()) => app_log::debug(
                        app_log::Area::Webplayer,
                        if locked {
                            "Web player controls locked for the recording"
                        } else {
                            "Web player controls released"
                        },
                    ),
                    Err(error) => app_log::info(
                        app_log::Area::Webplayer,
                        format!("Web player lock not switched: {error}"),
                    ),
                }
            }
        }
    }

    /// Script that gives the browsing and the details view the current language, once per
    /// request; `None` if nothing is to be sent. Views opened later get the language from
    /// their start script.
    pub(crate) fn side_view_language(&mut self) -> Option<String> {
        std::mem::take(&mut self.side_views_need_language).then(i18n::webplayer_script)
    }

    /// Sends the current language to the browsing and the details view without reloading
    /// them, so a language switch applies to them at once.
    pub(crate) fn update_side_view_language(&mut self) {
        let Some(script) = self.side_view_language() else {
            return;
        };
        for (name, view) in [
            ("browsing view", self.browse.as_ref()),
            ("details view", self.details_view.as_ref()),
        ] {
            let Some(view) = view else {
                continue;
            };
            match view.evaluate_script(&script) {
                Ok(()) => app_log::debug(
                    app_log::Area::Webplayer,
                    format!("Language {} passed to the {name}", i18n::current().code()),
                ),
                Err(error) => app_log::info(
                    app_log::Area::Webplayer,
                    format!("Language could not be passed to the {name}: {error}"),
                ),
            }
        }
    }

    /// Lock the page during automatic recording. Return the new state and script if the page
    /// needs an update.
    /// Opens the addresses the page wanted to show in a new window in the web player's own
    /// view. Not during a recording: leaving the page there would end it.
    #[cfg(target_os = "macos")]
    fn open_new_window_requests(&mut self) {
        while let Ok(address) = self.slot.new_window_receiver.try_recv() {
            // Parameters stay out of the log, they can carry session data.
            let shown = address.split(['?', '#']).next().unwrap_or_default();
            let message = if !(address.starts_with("https://") || address.starts_with("http://")) {
                format!("New window for “{shown}” refused: not a web address")
            } else if self.slot.automatic_recording.is_some() {
                format!("New window for {shown} refused during the recording")
            } else if let Some(webview) = &self.slot.webview {
                match webview.load_url(&address) {
                    Ok(()) => format!("New window for {shown} opened in the web player"),
                    Err(error) => format!("New window for {shown} could not be opened: {error}"),
                }
            } else {
                format!("New window for {shown} refused: no web player view")
            };
            app_log::info(app_log::Area::Webplayer, message);
        }
    }

    pub(crate) fn page_lock_change(&self) -> Option<(bool, String)> {
        let locked = self.slot.automatic_recording.is_some();
        (self.slot.page_lock_sent != Some(locked)).then(|| {
            (
                locked,
                format!(
                    "if (window.__audioLibrarySetLocked) window.__audioLibrarySetLocked({locked});"
                ),
            )
        })
    }
}
