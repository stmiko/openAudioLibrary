//! Web view environment of the macOS build. `WKWebView` has no environment object like
//! `WebView2`: `wry` uses `WKWebsiteDataStore::defaultDataStore` when no data store
//! identifier is given (wry 0.58.2, `wkwebview/mod.rs`), which keeps the sign-in between
//! starts. Only one instance uses it at a time because the app holds the recording profile
//! lock (`recording_profile.rs`) and the single instance lock.

#![forbid(unsafe_code)]

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;

/// Log line once the environment is requested.
pub const REQUESTED: &str = "WebKit web view uses the default data store; nothing to prepare";
/// Log line once the environment is ready.
pub const READY: &str = "WebKit web view environment ready; creating the web view";

/// Marker for the ready environment; there is nothing to hold.
#[derive(Clone, Debug)]
pub struct Environment;

/// Environment that is ready at once.
#[derive(Debug)]
pub struct PendingEnvironment;

impl PendingEnvironment {
    /// Nothing has to be created.
    ///
    /// # Errors
    ///
    /// None; the signature matches the Windows build.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Same signature as the Windows build"
    )]
    pub fn start(
        _folder: &Path,
        _repaint: egui::Context,
        _started: Instant,
    ) -> Result<Self, String> {
        Ok(Self)
    }

    /// Always ready.
    ///
    /// # Errors
    ///
    /// None; the signature matches the Windows build.
    #[expect(
        clippy::unnecessary_wraps,
        clippy::unused_self,
        reason = "Same signature as the Windows build"
    )]
    pub fn poll(&self, _elapsed: Duration) -> Result<Option<Environment>, String> {
        Ok(Some(Environment))
    }
}
