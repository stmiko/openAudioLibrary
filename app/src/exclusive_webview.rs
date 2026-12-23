#![allow(unsafe_code, reason = "WebView2 environment and controller COM calls")]

use std::{
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

use crate::tr;
use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2EnvironmentCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Environment,
        ICoreWebView2EnvironmentOptions,
    },
};
use windows_webview::{
    core::{HSTRING, PCWSTR},
    Win32::Foundation::E_POINTER,
};

/// Web view environment of the web player.
pub type Environment = ICoreWebView2Environment;

/// Log line once the environment is requested.
pub const REQUESTED: &str = "Exclusive WebView2 environment requested";
/// Log line once the environment is ready.
pub const READY: &str = "Exclusive WebView2 environment ready; creating the controller";

/// `WebView2` environment, which is still being created. The profile opens exclusively; a
/// second environment on the same folder fails.
pub struct PendingEnvironment {
    receiver: mpsc::Receiver<(Duration, Result<ICoreWebView2Environment, String>)>,
}

const TIMEOUT: Duration = Duration::from_secs(10);

fn check_completion<T>(
    received: Result<(Duration, Result<T, String>), mpsc::TryRecvError>,
    elapsed: Duration,
) -> Result<Option<T>, String> {
    let timed_out = || {
        tr!(
            "WebView2-Umgebung antwortet nicht innerhalb der Frist",
            "WebView2 environment does not respond in time"
        )
        .to_owned()
    };
    match received {
        Ok((completed, _)) if completed >= TIMEOUT => Err(timed_out()),
        Ok((_, result)) => result.map(Some),
        Err(mpsc::TryRecvError::Empty) if elapsed >= TIMEOUT => Err(timed_out()),
        Err(mpsc::TryRecvError::Empty) => Ok(None),
        Err(mpsc::TryRecvError::Disconnected) => Err(tr!(
            "Rückruf für WebView2-Umgebung ausgefallen",
            "Callback for the WebView2 environment failed"
        )
        .into()),
    }
}

impl PendingEnvironment {
    /// Starts the generation for the profile folder `folder`. `repaint` wakes the surface as
    /// soon as the result is available; `started` is the reference for the deadline.
    pub fn start(folder: &Path, repaint: egui::Context, started: Instant) -> Result<Self, String> {
        let options = CoreWebView2EnvironmentOptions::default();
        // Wry 0.58.2 uses this autoplay argument by default; the other default arguments
        // disable browser features and are not copied.
        // SAFETY: The options object is new and used only on this thread.
        unsafe {
            options.set_exclusive_user_data_folder_access(true);
            options.set_additional_browser_arguments(
                "--autoplay-policy=no-user-gesture-required".to_owned(),
            );
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let folder = HSTRING::from(folder.as_os_str());
        let (sender, receiver) = mpsc::channel();
        let callback_options = options.clone();
        let callback_folder = folder.clone();
        let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, environment| {
                let _keep_alive = (callback_options, callback_folder);
                let result = result
                    .and_then(|()| {
                        environment.ok_or_else(|| windows_webview::core::Error::from(E_POINTER))
                    })
                    .map_err(|error| error.to_string());
                if sender.send((started.elapsed(), result)).is_err() {
                    crate::app_log::info(
                        crate::app_log::Area::Webplayer,
                        "WebView2 environment could not be delivered",
                    );
                }
                repaint.request_repaint();
                Ok(())
            },
        ));
        // SAFETY: The callback retains the path and options for asynchronous completion.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &handler)
        }
        .map_err(|error| error.to_string())?;
        Ok(Self { receiver })
    }

    /// `Ok(None)`, as long as nothing is available.
    ///
    /// # Errors
    ///
    /// The generation failed, or it took 10 seconds or more.
    pub fn poll(&self, elapsed: Duration) -> Result<Option<ICoreWebView2Environment>, String> {
        check_completion(self.receiver.try_recv(), elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_deadline_uses_completion_time() {
        let before = TIMEOUT.checked_sub(Duration::from_millis(1)).unwrap();
        let after = TIMEOUT + Duration::from_millis(1);
        assert_eq!(
            check_completion::<()>(Err(mpsc::TryRecvError::Empty), before),
            Ok(None)
        );
        assert!(check_completion::<()>(Err(mpsc::TryRecvError::Empty), TIMEOUT).is_err());
        assert_eq!(check_completion(Ok((before, Ok(42))), after), Ok(Some(42)));
        assert!(check_completion(Ok((TIMEOUT, Ok(42))), after).is_err());
        assert_eq!(
            check_completion::<()>(Ok((before, Err("environment failed".into()))), before),
            Err("environment failed".into())
        );
        assert!(
            check_completion::<()>(Err(mpsc::TryRecvError::Disconnected), before)
                .unwrap_err()
                .contains("Callback")
        );
    }
}
