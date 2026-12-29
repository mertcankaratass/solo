#![deny(clippy::all)]

mod alerts;
mod application;
mod automation;
mod application_commands;
mod custom_elements;
mod credentials;
mod desktop;
mod diff;
mod drag;
mod dock;
mod element_tree;
mod file_dialogs;
mod font_family;
#[cfg(target_os = "macos")]
mod context_menu;
#[cfg(all(not(target_os = "macos"), ui_thread))]
mod context_menu_gpui;
#[cfg(target_os = "macos")]
mod macos_shutdown;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "freebsd", target_os = "windows"))]
mod menu_bar;
mod markdown;
mod motion;
mod native_view;
mod notifications;
mod open_urls;
#[cfg(ui_thread)]
mod prompt;
mod renderer;
mod retained_tree;
mod screens;
mod spelling;
mod style;
mod system_appearance;
mod syntax;
mod text;
mod theme;

#[cfg(all(feature = "test-support", any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod test_renderer;

pub use credentials::*;
pub use element_tree::*;
pub use renderer::*;
pub use style::*;

/// The operating system whose keyboard conventions Solo follows.
///
/// GPUI reads this from the running platform (`App::platform_info`), but
/// Solo parses shortcuts and automation keystrokes where no `App` is at hand,
/// so it uses the build target, as GPUI itself did before it took a `cx`.
pub(crate) const HOST_OS: gpui::OperatingSystem = if cfg!(target_os = "macos") {
    gpui::OperatingSystem::Mac
} else if cfg!(target_os = "windows") {
    gpui::OperatingSystem::Windows
} else if cfg!(target_os = "freebsd") {
    gpui::OperatingSystem::FreeBsd
} else {
    gpui::OperatingSystem::Linux
};

/// Whether GPUI's `secondary` modifier is held: Command on macOS, Control
/// elsewhere. Same as `Modifiers::secondary(cx)`, without needing an `App`.
pub(crate) fn secondary_held(modifiers: gpui::Modifiers) -> bool {
    if HOST_OS == gpui::OperatingSystem::Mac {
        modifiers.platform
    } else {
        modifiers.control
    }
}
