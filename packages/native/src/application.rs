//! Application-level controls: hiding, thermal state, the keyboard layout,
//! the scroll-bar preference, restarting and the alert sound.
//!
//! Linux reports the keyboard layout and the scroll-bar preference, and can
//! restart a compiled app. Windows can hide the app's own windows and play the
//! alert sound. Hiding other apps, showing all apps, and thermal state are
//! macOS-only: GPUI either logs them as no-ops (Linux) or panics with
//! `unimplemented!()` (Windows), so Solo throws a clear error instead.
//!
//! Thermal-state and keyboard-layout changes reach JS as element-0
//! `thermalStateChange` and `keyboardLayoutChange` events. Their observers are
//! installed once in `run_main_loop`, so a `solo dev` reload keeps them and
//! the new app receives them through the current event callback.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use napi::{Error, Result};
use napi_derive::napi;

/// The keyboard layout (input source) currently selected.
#[derive(Debug, Clone, PartialEq)]
#[napi(object)]
pub struct KeyboardLayout {
    /// Unique identifier, such as `com.apple.keylayout.US`.
    pub id: String,
    /// Name to show, such as `U.S.`.
    pub name: String,
}

fn thermal_state_name(state: gpui::ThermalState) -> &'static str {
    match state {
        gpui::ThermalState::Nominal => "nominal",
        gpui::ThermalState::Fair => "fair",
        gpui::ThermalState::Serious => "serious",
        gpui::ThermalState::Critical => "critical",
    }
}

fn keyboard_layout(cx: &gpui::App) -> KeyboardLayout {
    let layout = cx.keyboard_layout();
    KeyboardLayout {
        id: layout.id().to_string(),
        name: layout.name().to_string(),
    }
}

/// Element-0 event: the thermal state changed; `value` is the new state.
#[cfg(target_os = "macos")]
const THERMAL_STATE_CHANGE_EVENT: &str = "thermalStateChange";
/// Element-0 event: the keyboard layout changed; `value` is its JSON.
const KEYBOARD_LAYOUT_CHANGE_EVENT: &str = "keyboardLayoutChange";

/// Report thermal-state and keyboard-layout changes to the current app
/// renderer for the life of the process. Thermal state never changes on
/// Linux, so only the keyboard layout is observed there.
#[cfg(any(target_os = "macos", ui_thread))]
pub(crate) fn observe(cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    cx.on_thermal_state_change(|cx| {
        let state = thermal_state_name(cx.thermal_state());
        crate::renderer::emit_event_full(
            &crate::renderer::app_event_callback(),
            0,
            THERMAL_STATE_CHANGE_EVENT,
            |payload| payload.value = Some(state.to_string()),
        );
    })
    .detach();
    cx.on_keyboard_layout_change(|cx| {
        let KeyboardLayout { id, name } = keyboard_layout(cx);
        let value = serde_json::json!({ "id": id, "name": name }).to_string();
        crate::renderer::emit_event_full(
            &crate::renderer::app_event_callback(),
            0,
            KEYBOARD_LAYOUT_CHANGE_EVENT,
            |payload| payload.value = Some(value),
        );
    })
    .detach();
}

/// Run `f` with the running app: the live app's main thread, or the
/// `TestSoloRenderer` app on this thread.
#[cfg(target_os = "macos")]
pub(crate) fn with_app<R: Send + 'static>(
    action: &str,
    f: impl FnOnce(&mut gpui::App) -> R + Send + 'static,
) -> Result<R> {
    if crate::renderer::worker_main::must_forward() {
        return crate::renderer::on_main(move || crate::renderer::app_update(f));
    }
    #[cfg(feature = "test-support")]
    if let Some(result) = crate::test_renderer::with_app(f) {
        return Ok(result);
    }
    Err(Error::from_reason(format!("{action} needs a running Solo app")))
}

#[cfg(ui_thread)]
fn with_app<R: Send + 'static>(
    action: &'static str,
    f: impl FnOnce(&mut gpui::App) -> R + Send + 'static,
) -> Result<R> {
    // Native Solid tests run the same app helpers against
    // `TestSoloRenderer`'s GPUI app on this thread, not the UI thread.
    #[cfg(all(feature = "test-support", any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    if crate::test_renderer::has_app() {
        return crate::test_renderer::with_app(f)
            .ok_or_else(|| Error::from_reason(format!("{action} needs a running Solo app")));
    }
    crate::renderer::with_ui_app(action, f)
}

#[cfg(not(any(target_os = "macos", ui_thread)))]
fn with_app<R>(action: &str, _f: impl FnOnce(&mut gpui::App) -> R) -> Result<R> {
    Err(Error::from_reason(format!(
        "{action} is not supported on this operating system"
    )))
}

// GPUI's Linux backend only logs `hide`, `hide_other_apps` and
// `unhide_other_apps`, and its Windows backend panics with `unimplemented!()`
// on `hide_other_apps` and `unhide_other_apps`. Throw instead of reporting
// success for a no-op or panicking.
fn unsupported_on_this_os(action: &str) -> Error {
    Error::from_reason(format!("{action} is supported only on macOS"))
}

/// Hide the application: `NSApplication.hide` on macOS, or hiding every open
/// Solo window (`SW_HIDE`) on Windows (restored when the app is shown again).
#[napi]
pub fn hide_application() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        with_app("hideApplication", |cx| cx.hide())
    }
    #[cfg(all(target_os = "windows", ui_thread))]
    {
        crate::renderer::hide_windows_on_ui()
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "windows", ui_thread))))]
    {
        Err(unsupported_on_this_os("hideApplication"))
    }
}

/// Hide every other application, as Hide Others does (macOS).
#[napi]
pub fn hide_other_applications() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        with_app("hideOtherApplications", |cx| cx.hide_other_apps())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(unsupported_on_this_os("hideOtherApplications"))
    }
}

/// Show the applications hidden by Hide Others, as Show All does (macOS).
#[napi]
pub fn show_all_applications() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        with_app("showAllApplications", |cx| cx.unhide_other_apps())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(unsupported_on_this_os("showAllApplications"))
    }
}

#[cfg(target_os = "windows")]
fn play_windows_beep() {
    // `MessageBeep` does not require an open window, so Windows matches macOS:
    // it plays the default alert sound whenever the app is running. Ignore
    // failures on headless hosts without an audio service, matching GPUI's
    // `play_system_bell`.
    let _ = unsafe {
        windows::Win32::System::Diagnostics::Debug::MessageBeep(
            windows::Win32::UI::WindowsAndMessaging::MB_OK,
        )
    };
}

/// Play the system alert sound: `NSBeep` on macOS, `MessageBeep(MB_OK)` on
/// Windows, and the X11 or Wayland bell of an open window on Linux.
#[napi]
pub fn beep() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        with_app("beep", |_cx| objc2_app_kit::NSBeep())
    }
    #[cfg(target_os = "windows")]
    {
        with_app("beep", |_cx| play_windows_beep())
    }
    #[cfg(all(ui_thread, not(target_os = "windows")))]
    {
        // The Linux bell belongs to a window's X11 connection or Wayland
        // surface, so it needs one; prefer the window the user is in.
        let rang = with_app("beep", |cx| {
            let Some(window) = cx.active_window().or_else(|| cx.windows().into_iter().next())
            else {
                return false;
            };
            window
                .update(cx, |_view, window, _cx| window.play_system_bell())
                .is_ok()
        })?;
        if rang {
            Ok(())
        } else {
            Err(Error::from_reason("beep needs an open window on Linux"))
        }
    }
    #[cfg(not(any(target_os = "macos", ui_thread)))]
    {
        Err(unsupported_on_this_os("beep"))
    }
}

/// `"nominal"`, `"fair"`, `"serious"` or `"critical"` (macOS).
#[napi]
pub fn get_thermal_state() -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        with_app("getThermalState", |cx| {
            thermal_state_name(cx.thermal_state()).to_string()
        })
    }
    // GPUI always reports `Nominal` on Linux and Windows, and Windows exposes
    // no public user-mode API that maps honestly onto the four thermal levels.
    // Report an error rather than returning a constant reading.
    #[cfg(not(target_os = "macos"))]
    {
        Err(Error::from_reason(
            "Thermal state is reported only on macOS",
        ))
    }
}

/// The keyboard layout currently selected.
#[napi]
pub fn get_keyboard_layout() -> Result<KeyboardLayout> {
    with_app("getKeyboardLayout", |cx| keyboard_layout(cx))
}

/// Whether the system shows scroll bars only while scrolling.
#[napi]
pub fn should_auto_hide_scrollbars() -> Result<bool> {
    with_app("shouldAutoHideScrollbars", |cx| cx.should_auto_hide_scrollbars())
}

/// Whether `path` is a compiled Solo app rather than the `bun` or `node`
/// runtime executing a script.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn is_compiled_app(path: &std::path::Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| !matches!(stem, "bun" | "node" | "nodejs"))
}

/// Quit, then open the app bundle again once this process has exited
/// (macOS). Only a packaged `.app` can restart: run any other way, the
/// executable is `bun` itself, which would reopen without the app.
#[napi]
pub fn restart_application() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        if !crate::renderer::worker_main::must_forward() {
            return Err(Error::from_reason("restartApplication needs a running Solo app"));
        }
        crate::renderer::on_main(|| {
            crate::renderer::app_update(|cx| {
                let bundle = cx.app_path().ok().filter(|path| {
                    path.extension().is_some_and(|extension| extension == "app")
                });
                if bundle.is_none() {
                    return Err(Error::from_reason(
                        "restartApplication works only in a packaged .app bundle",
                    ));
                }
                cx.restart();
                Ok(())
            })?
        })
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        crate::renderer::with_ui_app("restartApplication", |cx| {
            let executable = std::env::current_exe().map_err(|error| {
                Error::from_reason(format!("Unable to determine the running executable: {error}"))
            })?;
            if !is_compiled_app(&executable) {
                return Err(Error::from_reason(
                    "restartApplication works only in a compiled app binary, not under bun or node",
                ));
            }
            cx.restart();
            Ok(())
        })?
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    {
        Err(Error::from_reason(
            "Restarting is not supported on this operating system",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_every_thermal_state() {
        assert_eq!(thermal_state_name(gpui::ThermalState::Nominal), "nominal");
        assert_eq!(thermal_state_name(gpui::ThermalState::Fair), "fair");
        assert_eq!(thermal_state_name(gpui::ThermalState::Serious), "serious");
        assert_eq!(thermal_state_name(gpui::ThermalState::Critical), "critical");
    }

    /// `restartApplication` re-executes the running binary. Under a JS runtime
    /// that would reopen `bun`, not the app, so only compiled apps qualify.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn only_compiled_apps_can_restart() {
        use std::path::Path;
        assert!(!is_compiled_app(Path::new("/home/me/.bun/bin/bun")));
        assert!(!is_compiled_app(Path::new("/usr/bin/node")));
        assert!(is_compiled_app(Path::new("/opt/solo/SoloTasks")));
    }

    /// `MessageBeep(MB_OK)` does not require an open window on Windows.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_beep_works_without_a_window() {
        play_windows_beep();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_hide_application_uses_ui_thread_while_other_app_calls_error() {
        let hide_err = hide_application().unwrap_err();
        assert!(
            !hide_err.reason.contains("only on macOS"),
            "hideApplication should be implemented on Windows, got: {}",
            hide_err.reason
        );

        let others_err = hide_other_applications().unwrap_err();
        assert!(others_err.reason.contains("only on macOS"), "{}", others_err.reason);

        let show_all_err = show_all_applications().unwrap_err();
        assert!(show_all_err.reason.contains("only on macOS"), "{}", show_all_err.reason);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_thermal_state_reports_unsupported() {
        let err = get_thermal_state().unwrap_err();
        assert!(
            err.reason.contains("only on macOS"),
            "unexpected thermal state error: {}",
            err.reason
        );
    }
}
