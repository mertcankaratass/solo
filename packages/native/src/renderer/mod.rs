//! SoloRenderer — napi-rs binding exposed to Node.js.
//!
//! Mutation-based API: Solid's universal renderer sends individual mutations
//! (createElement, appendChild, setStyle, etc.) instead of a full JSON tree.
//! Rust maintains a RetainedTree and rebuilds GPUI elements from it each frame.
//!
//! Lifecycle:
//!   const renderer = new SoloRenderer(eventCallback)
//!   renderer.init({ title: 'My App', width: 800, height: 600 })
//!   renderer.createElement(1, "div")     // mutations from Solid renderer
//!   renderer.appendChild(0, 1)
//!   renderer.commitMutations()           // signal batch complete
//!
//! On macOS the renderer runs in a Worker while the main thread runs GPUI's
//! loop (`runMainLoop`); see the worker-mode section below.
#[cfg(ui_thread)]
use futures::{channel::mpsc, StreamExt as _};
use gpui::AppContext as _;
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi_derive::napi;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
#[cfg(ui_thread)]
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
#[cfg(ui_thread)]
use std::time::Duration;

use crate::custom_elements::{CustomElementRegistry, CustomRenderContext};
use crate::element_tree::EventPayload;
use crate::retained_tree::{DirtyWindows, RetainedTree};
use crate::style::StyleDesc;
use crate::text::{selectable_text, selection_frame_reset, selection_key, SharedSelection};
use crate::theme::Theme;

mod batch;
mod build;
#[cfg(ui_thread)]
mod tabs;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod decorations;
mod styles;
mod view;
mod placement;
pub(crate) mod pointer;
mod virtual_list;

pub(crate) use batch::*;
pub(crate) use build::*;
pub use placement::WindowPlacement;
use placement::*;
pub(crate) use styles::*;
pub(crate) use view::*;
use virtual_list::*;

gpui::actions!(solo_focus, [FocusNext, FocusPrevious]);

pub(crate) fn init_key_bindings(cx: &mut gpui::App) {
    cx.bind_keys([
        gpui::KeyBinding::new("tab", FocusNext, None),
        gpui::KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);
}

/// Abstracted event callback — both production and test renderers use this.
/// Production: wraps ThreadsafeFunction (async, queued on Node.js event loop).
/// Tests: wraps Arc<Mutex<Vec<EventPayload>>> (synchronous collection).
pub(crate) type EventCallback = Arc<dyn Fn(EventPayload) + Send + Sync>;

/// Validate and convert a JS number (f64) to a u64 element ID.
/// JS numbers are f64 — lossless for integers up to 2^53.
pub(crate) fn to_element_id(id: f64) -> Result<u64> {
    if !id.is_finite() || id < 0.0 || id.fract() != 0.0 || id > 9_007_199_254_740_991.0 {
        return Err(Error::from_reason(format!("Invalid element id: {}", id)));
    }
    Ok(id as u64)
}

static CURRENT_APP_ID: parking_lot::RwLock<Option<String>> = parking_lot::RwLock::new(None);

pub fn set_current_app_id(app_id: &str) {
    *CURRENT_APP_ID.write() = Some(app_id.to_string());
}

pub fn current_app_id() -> String {
    CURRENT_APP_ID.read().clone().unwrap_or_else(|| "dev.solo.app".to_string())
}

#[cfg(test)]
mod system_appearance_tests {
    use super::*;

    #[gpui::test]
    fn registers_replaces_and_disposes_system_appearance(cx: &mut gpui::TestAppContext) {
        let handle = cx.add_window(|_, _| {
            SoloView::new(
                Arc::new(Mutex::new(RetainedTree::new())),
                None,
                "Appearance test".into(),
                SharedSelection::default(),
            )
        });
        handle
            .update(cx, |view, window, cx| {
                assert!(view.system_appearance_subscription.is_none());
                assert_eq!(
                    view.set_system_appearance_subscription(Some("first".into()), window, cx)
                        .unwrap(),
                    "light"
                );
                assert!(view.system_appearance_subscription.is_some());
                assert!(view
                    .set_system_appearance_subscription(Some(String::new()), window, cx)
                    .is_err());
                assert!(view.system_appearance_subscription.is_some());
                assert_eq!(
                    view.set_system_appearance_subscription(Some("second".into()), window, cx)
                        .unwrap(),
                    "light"
                );
                assert!(view.system_appearance_subscription.is_some());
                assert_eq!(
                    view.set_system_appearance_subscription(None, window, cx)
                        .unwrap(),
                    "light"
                );
                assert!(view.system_appearance_subscription.is_none());
            })
            .unwrap();
    }
}

#[cfg(test)]
mod application_lifecycle_tests {
    use super::*;

    #[test]
    fn document_paths_must_be_absolute() {
        let abs = std::env::temp_dir().join("notes.txt");
        assert_eq!(document_path(None).unwrap(), None);
        assert_eq!(
            document_path(Some(abs.to_string_lossy().into_owned())).unwrap(),
            Some(abs)
        );
        let error = document_path(Some("notes.txt".into())).unwrap_err();
        assert!(error.reason.contains("absolute"), "{}", error.reason);
        assert!(document_path(Some(String::new())).is_err());
    }

    #[test]
    fn menu_bar_apps_require_explicit_quit() {
        let ordinary = WindowOptions::default();
        assert_eq!(quit_mode_for_options(&ordinary), gpui::QuitMode::LastWindowClosed);

        let background = WindowOptions {
            menu_bar: Some(MenuBarOptions {
                icon_path: "/tmp/solo-menu-icon.png".into(),
                tooltip: Some("Solo".into()),
            }),
            ..WindowOptions::default()
        };
        assert_eq!(quit_mode_for_options(&background), gpui::QuitMode::Explicit);
    }

    #[cfg(ui_thread)]
    #[test]
    fn appearance_changes_update_the_value_read_while_the_window_is_closed() {
        UI_APPLICATION.with(|state| {
            *state.borrow_mut() = Some(UiApplication {
                options: WindowOptions::default(),
                tree: Arc::new(Mutex::new(RetainedTree::new())),
                callback: None,
                selection: SharedSelection::default(),
                appearance_token: None,
                last_appearance: "light".to_string(),
            })
        });
        record_system_appearance("dark");
        let saved = UI_APPLICATION.with(|state| state.borrow_mut().take().unwrap().last_appearance);
        assert_eq!(saved, "dark");
    }

    #[test]
    fn menu_bar_icon_path_must_be_absolute() {
        let relative = MenuBarOptions {
            icon_path: "assets/icon.png".into(),
            tooltip: None,
        };
        assert!(validate_menu_bar_options(&relative)
            .unwrap_err()
            .to_string()
            .contains("absolute"));

        let absolute = MenuBarOptions {
            icon_path: "/Applications/Newsprint.app/Contents/Resources/menu.png".into(),
            tooltip: None,
        };
        validate_menu_bar_options(&absolute).unwrap();
    }

    #[test]
    fn window_options_reach_gpui() {
        let defaults = to_gpui_window_options(&WindowOptions::default(), gpui::Bounds::default(), None);
        assert!(defaults.focus && defaults.show && defaults.is_movable && defaults.is_minimizable);
        assert_eq!(defaults.kind, gpui::WindowKind::Normal);
        assert_eq!(defaults.tabbing_identifier, None);
        assert_eq!(defaults.app_id, None);
        assert!(!defaults.use_display_p3);
        assert!(!defaults.app_owns_titlebar_drag);

        let options = WindowOptions {
            app_id: Some("dev.solo.tasks".into()),
            focus: Some(false),
            show: Some(false),
            kind: Some("floating".into()),
            movable: Some(false),
            minimizable: Some(false),
            tabbing_identifier: Some("documents".into()),
            use_display_p3: Some(true),
            app_owns_titlebar_drag: Some(true),
            ..WindowOptions::default()
        };
        let gpui_options = to_gpui_window_options(&options, gpui::Bounds::default(), None);
        assert_eq!(gpui_options.app_id.as_deref(), Some("dev.solo.tasks"));
        assert!(gpui_options.app_owns_titlebar_drag);
        assert!(!gpui_options.focus && !gpui_options.show);
        assert_eq!(gpui_options.kind, gpui::WindowKind::Floating);
        assert!(!gpui_options.is_movable && !gpui_options.is_minimizable);
        assert_eq!(gpui_options.tabbing_identifier.as_deref(), Some("documents"));
        assert!(gpui_options.use_display_p3);
        assert_eq!(defaults.display_id, None);
        let display = Some(gpui::DisplayId::new(7));
        assert_eq!(
            to_gpui_window_options(&options, gpui::Bounds::default(), display).display_id,
            display
        );

        let popup = WindowOptions { kind: Some("popup".into()), ..WindowOptions::default() };
        assert_eq!(
            to_gpui_window_options(&popup, gpui::Bounds::default(), None).kind,
            gpui::WindowKind::PopUp
        );
    }

    #[test]
    fn window_kind_must_be_known() {
        for kind in ["normal", "popup", "floating"] {
            let options = WindowOptions { kind: Some(kind.into()), ..WindowOptions::default() };
            validate_window_options(&options).unwrap();
        }
        let options = WindowOptions { kind: Some("modal".into()), ..WindowOptions::default() };
        assert!(validate_window_options(&options)
            .unwrap_err()
            .to_string()
            .contains("kind"));
    }

    #[test]
    fn only_focused_visible_windows_activate_the_app_on_open() {
        assert!(activates_on_open(&WindowOptions::default()));
        for options in [
            WindowOptions { focus: Some(false), ..WindowOptions::default() },
            WindowOptions { show: Some(false), ..WindowOptions::default() },
        ] {
            assert!(!activates_on_open(&options));
        }
    }

    #[test]
    fn css_cursor_names_map_to_gpui_cursors() {
        use gpui::CursorStyle::*;
        for (name, cursor) in [
            ("default", Arrow),
            ("pointer", PointingHand),
            ("text", IBeam),
            ("vertical-text", IBeamCursorForVerticalLayout),
            ("crosshair", Crosshair),
            ("grab", OpenHand),
            ("grabbing", ClosedHand),
            ("w-resize", ResizeLeft),
            ("e-resize", ResizeRight),
            ("ew-resize", ResizeLeftRight),
            ("n-resize", ResizeUp),
            ("s-resize", ResizeDown),
            ("ns-resize", ResizeUpDown),
            // By the native cursor GPUI draws; its doc comments swap these two.
            ("nwse-resize", ResizeUpLeftDownRight),
            ("nesw-resize", ResizeUpRightDownLeft),
            ("col-resize", ResizeColumn),
            ("row-resize", ResizeRow),
            ("not-allowed", OperationNotAllowed),
            ("alias", DragLink),
            ("copy", DragCopy),
            ("context-menu", ContextualMenu),
        ] {
            assert_eq!(css_cursor_style(name), Some(cursor), "{name}");
        }
        assert_eq!(css_cursor_style("wait"), None);
    }

    #[test]
    fn window_zoom_only_toggles_when_the_requested_state_changes() {
        assert!(should_toggle_window_zoom(false, true));
        assert!(should_toggle_window_zoom(true, false));
        assert!(!should_toggle_window_zoom(true, true));
        assert!(!should_toggle_window_zoom(false, false));
    }

    #[cfg(all(target_os = "windows", ui_thread))]
    #[test]
    fn ensure_win32_hwnd_visible_unhides_hidden_windows_and_ignores_visible_or_invalid_ones() {
        use windows::core::w;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IsWindowVisible, ShowWindow, SW_HIDE,
            WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        };

        assert!(!ensure_win32_hwnd_visible(HWND(std::ptr::null_mut()), true));

        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("SoloVisibilityUnitTest"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                160,
                120,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW should create a hidden test window")
        };

        unsafe {
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert!(ensure_win32_hwnd_visible(hwnd, false));
            assert!(IsWindowVisible(hwnd).as_bool());
            assert!(!ensure_win32_hwnd_visible(hwnd, true));

            let _ = ShowWindow(hwnd, SW_HIDE);
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert!(ensure_win32_hwnd_visible(hwnd, true));
            assert!(IsWindowVisible(hwnd).as_bool());

            let _ = DestroyWindow(hwnd);
            assert!(!ensure_win32_hwnd_visible(hwnd, true));
        }
    }

    #[cfg(all(target_os = "windows", ui_thread))]
    #[test]
    fn hide_win32_hwnd_hides_visible_windows_and_ignores_hidden_or_invalid_ones() {
        use windows::core::w;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IsWindowVisible, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        };

        assert!(!hide_win32_hwnd(HWND(std::ptr::null_mut())));

        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("SoloHideUnitTest"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                160,
                120,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW should create a hidden test window")
        };

        unsafe {
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert!(!hide_win32_hwnd(hwnd));

            assert!(ensure_win32_hwnd_visible(hwnd, false));
            assert!(IsWindowVisible(hwnd).as_bool());

            assert!(hide_win32_hwnd(hwnd));
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert!(!hide_win32_hwnd(hwnd));

            // Restoring a maximized peer window without activation (`SW_SHOWNA`)
            // must preserve its maximized state instead of un-maximizing it.
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE,
            );
            assert!(windows::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd).as_bool());
            assert!(hide_win32_hwnd(hwnd));
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert!(ensure_win32_hwnd_visible(hwnd, false));
            assert!(IsWindowVisible(hwnd).as_bool());
            assert!(windows::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd).as_bool());

            let _ = DestroyWindow(hwnd);
            assert!(!hide_win32_hwnd(hwnd));
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone)]
struct MacWindowConfig {
    options: WindowOptions,
    tree: Arc<Mutex<RetainedTree>>,
    callback: Option<EventCallback>,
    selection: SharedSelection,
}

#[cfg(target_os = "macos")]
struct MacApplicationState {
    window: MacWindowConfig,
    menu_bar: Option<crate::menu_bar::MenuBar>,
    subscriptions: Vec<gpui::Subscription>,
    appearance_token: Option<String>,
    last_appearance: String,
    window_closed: bool,
}

thread_local! {
    /// The main window: the one `init` opens, painting `tree.root_id`.
    #[cfg(target_os = "macos")]
    static GPUI_WINDOW: RefCell<Option<gpui::WindowHandle<SoloView>>> = const { RefCell::new(None) };
    /// Windows opened with `openWindow`, keyed by root element, in opening order.
    #[cfg(target_os = "macos")]
    static SECONDARY_WINDOWS: RefCell<Vec<(u64, gpui::WindowHandle<SoloView>)>> = const { RefCell::new(Vec::new()) };
    #[cfg(target_os = "macos")]
    static MAC_APPLICATION: RefCell<Option<MacApplicationState>> = const { RefCell::new(None) };
    /// The status item a `menuBar` application installed. Linux hosts it in a
    /// status-notifier plugin rather than the window manager's menu bar;
    /// Windows hosts it in the Taskbar Notification Area (System Tray).
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
    static MENU_BAR: RefCell<Option<crate::menu_bar::MenuBar>> = const { RefCell::new(None) };
}

/// Drop everything a closed window registered for the napi side.
#[cfg(any(target_os = "macos", ui_thread))]
pub(crate) fn forget_window_state(window: gpui::WindowId) {
    crate::text::forget_window(window);
    crate::automation::forget_window(window);
}

/// Which window a call acts on.
#[derive(Clone, Copy, Debug)]
pub(crate) enum WindowTarget {
    Main,
    /// A window opened with `openWindow`, by its root element.
    Root(u64),
}

impl WindowTarget {
    /// An explicit `windowId` argument: none means the main window.
    pub(crate) fn from_arg(window_id: Option<f64>) -> Result<Self> {
        window_id
            .map(|id| to_element_id(id).map(Self::Root))
            .transpose()
            .map(|target| target.unwrap_or(Self::Main))
    }

    #[cfg(target_os = "macos")]
    fn handle(self) -> Result<gpui::WindowHandle<SoloView>> {
        match self {
            Self::Main => GPUI_WINDOW
                .with(|window| *window.borrow())
                .ok_or_else(|| Error::from_reason("GPUI window is not initialized")),
            Self::Root(root) => SECONDARY_WINDOWS
                .with(|windows| {
                    windows
                        .borrow()
                        .iter()
                        .find(|(id, _)| *id == root)
                        .map(|(_, window)| *window)
                })
                .ok_or_else(|| Error::from_reason(format!("Window {root} is not open"))),
        }
    }
}

/// Every open window, main first.
#[cfg(target_os = "macos")]
fn all_window_handles() -> Vec<gpui::WindowHandle<SoloView>> {
    GPUI_WINDOW
        .with(|window| *window.borrow())
        .into_iter()
        .chain(SECONDARY_WINDOWS.with(|windows| {
            windows.borrow().iter().map(|(_, window)| *window).collect::<Vec<_>>()
        }))
        .collect()
}

// ── Windows on the `solo-ui` thread ─────────────────────────────────
// GPUI runs on its own thread there, so the registry lives on that thread
// and JS calls carry a `WindowTarget` that the thread resolves. The tree's
// `window_roots` already tell the JS side which window paints an element.

/// One window opened with `openWindow`.
#[cfg(ui_thread)]
struct SecondaryWindow {
    /// Its root element, which is also its window id.
    root: u64,
    /// The native window painting it. Several roots share one: Linux has no
    /// native tabs, so windows with the same `tabbingIdentifier` join the first
    /// one and become tabs of it.
    window: gpui::WindowHandle<SoloView>,
    /// `tabbingIdentifier`, when the app set one. Windows with the same value
    /// join, exactly as AppKit merges them on macOS.
    identifier: Option<String>,
}

/// The windows the `solo-ui` thread has open.
#[cfg(ui_thread)]
#[derive(Default)]
struct UiWindows {
    /// The window `init` opened, painting `tree.root_id`.
    main: Option<gpui::WindowHandle<SoloView>>,
    /// Windows opened with `openWindow`, by root element, in opening order.
    /// Several entries may share one native window (tabs).
    secondary: Vec<SecondaryWindow>,
}

#[cfg(ui_thread)]
impl UiWindows {
    fn handle(&self, target: WindowTarget) -> Result<gpui::WindowHandle<SoloView>> {
        match target {
            WindowTarget::Main => self
                .main
                .ok_or_else(|| Error::from_reason("GPUI window is not initialized")),
            WindowTarget::Root(root) => self
                .secondary
                .iter()
                .find(|entry| entry.root == root)
                .map(|entry| entry.window)
                .ok_or_else(|| Error::from_reason(format!("Window {root} is not open"))),
        }
    }

    fn all(&self) -> Vec<gpui::WindowHandle<SoloView>> {
        self.main
            .into_iter()
            .chain(self.secondary.iter().map(|entry| entry.window))
            .collect::<WindowHandles>()
            .into_iter()
            .collect()
    }

    /// The native window that hosts tabs with `identifier`, if one is open.
    fn tab_host(&self, identifier: &str) -> Option<gpui::WindowHandle<SoloView>> {
        self.secondary
            .iter()
            .find(|entry| entry.identifier.as_deref() == Some(identifier))
            .map(|entry| entry.window)
    }

    /// Add a window that joined an existing native window as a tab.
    fn push_tab(&mut self, root: u64, window: gpui::WindowHandle<SoloView>, identifier: String) {
        self.secondary.push(SecondaryWindow {
            root,
            window,
            identifier: Some(identifier),
        });
    }

    /// Drop the entry for a root whose tab closed, leaving its host window.
    fn forget_root(&mut self, root: u64) {
        self.secondary.retain(|entry| entry.root != root);
    }

    /// The tabbing identifier of the window addressed by `target`, "" when it
    /// has none. Linux reports an empty string where AppKit reports its default.
    fn identifier(&self, target: WindowTarget) -> String {
        match target {
            WindowTarget::Main => String::new(),
            WindowTarget::Root(root) => self
                .secondary
                .iter()
                .find(|entry| entry.root == root)
                .and_then(|entry| entry.identifier.clone())
                .unwrap_or_default(),
        }
    }

    /// Set the identifier of the native window hosting `target`, which decides
    /// which windows join it later. AppKit moves the window between tab groups;
    /// Linux keeps the tabs it already has (see docs/multiple-windows.md).
    fn set_identifier(&mut self, target: WindowTarget, identifier: Option<String>) {
        let window = match target {
            WindowTarget::Main => self.main,
            WindowTarget::Root(root) => self
                .secondary
                .iter()
                .find(|entry| entry.root == root)
                .map(|entry| entry.window),
        };
        let Some(window) = window else { return };
        for entry in self
            .secondary
            .iter_mut()
            .filter(|entry| entry.window == window)
        {
            entry.identifier = identifier.clone();
        }
    }

    /// The windows a mutation batch dirtied. A window that has closed is
    /// skipped: its tree still receives mutations while the app drains.
    fn matching(&self, dirty: &DirtyWindows) -> Vec<gpui::WindowHandle<SoloView>> {
        self.main
            .filter(|_| dirty.main)
            .into_iter()
            .chain(
                dirty
                    .roots
                    .iter()
                    .filter_map(|root| self.handle(WindowTarget::Root(*root)).ok()),
            )
            .collect::<WindowHandles>()
            .into_iter()
            .collect()
    }

    /// Take a closed native window out of the registry.
    fn closed(&mut self, window_id: gpui::WindowId) -> ClosedWindow {
        let window_id_of = |window: gpui::WindowHandle<SoloView>| {
            gpui::AnyWindowHandle::from(window).window_id()
        };
        if self.main.is_some_and(|window| window_id_of(window) == window_id) {
            self.main = None;
            return ClosedWindow::Main;
        }
        // Every tab of the native window closed with it.
        let before = self.secondary.len();
        let mut roots = Vec::new();
        self.secondary.retain(|entry| {
            if window_id_of(entry.window) == window_id {
                roots.push(entry.root);
                false
            } else {
                true
            }
        });
        if self.secondary.len() == before {
            return ClosedWindow::Unknown;
        }
        ClosedWindow::Secondary(roots)
    }
}

/// The windows a `windowClosed` callback describes: one per tab of the closed
/// native window.
#[cfg(ui_thread)]
enum ClosedWindow {
    Main,
    Secondary(Vec<u64>),
    Unknown,
}

/// Handles collected for one command, at most one per native window: several
/// tab roots share a window, and the command must reach it once.
#[cfg(ui_thread)]
#[derive(Default)]
struct WindowHandles(Vec<gpui::WindowHandle<SoloView>>);

#[cfg(ui_thread)]
impl FromIterator<gpui::WindowHandle<SoloView>> for WindowHandles {
    fn from_iter<I: IntoIterator<Item = gpui::WindowHandle<SoloView>>>(handles: I) -> Self {
        let mut unique = Self::default();
        for handle in handles {
            let id = gpui::AnyWindowHandle::from(handle).window_id();
            if !unique
                .0
                .iter()
                .any(|existing| gpui::AnyWindowHandle::from(*existing).window_id() == id)
            {
                unique.0.push(handle);
            }
        }
        unique
    }
}

#[cfg(ui_thread)]
impl IntoIterator for WindowHandles {
    type Item = gpui::WindowHandle<SoloView>;
    type IntoIter = std::vec::IntoIter<gpui::WindowHandle<SoloView>>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// What reopening the main window needs: `init` kept it for `showWindow`.
#[cfg(ui_thread)]
struct UiApplication {
    options: WindowOptions,
    tree: Arc<Mutex<RetainedTree>>,
    callback: Option<EventCallback>,
    selection: SharedSelection,
    appearance_token: Option<String>,
    last_appearance: String,
}

#[cfg(ui_thread)]
thread_local! {
    static UI_WINDOWS: RefCell<UiWindows> = const {
        RefCell::new(UiWindows {
            main: None,
            secondary: Vec::new(),
        })
    };
    static UI_APPLICATION: RefCell<Option<UiApplication>> = const { RefCell::new(None) };
}

// ── Worker mode (macOS) ─────────────────────────────────────────────
// GPUI/AppKit owns the process main thread through its ordinary blocking loop
// (`runMainLoop`), and the app's JS runs in a Worker. Worker-side renderer
// methods forward closures to the main thread, where the macOS thread-local
// code runs unchanged. The main thread never waits on the Worker; only the
// reverse, so a forwarded call cannot deadlock.
#[cfg(target_os = "macos")]
pub(crate) mod worker_main {
    use futures::channel::mpsc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{LazyLock, Mutex};

    static WORKER_MODE: AtomicBool = AtomicBool::new(false);
    /// Set by `solo dev`: a new app Worker may take over the running window.
    static APP_RELOAD: AtomicBool = AtomicBool::new(false);
    /// Windows to repaint once the queued invalidate task runs.
    pub(crate) static PENDING_INVALIDATE: Mutex<Option<crate::retained_tree::DirtyWindows>> =
        Mutex::new(None);
    pub(crate) type Task = Box<dyn FnOnce() + Send>;
    #[allow(clippy::type_complexity)]
    pub(crate) static TASKS: LazyLock<(
        mpsc::UnboundedSender<Task>,
        Mutex<Option<mpsc::UnboundedReceiver<Task>>>,
    )> = LazyLock::new(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    });

    pub(crate) fn enable() {
        WORKER_MODE.store(true, Ordering::SeqCst);
    }
    pub(crate) fn enable_reload() {
        APP_RELOAD.store(true, Ordering::SeqCst);
    }
    pub(crate) fn reload_enabled() -> bool {
        APP_RELOAD.load(Ordering::SeqCst)
    }
    pub(crate) fn enabled() -> bool {
        WORKER_MODE.load(Ordering::SeqCst)
    }
    pub(crate) fn is_main_thread() -> bool {
        // SAFETY: a plain query of the calling thread.
        unsafe { libc::pthread_main_np() == 1 }
    }
    /// True on the Worker side of worker mode: calls must hop to main.
    pub(crate) fn must_forward() -> bool {
        enabled() && !is_main_thread()
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    static MAIN_APP: RefCell<Option<gpui::AsyncApp>> = const { RefCell::new(None) };
    // Never dropped: worker mode ends with the process, not with the loop.
    static MAIN_SHUTDOWN: RefCell<Option<crate::macos_shutdown::ShutdownGuard>> = const { RefCell::new(None) };
}

/// Run `f` on the main thread and wait for its result (worker mode). `f` owns
/// everything it touches: after a timeout the Worker moves on while `f` may
/// still run later.
#[cfg(target_os = "macos")]
pub(crate) fn on_main<R: Send + 'static>(
    f: impl FnOnce() -> Result<R> + Send + 'static,
) -> Result<R> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<std::result::Result<R, String>>(1);
    worker_main::TASKS
        .0
        .unbounded_send(Box::new(move || {
            tx.send(f().map_err(|error| error.reason.clone())).ok();
        }))
        .map_err(|_| Error::from_reason("The main-thread GPUI loop is not running"))?;
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| Error::from_reason("Timed out waiting for the main-thread GPUI loop"))?
        .map_err(Error::from_reason)
}

/// Run `f` on the main thread without waiting (worker mode).
#[cfg(target_os = "macos")]
pub(crate) fn on_main_async(f: impl FnOnce() + Send + 'static) -> Result<()> {
    worker_main::TASKS
        .0
        .unbounded_send(Box::new(f))
        .map_err(|_| Error::from_reason("The main-thread GPUI loop is not running"))
}

/// `App` access on the main thread, inside the running main loop.
#[cfg(target_os = "macos")]
pub(crate) fn app_update<R>(f: impl FnOnce(&mut gpui::App) -> R) -> Result<R> {
    let app = MAIN_APP
        .with(|app| app.borrow().clone())
        .ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?;
    Ok(app.update(f))
}

/// The app renderer's event callback once `init` has run (main thread).
/// Element-0 application events go here.
#[cfg(target_os = "macos")]
pub(crate) fn app_event_callback() -> Option<EventCallback> {
    MAC_APPLICATION.with(|state| {
        state.borrow().as_ref().and_then(|state| state.window.callback.clone())
    })
}

/// The app renderer's event callback on the `solo-ui` thread, set by `init`.
#[cfg(ui_thread)]
pub(crate) fn app_event_callback() -> Option<EventCallback> {
    UI_EVENT_CALLBACK.lock().unwrap().clone()
}

/// Select worker mode for this process. The generated bootstrap calls this
/// before it starts the app Worker, so the Worker's calls always forward.
#[cfg(target_os = "macos")]
#[napi]
pub fn enable_worker_main_thread() {
    worker_main::enable();
}

/// Dev mode (`solo dev`): a later `init` from a new app Worker replaces the
/// running app's renderer in the same window instead of failing.
#[cfg(target_os = "macos")]
#[napi]
pub fn enable_app_reload() {
    worker_main::enable_reload();
}

/// Element-0 event asking JS to exit the process (from the Worker on macOS),
/// so its JS `exit` handlers run.
#[cfg(any(target_os = "macos", ui_thread))]
const APPLICATION_QUIT_REQUESTED_EVENT: &str = "applicationQuitRequested";

/// How long a quit waits for JS to exit before ending the process anyway.
#[cfg(any(target_os = "macos", ui_thread))]
const WORKER_QUIT_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Element-0 event for a user's request to quit, sent instead of quitting
/// while the app has a quit guard.
#[cfg(any(target_os = "macos", ui_thread))]
const QUIT_REQUESTED_EVENT: &str = "quitRequested";

/// Whether the app decides about quit requests; see `set_quit_guard`.
#[cfg(any(target_os = "macos", ui_thread))]
static QUIT_GUARDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hand a user's quit request to the app if it has a quit guard. False means
/// nobody was asked, so the caller quits. Never waits for JS.
#[cfg(any(target_os = "macos", ui_thread))]
pub(crate) fn ask_to_quit() -> bool {
    if !QUIT_GUARDED.load(std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    let callback = app_event_callback();
    if callback.is_none() {
        return false;
    }
    emit_event_full(&callback, 0, QUIT_REQUESTED_EVENT, |_| {});
    true
}

/// End the process from the main thread after the cleanup `on_app_quit` does.
#[cfg(target_os = "macos")]
fn exit_process(code: i32) -> ! {
    crate::context_menu::cancel_all();
    crate::native_view::with_registry(|registry| registry.destroy_all());
    std::process::exit(code)
}

/// Worker mode: end the process with `code`. The Worker calls this from its
/// `exit` handler, after its own JS `exit` handlers have run.
#[cfg(target_os = "macos")]
#[napi]
pub fn request_process_exit(code: i32) -> Result<()> {
    if !worker_main::enabled() {
        return Err(Error::from_reason("requestProcessExit needs worker mode"));
    }
    on_main_async(move || {
        exit_process(code);
    })
}

/// Worker mode: AppKit asked to quit. Ask the Worker to exit through its own
/// `exit` path, and exit anyway when it has not done so within the grace period.
#[cfg(target_os = "macos")]
pub(crate) fn request_worker_quit() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    if REQUESTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let callback = MAC_APPLICATION
        .with(|state| state.borrow().as_ref().and_then(|state| state.window.callback.clone()));
    if callback.is_none() {
        exit_process(0);
    }
    emit_event_full(&callback, 0, APPLICATION_QUIT_REQUESTED_EVENT, |_| {});
    std::thread::spawn(|| {
        std::thread::sleep(WORKER_QUIT_GRACE);
        let _ = on_main_async(|| {
            exit_process(0);
        });
    });
}

/// Run GPUI's ordinary blocking macOS loop on the calling (main) thread.
/// Never returns while the application runs.
#[cfg(target_os = "macos")]
#[napi]
pub fn run_main_loop() -> Result<()> {
    use futures::StreamExt as _;
    use gpui::Platform as _;
    if !worker_main::is_main_thread() {
        return Err(Error::from_reason("runMainLoop must be called on the main thread"));
    }
    worker_main::enable();
    let mut tasks = worker_main::TASKS
        .1
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| Error::from_reason("runMainLoop was already called"))?;
    // Built here rather than through gpui_platform::application() so Solo can
    // install its menu validator. GPUI's default validator checks only action
    // types; Solo commands share one type but have independent enabled states.
    let platform = Rc::new(gpui_macos::MacPlatform::new(false));
    platform.on_validate_app_menu_command(Box::new(|action| {
        app_update(|cx| crate::application_commands::is_menu_action_available(action, cx))
            .unwrap_or(false)
    }));
    // Accessibility stays off until zed-industries/zed#65186 lands: releasing
    // the AccessKit adapter when a window closes makes AppKit's Touch Bar
    // bookkeeping throw (zed-industries/zed#64819), crashing every
    // openWindow close.
    let application = gpui::Application::new_inaccessible(platform);
    // Deep links and files opened with the app, before or after the app
    // Worker starts; see open_urls.rs.
    application.on_open_urls(crate::open_urls::receive);
    // A Dock click while no window is visible.
    application.on_reopen(crate::dock::reopen);
    application.run(move |cx| {
        init_key_bindings(cx);
        crate::custom_elements::input::init(cx);
        crate::text::measure::init(cx);
        MAIN_APP.with(|app| *app.borrow_mut() = Some(cx.to_async()));
        crate::screens::observe(cx);
        crate::application::observe(cx);
        // Before any Worker exists, so a click that launched the app is kept.
        crate::notifications::observe(cx);
        match crate::macos_shutdown::install() {
            Ok(guard) => MAIN_SHUTDOWN.with(|slot| *slot.borrow_mut() = Some(guard)),
            Err(error) => log::error!("Failed to install the shutdown delegate: {error}"),
        }
        cx.spawn(async move |_cx| {
            while let Some(task) = tasks.next().await {
                task();
            }
        })
        .detach();
    });
    Ok(())
}

/// Window-close and app-quit cleanup for the main loop.
#[cfg(target_os = "macos")]
fn register_macos_lifecycle(cx: &mut gpui::App) {
    let closed = cx.on_window_closed(|_cx, window_id| {
        forget_window_state(window_id);
        let secondary = SECONDARY_WINDOWS.with(|windows| {
            let mut windows = windows.borrow_mut();
            let index = windows.iter().position(|(_, window)| {
                gpui::AnyWindowHandle::from(*window).window_id() == window_id
            })?;
            Some(windows.remove(index).0)
        });
        if let Some(root) = secondary {
            secondary_window_closed(root);
            return;
        }
        let matches_current = GPUI_WINDOW.with(|stored| {
            stored.borrow().is_some_and(|window| {
                gpui::AnyWindowHandle::from(window).window_id() == window_id
            })
        });
        if matches_current {
            MAC_APPLICATION.with(|state| {
                if let Some(state) = state.borrow_mut().as_mut() {
                    state.window_closed = true;
                }
            });
            GPUI_WINDOW.with(|stored| stored.borrow_mut().take());
            if SECONDARY_WINDOWS.with(|windows| windows.borrow().is_empty()) {
                crate::context_menu::cancel_all();
                crate::native_view::with_registry(|registry| registry.destroy_all());
            } else {
                // Other windows stay open: release only the main window's views.
                let ids = window_config()
                    .map(|config| {
                        let tree = config.tree.lock().unwrap();
                        tree.root_id.map(|root| tree.subtree_ids(root)).unwrap_or_default()
                    })
                    .unwrap_or_default();
                release_window_subtree(&ids);
            }
        }
    });
    let quitting = cx.on_app_quit(|_cx| {
        crate::context_menu::cancel_all();
        MAC_APPLICATION.with(|state| {
            if let Some(state) = state.borrow_mut().as_mut() {
                state.window_closed = true;
            }
        });
        GPUI_WINDOW.with(|window| window.borrow_mut().take());
        SECONDARY_WINDOWS.with(|windows| windows.borrow_mut().clear());
        crate::native_view::with_registry(|registry| registry.destroy_all());
        async {}
    });
    MAC_APPLICATION.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            state.subscriptions.extend([closed, quitting]);
        }
    });
}

#[cfg(target_os = "macos")]
fn window_config() -> Option<MacWindowConfig> {
    MAC_APPLICATION.with(|state| state.borrow().as_ref().map(|state| state.window.clone()))
}

/// Cancel the context menus and release the native child views of a closed
/// window's elements. The elements themselves stay until JS destroys them.
#[cfg(any(target_os = "macos", ui_thread))]
pub(crate) fn release_window_subtree(ids: &[u64]) {
    #[cfg(target_os = "macos")]
    crate::context_menu::cancel_destroyed(ids);
    #[cfg(ui_thread)]
    crate::context_menu_gpui::cancel_destroyed(ids);
    crate::native_view::with_registry(|registry| {
        for &id in ids {
            registry.destroy(id);
        }
    });
}

/// A window opened with `openWindow` closed, by the user or by `closeWindow`.
/// Tell JS on its root element, so the app disposes that window's tree.
#[cfg(target_os = "macos")]
fn secondary_window_closed(root: u64) {
    let Some(config) = window_config() else {
        return;
    };
    let ids = {
        let mut tree = config.tree.lock().unwrap();
        tree.window_roots.retain(|id| *id != root);
        tree.subtree_ids(root)
    };
    release_window_subtree(&ids);
    emit_event_full(&config.callback, root, WINDOW_CLOSED_EVENT, |_| {});
}

/// Event on a secondary window's root element after the window closed.
#[cfg(any(target_os = "macos", ui_thread))]
pub(crate) const WINDOW_CLOSED_EVENT: &str = "windowClosed";

/// Open a window that paints the subtree under `root`, a parentless element
/// already listed in `tree.window_roots`.
#[cfg(target_os = "macos")]
fn open_secondary_window(root: u64, options: WindowOptions) -> Result<()> {
    if worker_main::must_forward() {
        return on_main(move || open_secondary_window(root, options));
    }
    let config = window_config()
        .ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?;
    app_update(|cx| -> Result<()> {
        let title = options.title.clone().unwrap_or_else(|| "Solo".to_string());
        let display = crate::screens::display_for(options.screen.as_deref(), cx)?;
        let bounds = initial_window_bounds(&options, display, cx);
        // One automation clock for the whole app.
        let clock = GPUI_WINDOW
            .with(|window| *window.borrow())
            .and_then(|window| window.read_with(cx, |view, _| view.clock.clone()).ok());
        let window = cx
            .open_window(to_gpui_window_options(&options, bounds, display), |window, cx| {
                install_close_guard(window, cx);
                cx.new(|_| {
                    SoloView::new(config.tree, config.callback, title, config.selection)
                        .for_window_root(root, clock)
                })
            })
            .map_err(|error| Error::from_reason(format!("Failed to open the GPUI window: {error}")))?;
        SECONDARY_WINDOWS.with(|windows| windows.borrow_mut().push((root, window)));
        if activates_on_open(&options) {
            window
                .update(cx, |_view, window, _cx| window.activate_window())
                .map_err(|error| Error::from_reason(error.to_string()))?;
            cx.activate(true);
        }
        Ok(())
    })?
}

/// Create the status item when the window options ask for a menu-bar app.
#[cfg(target_os = "macos")]
fn create_macos_menu_bar(title: &str) -> Result<()> {
    MAC_APPLICATION.with(|state| {
        let mut state = state.borrow_mut();
        let Some(state) = state.as_mut() else {
            return Ok(());
        };
        if let Some(menu_options) = state.window.options.menu_bar.as_ref() {
            state.menu_bar = Some(crate::menu_bar::MenuBar::new(menu_options, title)?);
        }
        Ok(())
    })
}

#[cfg(target_os = "macos")]
fn open_macos_window(cx: &mut gpui::App) -> Result<gpui::WindowHandle<SoloView>> {
    let config = MAC_APPLICATION
        .with(|state| state.borrow().as_ref().map(|state| state.window.clone()))
        .ok_or_else(|| Error::from_reason("GPUI application lifecycle is not initialized"))?;
    let title = config
        .options
        .title
        .clone()
        .unwrap_or_else(|| "Solo".to_string());
    // `init` validated the screen. A window reopened after that screen was
    // disconnected opens on the main screen.
    let display = config
        .options
        .screen
        .as_deref()
        .and_then(|screen| crate::screens::find(screen, cx));
    let bounds = initial_window_bounds(&config.options, display, cx);
    let window_options = config.options.clone();
    let tree = config.tree;
    let callback = config.callback;
    let selection = config.selection;
    let window = cx
        .open_window(
            to_gpui_window_options(&window_options, bounds, display),
            |window, cx| {
                install_close_guard(window, cx);
                cx.new(|_| SoloView::new(tree, callback, title, selection))
            },
        )
        .map_err(|error| Error::from_reason(format!("Failed to open the GPUI window: {error}")))?;
    GPUI_WINDOW.with(|stored| *stored.borrow_mut() = Some(window));
    MAC_APPLICATION.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            state.window_closed = false;
        }
    });

    let token = MAC_APPLICATION.with(|state| {
        state
            .borrow()
            .as_ref()
            .and_then(|state| state.appearance_token.clone())
    });
    if token.is_some() {
        let appearance = window
            .update(cx, move |view, window, cx| {
                view.set_system_appearance_subscription(token, window, cx)
            })
            .map_err(|error| Error::from_reason(error.to_string()))??;
        MAC_APPLICATION.with(|state| {
            if let Some(state) = state.borrow_mut().as_mut() {
                state.last_appearance = appearance;
            }
        });
    }
    Ok(window)
}

/// Dev reload: point the running application at a new app Worker's renderer.
/// The process, GPUI and the window survive; everything the previous app
/// created is dropped with its root view or reset here. Window size and
/// `menuBar` options keep their first values until the process restarts.
#[cfg(target_os = "macos")]
fn reattach_macos_application(config: MacWindowConfig, cx: &mut gpui::App) -> Result<()> {
    crate::context_menu::cancel_all();
    crate::context_menu::detach_automation();
    crate::native_view::with_registry(|registry| registry.destroy_all());
    // The previous app's other windows go with it. Taken out of the registry
    // first, so their close never reaches the new app as a windowClosed event.
    for (_, window) in SECONDARY_WINDOWS.with(|windows| std::mem::take(&mut *windows.borrow_mut())) {
        window
            .update(cx, |_view, window, _cx| window.remove_window())
            .ok();
    }
    crate::application_commands::reset_application_commands(config.callback.clone(), cx)?;
    QUIT_GUARDED.store(false, std::sync::atomic::Ordering::SeqCst);
    crate::dock::reset(cx);
    cx.set_quit_mode(quit_mode_for_options(&config.options));
    let callback = config.callback.clone();
    MAC_APPLICATION.with(|state| -> Result<()> {
        let mut state = state.borrow_mut();
        let state = state
            .as_mut()
            .ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?;
        if let Some(menu_bar) = state.menu_bar.as_mut() {
            menu_bar.update(None, callback)?;
        }
        state.appearance_token = None;
        state.window = config.clone();
        Ok(())
    })?;
    let title = config
        .options
        .title
        .clone()
        .unwrap_or_else(|| "Solo".to_string());
    let replaced = GPUI_WINDOW.with(|stored| *stored.borrow()).is_some_and(|window| {
        cx.update_window(window.into(), |_root, window, cx| {
            window.set_window_title(&title);
            window.replace_root(cx, |_, _| {
                SoloView::new(config.tree, config.callback, title, config.selection)
            });
        })
        .is_ok()
    });
    if !replaced {
        GPUI_WINDOW.with(|stored| stored.borrow_mut().take());
        open_macos_window(cx)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn show_macos_window_in_app(cx: &mut gpui::App) -> Result<()> {
    if let Some(window) = GPUI_WINDOW.with(|stored| *stored.borrow()) {
        if window
            .update(cx, |_view, window, _cx| window.activate_window())
            .is_ok()
        {
            cx.activate(true);
            return Ok(());
        }
        GPUI_WINDOW.with(|stored| stored.borrow_mut().take());
    }

    let window = open_macos_window(cx)?;
    window
        .update(cx, |_view, window, _cx| window.activate_window())
        .map_err(|error| Error::from_reason(error.to_string()))?;
    cx.activate(true);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn show_macos_window() -> Result<()> {
    if worker_main::must_forward() {
        return on_main(show_macos_window);
    }
    app_update(show_macos_window_in_app)?
}

/// Activate a window opened with `openWindow`. Once closed it is gone; the app
/// opens a new one instead.
#[cfg(target_os = "macos")]
fn activate_secondary_window(root: u64) -> Result<()> {
    if worker_main::must_forward() {
        return on_main(move || activate_secondary_window(root));
    }
    let window = WindowTarget::Root(root).handle()?;
    app_update(|cx| {
        window
            .update(cx, |_view, window, _cx| window.activate_window())
            .map_err(|error| Error::from_reason(error.to_string()))?;
        cx.activate(true);
        Ok(())
    })?
}

#[cfg(target_os = "macos")]
fn blur_all_windows() -> Result<()> {
    app_update(|cx| {
        for window in all_window_handles() {
            window.update(cx, |_view, window, cx| window.blur(cx)).ok();
        }
    })
}

#[cfg(target_os = "macos")]
fn close_macos_window(target: WindowTarget) -> Result<()> {
    let window = target.handle()?;
    app_update(|cx| {
        cx.update_window(window.into(), |_view, window, _cx| window.remove_window())
            .map_err(|error| Error::from_reason(error.to_string()))
    })?
}

#[cfg(target_os = "macos")]
fn request_macos_window_close(target: WindowTarget) -> Result<()> {
    let window = update_window_local(target, |_view, window, _cx| appkit_window(window))??;
    perform_close(&window)
}

#[cfg(target_os = "macos")]
pub(crate) fn quit_macos_application() -> Result<()> {
    if worker_main::must_forward() {
        return on_main(quit_macos_application);
    }
    app_update(|cx| cx.quit())
}

#[cfg(target_os = "macos")]
fn set_macos_menu_bar(json: Option<String>) -> Result<()> {
    if worker_main::must_forward() {
        return on_main(move || set_macos_menu_bar(json));
    }
    MAC_APPLICATION.with(|application| {
        let mut application = application.borrow_mut();
        let state = application
            .as_mut()
            .ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?;
        let callback = state.window.callback.clone();
        let menu_bar = state.menu_bar.as_mut().ok_or_else(|| {
            Error::from_reason("The application was not created with menuBar options")
        })?;
        menu_bar.update(json.as_deref(), callback)
    })
}

#[cfg(target_os = "macos")]
fn set_macos_system_appearance_subscription(token: Option<String>) -> Result<String> {
    if worker_main::must_forward() {
        return on_main(move || set_macos_system_appearance_subscription(token));
    }
    if token.as_deref().is_some_and(str::is_empty) {
        return Err(Error::from_reason(
            "System appearance subscription token must not be empty",
        ));
    }
    MAC_APPLICATION.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            state.appearance_token = token.clone();
        }
    });
    if GPUI_WINDOW.with(|window| window.borrow().is_none()) {
        return MAC_APPLICATION
            .with(|state| {
                state
                    .borrow()
                    .as_ref()
                    .map(|state| state.last_appearance.clone())
            })
            .ok_or_else(|| Error::from_reason("GPUI application is not initialized"));
    }
    let appearance = update_window(move |view, window, cx| {
        view.set_system_appearance_subscription(token, window, cx)
    })??;
    MAC_APPLICATION.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            state.last_appearance = appearance.clone();
        }
    });
    Ok(appearance)
}

#[cfg(feature = "profiling")]
pub(crate) fn parse_debug_frame_overlay_mode(mode: &str) -> Result<gpui::DebugFrameOverlayMode> {
    match mode {
        "hidden" => Ok(gpui::DebugFrameOverlayMode::Hidden),
        "minimal" => Ok(gpui::DebugFrameOverlayMode::Minimal),
        "full" => Ok(gpui::DebugFrameOverlayMode::Full),
        other => Err(Error::from_reason(format!(
            "Unknown debug frame overlay mode {other:?}. Use hidden, minimal, or full."
        ))),
    }
}

#[cfg(feature = "profiling")]
pub(crate) fn debug_frame_overlay_mode_name(mode: gpui::DebugFrameOverlayMode) -> &'static str {
    match mode {
        gpui::DebugFrameOverlayMode::Hidden => "hidden",
        gpui::DebugFrameOverlayMode::Minimal => "minimal",
        gpui::DebugFrameOverlayMode::Full => "full",
    }
}

fn record_system_appearance(appearance: &str) {
    #[cfg(target_os = "macos")]
    MAC_APPLICATION.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            state.last_appearance = appearance.to_string();
        }
    });
    #[cfg(ui_thread)]
    UI_APPLICATION.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            state.last_appearance = appearance.to_string();
        }
    });
    #[cfg(not(any(target_os = "macos", ui_thread)))]
    let _ = appearance;
}

/// Update the main window.
#[cfg(target_os = "macos")]
fn update_window<R: Send + 'static>(
    update: impl FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>) -> R
        + Send
        + 'static,
) -> Result<R> {
    update_window_in(WindowTarget::Main, update)
}

#[cfg(target_os = "macos")]
fn update_window_in<R: Send + 'static>(
    target: WindowTarget,
    update: impl FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>) -> R
        + Send
        + 'static,
) -> Result<R> {
    if worker_main::must_forward() {
        return on_main(move || update_window_local(target, update));
    }
    update_window_local(target, update)
}

/// Non-forwarding body of `update_window_in`.
#[cfg(target_os = "macos")]
fn update_window_local<R>(
    target: WindowTarget,
    update: impl FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>) -> R,
) -> Result<R> {
    let window = target.handle()?;

    app_update(|cx| {
        window
            .update(cx, update)
            .map_err(|error| Error::from_reason(error.to_string()))
    })?
}

#[cfg(target_os = "macos")]
pub(crate) fn appkit_window(window: &gpui::Window) -> Result<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err(Error::from_reason("Window does not have an AppKit handle"));
    };
    // SAFETY: GPUI owns this NSView for the duration of the synchronous
    // window update, and AppKit retains the returned NSWindow.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<objc2_app_kit::NSView>() };
    view.window()
        .ok_or_else(|| Error::from_reason("The macOS window is closed"))
}

/// A document path for `set_window_document_path`: absolute, or `None`.
pub(crate) fn document_path(path: Option<String>) -> Result<Option<std::path::PathBuf>> {
    match path {
        None => Ok(None),
        Some(path) if std::path::Path::new(&path).is_absolute() => Ok(Some(path.into())),
        Some(path) => Err(Error::from_reason(format!(
            "Expected an absolute document path, got {path:?}"
        ))),
    }
}

/// The window's `representedFilename`; AppKit reports an empty string when
/// none is set.
#[cfg(target_os = "macos")]
pub(crate) fn represented_filename(window: &objc2_app_kit::NSWindow) -> Option<String> {
    let path = window.representedFilename().to_string();
    (!path.is_empty()).then_some(path)
}

/// Run `f` on the target's NSWindow outside any GPUI update: AppKit calls back
/// into GPUI synchronously when a window resizes, minimizes or changes
/// fullscreen, and those callbacks update the app.
#[cfg(target_os = "macos")]
fn with_appkit_window<R: Send + 'static>(
    target: WindowTarget,
    f: impl FnOnce(&objc2_app_kit::NSWindow) -> Result<R> + Send + 'static,
) -> Result<R> {
    let run = move || {
        let window = update_window_local(target, |_view, window, _cx| appkit_window(window))??;
        f(&window)
    };
    if worker_main::must_forward() {
        return on_main(run);
    }
    run()
}

/// Enter or leave native fullscreen. The transition is animated; AppKit owns
/// the frame to restore.
#[cfg(target_os = "macos")]
pub(crate) fn set_appkit_fullscreen(window: &objc2_app_kit::NSWindow, fullscreen: bool) {
    let current = window
        .styleMask()
        .contains(objc2_app_kit::NSWindowStyleMask::FullScreen);
    if current != fullscreen {
        window.toggleFullScreen(None);
    }
}

/// Set the window's content size, in the logical pixels `getWindowSize`
/// reports. AppKit applies it at once, so the next read sees it.
#[cfg(target_os = "macos")]
pub(crate) fn resize_appkit_window(
    window: &objc2_app_kit::NSWindow,
    width: f64,
    height: f64,
) -> Result<()> {
    if !(width.is_finite() && width > 0.0 && height.is_finite() && height > 0.0) {
        return Err(Error::from_reason(format!(
            "Window size must be positive and finite, got {width}×{height}"
        )));
    }
    window.setContentSize(objc2_core_foundation::CGSize::new(width, height));
    Ok(())
}

/// The `windowBackground` names, for windows that are already open.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn window_background_appearance(name: &str) -> Result<gpui::WindowBackgroundAppearance> {
    parse_window_background(name).ok_or_else(|| {
        Error::from_reason(format!(
            "Window background must be \"opaque\", \"transparent\" or \"blurred\", got {name:?}"
        ))
    })
}

fn parse_window_background(name: &str) -> Option<gpui::WindowBackgroundAppearance> {
    match name {
        "opaque" => Some(gpui::WindowBackgroundAppearance::Opaque),
        "transparent" => Some(gpui::WindowBackgroundAppearance::Transparent),
        "blurred" => Some(gpui::WindowBackgroundAppearance::Blurred),
        _ => None,
    }
}

/// A guarded window's close request; see `SoloView::allow_close`.
#[cfg(any(target_os = "macos", ui_thread))]
pub(crate) const WINDOW_CLOSE_REQUESTED_EVENT: &str = "windowCloseRequested";

/// Let the window's `SoloView` answer the platform's close request, asked by
/// the titlebar close button and by `performClose:`. Installed when the window
/// is built, so it also covers a root view replaced by a dev reload.
#[cfg(any(target_os = "macos", ui_thread))]
fn install_close_guard(window: &gpui::Window, cx: &gpui::App) {
    window.on_window_should_close(cx, |window, cx| match window.root::<SoloView>() {
        Some(Some(view)) => view.read(cx).allow_close(),
        _ => true,
    });
}

/// Close `window` the way its titlebar close button does, through
/// `windowShouldClose:`. Call outside any GPUI update: AppKit asks the
/// should-close callback synchronously, and it updates the app.
#[cfg(target_os = "macos")]
fn perform_close(window: &objc2_app_kit::NSWindow) -> Result<()> {
    if !window
        .styleMask()
        .contains(objc2_app_kit::NSWindowStyleMask::Closable)
    {
        return Err(Error::from_reason("This window has no close button"));
    }
    window.performClose(None);
    Ok(())
}

fn should_toggle_window_zoom(current: bool, requested: bool) -> bool {
    current != requested
}

/// Update only the window, without leasing its root `SoloView` entity.
/// Input dispatch can synchronously draw and render the root, so calling it
/// from `WindowHandle<SoloView>::update` would lease `SoloView` twice.
#[cfg(all(target_os = "macos", feature = "automation"))]
fn update_window_for_input<R: Send + 'static>(
    target: WindowTarget,
    update: impl FnOnce(&mut gpui::Window, &mut gpui::App) -> R + Send + 'static,
) -> Result<R> {
    if worker_main::must_forward() {
        return on_main(move || update_window_for_input(target, update));
    }
    let window = target.handle()?;

    app_update(|cx| {
        cx.update_window(window.into(), move |_view, window, cx| update(window, cx))
            .map_err(|error| Error::from_reason(error.to_string()))
    })?
}

/// Repaint the windows in `dirty`. From the Worker, bursts of calls
/// coalesce into one main-thread task.
#[cfg(target_os = "macos")]
fn invalidate_windows(dirty: DirtyWindows) -> Result<()> {
    if dirty.is_empty() {
        return Ok(());
    }
    if worker_main::must_forward() {
        let mut pending = worker_main::PENDING_INVALIDATE.lock().unwrap();
        if let Some(pending) = pending.as_mut() {
            pending.merge(dirty);
            return Ok(());
        }
        *pending = Some(dirty);
        drop(pending);
        return on_main_async(|| {
            let dirty = worker_main::PENDING_INVALIDATE
                .lock()
                .unwrap()
                .take()
                .unwrap_or_default();
            if let Err(error) = invalidate_windows(dirty) {
                log::error!("worker-mode invalidate failed: {error}");
            }
        });
    }
    let main = GPUI_WINDOW.with(|window| *window.borrow());
    if dirty.main && main.is_none() {
        let closed = MAC_APPLICATION.with(|state| {
            state
                .borrow()
                .as_ref()
                .is_some_and(|state| state.window_closed)
        });
        // Cancellation promises/timers can commit while native cleanup drains.
        // Keep retained state (also needed by background apps), but never try
        // to paint a window that has already closed.
        if !closed {
            return Err(Error::from_reason("GPUI window is not initialized"));
        }
    }
    let windows: Vec<gpui::WindowHandle<SoloView>> = main
        .filter(|_| dirty.main)
        .into_iter()
        .chain(dirty.roots.iter().filter_map(|root| WindowTarget::Root(*root).handle().ok()))
        .collect();
    app_update(|cx| {
        for window in windows {
            // A window may close between the lookup and this update.
            window
                .update(cx, |_view, window, cx| refresh_view(window, cx))
                .ok();
        }
    })
}

/// Draw every window now instead of at its next display frame.
///
/// Automation hit-tests input and reads bounds against the last drawn frame,
/// and focus handles only exist once a render has seen their element. GPUI
/// draws on the display link (or, behind other windows, when AppKit
/// displays), so a click or keystroke that follows a mutation could otherwise
/// act on the previous frame.
#[cfg(all(target_os = "macos", feature = "automation"))]
fn draw_windows_now() -> Result<()> {
    if worker_main::must_forward() {
        return on_main(draw_windows_now);
    }
    app_update(|cx| {
        for window in all_window_handles() {
            // A window may close between the lookup and these updates.
            window
                .update(cx, |_view, window, cx| {
                    cx.notify();
                    window.refresh();
                })
                .ok();
            // Drawn through the untyped handle: rendering the view needs it
            // not to be leased by the update above.
            cx.update_window(window.into(), |_root, window, cx| {
                window.draw(cx).clear(cx);
                // The frame is drawn but not yet shown. A visible window
                // presents it on its next display link tick.
                if !window.is_visible() {
                    request_appkit_display(window);
                }
            })
            .ok();
        }
    })
}

#[cfg(target_os = "macos")]
fn request_appkit_display(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: GPUI owns this NSView for the duration of the synchronous
    // window update.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<objc2_app_kit::NSView>() };
    view.setNeedsDisplay(true);
}

/// Work for the `solo-ui` thread. Closures carry everything else, so a new
/// window operation needs no variant of its own.
#[cfg(ui_thread)]
pub(crate) enum UiCommand {
    /// Repaint the windows a mutation batch dirtied; the hot path.
    Invalidate(DirtyWindows),
    /// Draw every window now, for automation `flush`.
    Flush,
    /// Run against a window's root view.
    View(
        WindowTarget,
        Box<dyn FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>) + Send>,
    ),
    /// Run against the window without leasing the root view, as input
    /// dispatch needs: it can synchronously render that view.
    Window(
        WindowTarget,
        Box<dyn FnOnce(gpui::AnyView, &mut gpui::Window, &mut gpui::App) + Send>,
    ),
    /// Run against the app, for calls that need no particular window.
    App(Box<dyn FnOnce(&mut gpui::App) + Send>),
}

#[cfg(ui_thread)]
thread_local! {
    /// The platform the UI thread runs. Desktop actions and screens read it
    /// from that thread; it is not `Send`, so it is never stored elsewhere.
    static UI_PLATFORM: RefCell<Option<Rc<dyn gpui::Platform>>> = const { RefCell::new(None) };
}

#[cfg(ui_thread)]
static UI_COMMANDS: std::sync::Mutex<Option<mpsc::UnboundedSender<UiCommand>>> =
    std::sync::Mutex::new(None);

/// The app's event callback on the `solo-ui` thread. Element-0 events (keyboard
/// layout) need it without a particular renderer instance.
#[cfg(ui_thread)]
static UI_EVENT_CALLBACK: std::sync::Mutex<Option<EventCallback>> = std::sync::Mutex::new(None);

#[cfg(ui_thread)]
pub(crate) fn install_ui_platform(platform: Rc<dyn gpui::Platform>) {
    UI_PLATFORM.with(|slot| *slot.borrow_mut() = Some(platform));
}

#[cfg(ui_thread)]
pub(crate) fn install_ui_commands(sender: mpsc::UnboundedSender<UiCommand>) {
    *UI_COMMANDS.lock().unwrap() = Some(sender);
}

/// Queue work on the `solo-ui` thread. The sender outlives any one renderer,
/// so desktop helpers do not need a `SoloRenderer` instance.
#[cfg(ui_thread)]
pub(crate) fn post_ui_command(command: UiCommand) -> Result<()> {
    UI_COMMANDS
        .lock()
        .unwrap()
        .as_ref()
        .ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?
        .unbounded_send(command)
        .map_err(|_| Error::from_reason("The GPUI UI thread is not running"))
}

/// Run `f` against the platform on the `solo-ui` thread and wait for its
/// result.
#[cfg(ui_thread)]
pub(crate) fn with_ui_platform<R: Send + 'static>(
    query: &'static str,
    f: impl FnOnce(&dyn gpui::Platform) -> R + Send + 'static,
) -> Result<R> {
    let (response, receiver) = sync_channel(1);
    post_ui_command(UiCommand::App(Box::new(move |_cx| {
        let result: std::result::Result<R, String> = UI_PLATFORM.with(|platform| {
            let platform = platform.borrow();
            let platform = platform
                .as_deref()
                .ok_or_else(|| "GPUI platform is not installed".to_string())?;
            Ok(f(platform))
        });
        response.send(result).ok();
    })))?;
    wait_ui(receiver, Some(query))?
        .map_err(Error::from_reason)
}

/// Run `f` against the app on the `solo-ui` thread and wait for its result.
/// Free napi helpers use it for controls that need `App`, not a window.
#[cfg(ui_thread)]
pub(crate) fn with_ui_app<R: Send + 'static>(
    query: &'static str,
    f: impl FnOnce(&mut gpui::App) -> R + Send + 'static,
) -> Result<R> {
    let (response, receiver) = sync_channel(1);
    post_ui_command(UiCommand::App(Box::new(move |cx| {
        response.send(f(cx)).ok();
    })))?;
    wait_ui(receiver, Some(query))
}

#[cfg(ui_thread)]
async fn run_ui_commands(
    mut commands: mpsc::UnboundedReceiver<UiCommand>,
    cx: &mut gpui::AsyncApp,
) {
    while let Some(command) = commands.next().await {
        let result = match command {
            UiCommand::Invalidate(dirty) => {
                for window in UI_WINDOWS.with(|windows| windows.borrow().matching(&dirty)) {
                    window
                        .update(cx, |_view, window, cx| refresh_view(window, cx))
                        .ok();
                }
                Ok(())
            }
            UiCommand::Flush => {
                for window in UI_WINDOWS.with(|windows| windows.borrow().all()) {
                    window
                        .update(cx, |_view, window, cx| {
                            cx.notify();
                            window.refresh();
                        })
                        .ok();
                    // Drawn through the untyped handle: rendering the view
                    // needs it not to be leased by the update above.
                    cx.update_window(window.into(), |_root, window, cx| {
                        window.draw(cx).clear(cx);
                    })
                    .ok();
                }
                Ok(())
            }
            UiCommand::View(target, update) => {
                UI_WINDOWS
                    .with(|windows| windows.borrow().handle(target))
                    .and_then(|window| {
                        window
                            .update(cx, update)
                            .map_err(|error| Error::from_reason(error.to_string()))
                    })
            }
            UiCommand::Window(target, update) => {
                UI_WINDOWS
                    .with(|windows| windows.borrow().handle(target))
                    .and_then(|window| {
                        cx.update_window(window.into(), update)
                            .map_err(|error| Error::from_reason(error.to_string()))
                    })
            }
            UiCommand::App(update) => {
                cx.update(update);
                Ok(())
            }
        };
        if let Err(error) = result {
            log::error!("Failed to handle GPUI UI command: {error:#}");
        }
    }
    cx.update(|cx| cx.quit());
}

#[cfg(ui_thread)]
enum OpenedUiWindow {
    New(gpui::WindowHandle<SoloView>),
    Tab(gpui::WindowHandle<SoloView>),
}

/// Extract the Win32 `HWND` backing a GPUI window.
#[cfg(all(target_os = "windows", ui_thread))]
fn win32_hwnd(window: &gpui::Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // Called as the trait's method: on `&Window`, GPUI's own `window_handle`
    // (an `AnyWindowHandle`) would be picked instead.
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(windows::Win32::Foundation::HWND(
        handle.hwnd.get() as *mut core::ffi::c_void
    ))
}

/// Unhide `hwnd` if it is still invisible.
///
/// On Windows, runners such as `bun run` and `Bun.$` spawn child processes with
/// `STARTUPINFO.dwFlags |= STARTF_USESHOWWINDOW` and `wShowWindow = SW_HIDE`.
/// Windows honors that startup flag by overriding the process's first
/// `SetWindowPlacement` / `ShowWindow(..., SW_SHOWNORMAL)` call with `SW_HIDE`,
/// leaving the window positioned but hidden (`WS_VISIBLE` unset). `SW_SHOW` and
/// `SW_SHOWNA` display the window in its current placement and maximized/
/// minimized state without inheriting `SW_HIDE` (unlike `SW_SHOWNOACTIVATE`,
/// which restores maximized or minimized windows to their normal size).
///
/// Must run on the UI thread outside any GPUI `App` or `Window` borrow:
/// `ShowWindow` synchronously dispatches `WM_SHOWWINDOW`, which triggers
/// GPUI's `draw_window` -> `request_frame`.
#[cfg(all(target_os = "windows", ui_thread))]
fn ensure_win32_hwnd_visible(hwnd: windows::Win32::Foundation::HWND, focus: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, IsWindowVisible, ShowWindow, SW_SHOW, SW_SHOWNA,
    };
    // SAFETY: `hwnd` is checked with `IsWindow` on its owning UI thread before
    // calling `ShowWindow`.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let cmd = if focus { SW_SHOW } else { SW_SHOWNA };
        let _ = ShowWindow(hwnd, cmd);
        if IsWindow(Some(hwnd)).as_bool() && !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, cmd);
        }
        true
    }
}

/// Hide `hwnd` if it is currently visible.
///
/// Must run on the UI thread outside any GPUI `App` or `Window` borrow, for the
/// same `WM_SHOWWINDOW` re-entrancy reason as `ensure_win32_hwnd_visible`.
#[cfg(all(target_os = "windows", ui_thread))]
fn hide_win32_hwnd(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, ShowWindow, SW_HIDE};
    // SAFETY: `hwnd` is checked with `IsWindow` on its owning UI thread before
    // calling `ShowWindow`.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let _ = ShowWindow(hwnd, SW_HIDE);
        true
    }
}

#[cfg(all(target_os = "windows", ui_thread))]
thread_local! {
    /// Windows hidden by `hideApplication()` on the UI thread so reactivating
    /// the app (`showWindow`) restores the whole set rather than one window.
    static HIDDEN_BY_APP: RefCell<Vec<gpui::WindowId>> = const { RefCell::new(Vec::new()) };
}

/// Hide every visible Solo window on Windows (`hideApplication`).
///
/// GPUI's Windows `hide()` is a no-op; hiding our own HWNDs with `SW_HIDE`
/// removes them from the screen and taskbar while keeping the process and
/// Solid state alive, and `showWindow()` restores them.
#[cfg(all(target_os = "windows", ui_thread))]
pub(crate) fn hide_windows_on_ui() -> Result<()> {
    let (response, receiver) = sync_channel(1);
    post_ui_command(UiCommand::App(Box::new(move |cx| {
        let windows: Vec<(gpui::WindowId, Option<windows::Win32::Foundation::HWND>)> =
            UI_WINDOWS.with(|windows| windows.borrow().all())
                .into_iter()
                .map(|window| {
                    let id = gpui::AnyWindowHandle::from(window).window_id();
                    let hwnd = window
                        .update(cx, |_view, window, _cx| win32_hwnd(window))
                        .ok()
                        .flatten();
                    (id, hwnd)
                })
                .collect();
        cx.spawn(async move |_cx| {
            let mut hidden = Vec::new();
            for (id, hwnd) in windows {
                if let Some(hwnd) = hwnd {
                    if hide_win32_hwnd(hwnd) {
                        hidden.push(id);
                    }
                }
            }
            if !hidden.is_empty() {
                HIDDEN_BY_APP.with(|tracked| {
                    let mut tracked = tracked.borrow_mut();
                    for id in hidden {
                        if !tracked.contains(&id) {
                            tracked.push(id);
                        }
                    }
                });
            }
            response.send(()).ok();
        })
        .detach();
    })))?;
    wait_ui(receiver, Some("hiding the application"))
}

/// Collect HWNDs of any other still-open windows previously hidden by
/// `hideApplication()`, clearing the tracked list so reactivation restores
/// them alongside `target_id`.
#[cfg(all(target_os = "windows", ui_thread))]
fn take_hidden_peer_hwnds(
    target_id: gpui::WindowId,
    cx: &mut gpui::App,
) -> Vec<windows::Win32::Foundation::HWND> {
    let hidden_ids = HIDDEN_BY_APP.with(|tracked| std::mem::take(&mut *tracked.borrow_mut()));
    if hidden_ids.is_empty() {
        return Vec::new();
    }
    let open = UI_WINDOWS.with(|windows| windows.borrow().all());
    let mut hwnds = Vec::new();
    for window in open {
        let id = gpui::AnyWindowHandle::from(window).window_id();
        if id == target_id || !hidden_ids.contains(&id) {
            continue;
        }
        if let Ok(Some(hwnd)) = window.update(cx, |_view, window, _cx| win32_hwnd(window)) {
            hwnds.push(hwnd);
        }
    }
    hwnds
}

/// Queue a foreground task on the `solo-ui` thread that unhides `window` if
/// Win32 left it invisible, replays fullscreen/activation if unhiding was
/// needed, and then notifies `done`.
#[cfg(all(target_os = "windows", ui_thread))]
fn ensure_win32_window_visible_on_ui(
    window: gpui::WindowHandle<SoloView>,
    hwnd: Option<windows::Win32::Foundation::HWND>,
    focus: bool,
    fullscreen: bool,
    done: Option<std::sync::mpsc::SyncSender<std::result::Result<(), String>>>,
    cx: &mut gpui::App,
) {
    cx.spawn(async move |cx| {
        if let Some(hwnd) = hwnd {
            if ensure_win32_hwnd_visible(hwnd, focus) {
                if fullscreen {
                    let _ = window.update(cx, |_view, window, _cx| {
                        if !window.is_fullscreen() {
                            window.toggle_fullscreen();
                        }
                    });
                }
                if focus {
                    let _ = window.update(cx, |_view, window, _cx| window.activate_window());
                }
                if let Some(done) = done {
                    // Wait one foreground turn so any `toggle_fullscreen` or
                    // `activate_window` task queued above settles before the
                    // calling JS method returns.
                    cx.spawn(async move |_| {
                        done.send(Ok(())).ok();
                    })
                    .detach();
                    return;
                }
            }
        }
        if let Some(done) = done {
            done.send(Ok(())).ok();
        }
    })
    .detach();
}

/// Activate `window`, and on Windows ensure its HWND is visible after GPUI's
/// async `activate_window` / `set_window_placement` task runs.
#[cfg(ui_thread)]
fn activate_ui_window(
    window: gpui::WindowHandle<SoloView>,
    cx: &mut gpui::App,
    done: Option<std::sync::mpsc::SyncSender<std::result::Result<(), String>>>,
) -> Result<()> {
    #[cfg(target_os = "windows")]
    let target_id = gpui::AnyWindowHandle::from(window).window_id();
    #[cfg(target_os = "windows")]
    let peer_hwnds = take_hidden_peer_hwnds(target_id, cx);

    #[cfg(target_os = "windows")]
    let hwnd = window
        .update(cx, |_view, window, _cx| {
            window.activate_window();
            win32_hwnd(window)
        })
        .map_err(|error| Error::from_reason(error.to_string()))?;

    #[cfg(not(target_os = "windows"))]
    window
        .update(cx, |_view, window, _cx| window.activate_window())
        .map_err(|error| Error::from_reason(error.to_string()))?;

    #[cfg(target_os = "windows")]
    {
        if !peer_hwnds.is_empty() {
            cx.spawn(async move |_cx| {
                for peer in peer_hwnds {
                    ensure_win32_hwnd_visible(peer, false);
                }
            })
            .detach();
        }
        ensure_win32_window_visible_on_ui(window, hwnd, true, false, done, cx);
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(done) = done {
        done.send(Ok(())).ok();
    }
    Ok(())
}

/// Finish opening a window on `solo-ui`: activate a tab host, or on Windows
/// ensure a newly opened visible window was not left hidden by `SW_HIDE`.
#[cfg(ui_thread)]
fn finish_open_ui_window(
    opened: OpenedUiWindow,
    options: &WindowOptions,
    done: Option<std::sync::mpsc::SyncSender<std::result::Result<(), String>>>,
    cx: &mut gpui::App,
) {
    match opened {
        OpenedUiWindow::Tab(host) => {
            if let Err(error) = activate_ui_window(host, cx, done.clone()) {
                if let Some(done) = done {
                    done.send(Err(error.reason.clone())).ok();
                }
            }
        }
        OpenedUiWindow::New(window) => {
            #[cfg(target_os = "windows")]
            if options.show.unwrap_or(true) {
                let hwnd = window
                    .update(cx, |_view, window, _cx| win32_hwnd(window))
                    .ok()
                    .flatten();
                ensure_win32_window_visible_on_ui(
                    window,
                    hwnd,
                    options.focus.unwrap_or(true),
                    options.fullscreen.unwrap_or(false),
                    done,
                    cx,
                );
                return;
            }
            let _ = (window, options);
            if let Some(done) = done {
                done.send(Ok(())).ok();
            }
        }
    }
}

/// Open a window on the `solo-ui` app: the main window when `root` is none,
/// else the window painting `root`'s subtree.
#[cfg(ui_thread)]
#[allow(clippy::too_many_arguments)]
fn open_window_in_app(
    root: Option<u64>,
    tree: Arc<Mutex<RetainedTree>>,
    callback: Option<EventCallback>,
    selection: SharedSelection,
    title: String,
    options: &WindowOptions,
    clock: Option<crate::automation::AutomationClock>,
    cx: &mut gpui::App,
) -> Result<OpenedUiWindow> {
    // Windows sharing a tabbing identifier become tabs of the first one:
    // Linux has no native tabs, so the host window paints them. The main
    // window neither hosts nor joins tabs on Linux (docs/multiple-windows.md),
    // and reopening it must not fail because its options carry an identifier.
    if let (Some(root), Some(identifier)) = (root, options.tabbing_identifier.clone()) {
        let host = UI_WINDOWS.with(|windows| windows.borrow().tab_host(&identifier));
        if let Some(host) = host {
            host.update(cx, |view, window, cx| {
                view.add_tab(root, title.clone());
                refresh_view(window, cx);
            })
            .map_err(|error| Error::from_reason(error.to_string()))?;
            UI_WINDOWS.with(|windows| windows.borrow_mut().push_tab(root, host, identifier));
            return Ok(OpenedUiWindow::Tab(host));
        }
    }

    let display = crate::screens::display_for(options.screen.as_deref(), cx)?;
    let bounds = initial_window_bounds(options, display, cx);
    let titlebar_hidden = options.titlebar_transparent.unwrap_or(false);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let positioned = options.x.is_some();
    let window = cx
        .open_window(to_gpui_window_options(options, bounds, display), move |window, cx| {
            install_close_guard(window, cx);
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            if positioned {
                move_x11_window(window, bounds.origin);
            }
            let view = SoloView::new(tree, callback, title, selection)
                .with_titlebar_hidden(titlebar_hidden);
            cx.new(move |_| match root {
                Some(root) => view.for_window_root(root, clock),
                None => view,
            })
        })
        .map_err(|error| Error::from_reason(format!("Failed to open the GPUI window: {error}")))?;
    UI_WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        match root {
            Some(root) => windows.secondary.push(SecondaryWindow {
                root,
                window,
                identifier: options.tabbing_identifier.clone(),
            }),
            None => windows.main = Some(window),
        }
    });
    Ok(OpenedUiWindow::New(window))
}

/// Reopen the main window after it closed (a background app keeps the tree,
/// so the new window paints its latest state).
#[cfg(ui_thread)]
fn reopen_main_window(
    cx: &mut gpui::App,
    done: Option<std::sync::mpsc::SyncSender<std::result::Result<(), String>>>,
) -> Result<()> {
    let config = UI_APPLICATION.with(|state| {
        state.borrow().as_ref().map(|state| UiApplication {
            options: state.options.clone(),
            tree: state.tree.clone(),
            callback: state.callback.clone(),
            selection: state.selection.clone(),
            appearance_token: state.appearance_token.clone(),
            last_appearance: state.last_appearance.clone(),
        })
    });
    let config = config.ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?;
    let title = config
        .options
        .title
        .clone()
        .unwrap_or_else(|| "Solo".to_string());
    let opened = open_window_in_app(
        None,
        config.tree,
        config.callback,
        config.selection,
        title,
        &config.options,
        None,
        cx,
    )?;
    let window = match opened {
        OpenedUiWindow::New(window) | OpenedUiWindow::Tab(window) => window,
    };
    if let Some(token) = config.appearance_token {
        let appearance = window
            .update(cx, move |view, window, cx| {
                view.set_system_appearance_subscription(Some(token), window, cx)
            })
            .map_err(|error| Error::from_reason(error.to_string()))??;
        UI_APPLICATION.with(|state| {
            if let Some(state) = state.borrow_mut().as_mut() {
                state.last_appearance = appearance;
            }
        });
    }
    activate_ui_window(window, cx, done)?;
    cx.activate(true);
    Ok(())
}

/// Window-close cleanup for the `solo-ui` thread: drop paint state, take the
/// window out of the registry and tell JS when a window it opened has closed.
#[cfg(ui_thread)]
fn register_ui_lifecycle(cx: &mut gpui::App) {
    cx.on_window_closed(|cx, window_id| {
        forget_window_state(window_id);
        match UI_WINDOWS.with(|windows| windows.borrow_mut().closed(window_id)) {
            ClosedWindow::Unknown => {}
            ClosedWindow::Secondary(roots) => {
                for root in roots {
                    secondary_window_closed_on_ui(root, cx);
                }
            }
            ClosedWindow::Main => main_window_closed_on_ui(cx),
        }
    })
    .detach();
}

#[cfg(ui_thread)]
fn app_tree() -> Option<Arc<Mutex<RetainedTree>>> {
    UI_APPLICATION.with(|state| state.borrow().as_ref().map(|state| state.tree.clone()))
}

#[cfg(ui_thread)]
fn app_event_callback_on_ui() -> Option<EventCallback> {
    UI_APPLICATION.with(|state| state.borrow().as_ref().and_then(|state| state.callback.clone()))
}

/// A window opened with `openWindow` closed on the `solo-ui` thread.
#[cfg(ui_thread)]
fn secondary_window_closed_on_ui(root: u64, _cx: &mut gpui::App) {
    let Some(tree) = app_tree() else {
        return;
    };
    let ids = {
        let mut tree = tree.lock().unwrap();
        tree.window_roots.retain(|id| *id != root);
        tree.subtree_ids(root)
    };
    release_window_subtree(&ids);
    emit_event_full(&app_event_callback_on_ui(), root, WINDOW_CLOSED_EVENT, |_| {});
}

/// The main window closed on the `solo-ui` thread.
#[cfg(ui_thread)]
fn main_window_closed_on_ui(_cx: &mut gpui::App) {
    let ids = app_tree()
        .map(|tree| {
            let tree = tree.lock().unwrap();
            tree.root_id
                .map(|root| tree.subtree_ids(root))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    release_window_subtree(&ids);
    if UI_WINDOWS.with(|windows| windows.borrow().secondary.is_empty()) {
        crate::context_menu_gpui::cancel_all();
        crate::native_view::with_registry(|registry| registry.destroy_all());
    }
}

/// Install the status item the `menuBar` option asks for. Called once the
/// window exists, so a session without a status-notifier host fails `init`
/// rather than leaving an app that can only be killed.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
fn create_ui_menu_bar(
    options: &WindowOptions,
    title: &str,
    callback: Option<EventCallback>,
) -> Result<()> {
    let Some(menu_options) = options.menu_bar.as_ref() else {
        return Ok(());
    };
    let menu_bar = crate::menu_bar::MenuBar::new(menu_options, title, callback)?;
    MENU_BAR.with(|slot| *slot.borrow_mut() = Some(menu_bar));
    Ok(())
}

/// The status item's Open item: activate the main window, or reopen it when the
/// application kept running without one.
#[cfg(ui_thread)]
pub(crate) fn show_main_window_from_menu() -> Result<()> {
    post_ui_command(UiCommand::App(Box::new(|cx| {
        let open = UI_WINDOWS.with(|windows| windows.borrow().main);
        if let Some(window) = open {
            if activate_ui_window(window, cx, None).is_ok() {
                cx.activate(true);
                return;
            }
            UI_WINDOWS.with(|windows| windows.borrow_mut().main = None);
        }
        if let Err(error) = reopen_main_window(cx, None) {
            log::error!("Failed to reopen the Solo window: {error}");
        }
    })))
}

/// The status item's Quit item: ask the app if it has a quit guard. Otherwise
/// end the loop, which exits the process as the window's close button does once
/// the last window is gone.
#[cfg(ui_thread)]
pub(crate) fn quit_from_menu() -> Result<()> {
    if ask_to_quit() {
        return Ok(());
    }
    post_ui_command(UiCommand::App(Box::new(|cx| cx.quit())))
}

/// Close the tab painting `root`, leaving its host window and its other tabs.
/// Called from the tab strip's close button and from `closeWindow`.
#[cfg(ui_thread)]
pub(super) fn close_tab_on_ui(
    view: &mut SoloView,
    root: u64,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<SoloView>,
) {
    if !view.remove_tab(root) {
        return;
    }
    UI_WINDOWS.with(|windows| windows.borrow_mut().forget_root(root));
    let ids = {
        let mut tree = view.tree.lock().unwrap();
        tree.window_roots.retain(|id| *id != root);
        tree.subtree_ids(root)
    };
    release_window_subtree(&ids);
    emit_event_full(&view.event_callback, root, WINDOW_CLOSED_EVENT, |_| {});
    // The window's close button asked every guarded tab; confirming the last
    // one closes the whole window, so any unguarded tabs it also hosts go with
    // it instead of requiring a second click.
    if view.tabs.is_empty() || view.pending_close_complete() {
        window.remove_window();
    } else {
        refresh_view(window, cx);
    }
}

/// End the process once the GPUI loop returns on `solo-ui`.
///
/// JS ends it, as on macOS: `applicationQuitRequested` makes it call
/// `process.exit` on its own thread, so its `exit` handlers run. This thread
/// waits rather than ending the process itself, which would skip them.
///
/// It never returns either: on Linux this thread's TLS drop order is broken —
/// wgpu's snatch-trace thread-local is destroyed before the `WgpuContext` that
/// reads it, so dropping the context panics and aborts the process. A JS exit
/// runs only the exiting thread's destructors, and if JS has not exited within
/// the grace period, `_exit` ends the process without any. Windows has no such
/// drop order to dodge and no `libc` crate, so it exits normally.
#[cfg(ui_thread)]
fn exit_after_quit() -> ! {
    // Drop the status item on this UI thread before ending the process: neither
    // JS's `process.exit` nor Rust's `_exit` / `std::process::exit` runs
    // `solo-ui` thread-local destructors, which on Windows leaves a ghost
    // notification-area icon behind until hovered.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
    MENU_BAR.with(|slot| *slot.borrow_mut() = None);
    crate::context_menu_gpui::cancel_all();
    crate::native_view::with_registry(|registry| registry.destroy_all());
    let callback = UI_EVENT_CALLBACK.lock().unwrap().clone();
    if callback.is_some() {
        emit_event_full(&callback, 0, APPLICATION_QUIT_REQUESTED_EVENT, |_| {});
        std::thread::sleep(WORKER_QUIT_GRACE);
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    unsafe {
        libc::_exit(0)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    std::process::exit(0)
}

/// Wait for a reply from the `solo-ui` thread. `query` names what was asked
/// in the error messages; none means a general window call.
#[cfg(ui_thread)]
fn wait_ui<T>(receiver: std::sync::mpsc::Receiver<T>, query: Option<&str>) -> Result<T> {
    match receiver.recv_timeout(Duration::from_secs(2)) {
        Ok(value) => Ok(value),
        Err(RecvTimeoutError::Timeout) => Err(Error::from_reason(match query {
            Some(query) => format!("Timed out after 2 seconds waiting for the {query}"),
            None => "Timed out after 2 seconds waiting for the GPUI UI thread".to_string(),
        })),
        // The closure is dropped unrun when the window is gone.
        Err(RecvTimeoutError::Disconnected) => Err(Error::from_reason(match query {
            Some(query) => format!("The GPUI UI thread stopped during the {query}"),
            None => "The GPUI window closed or its UI thread stopped before answering".to_string(),
        })),
    }
}

/// Repaint `window` after a change made outside its render.
fn refresh_view(window: &mut gpui::Window, cx: &mut gpui::Context<SoloView>) {
    cx.notify();
    window.refresh();
    // An occluded window has no display link, so GPUI would not paint this
    // change until it becomes visible. Ask AppKit to display it, as GPUI does
    // before a reveal, so painted bounds and text stay current behind other
    // windows.
    #[cfg(target_os = "macos")]
    if !window.is_visible() {
        request_appkit_display(window);
    }
}

#[cfg(ui_thread)]
fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

/// The main GPUI renderer exposed to Node.js.
#[napi]
pub struct SoloRenderer {
    event_callback: Mutex<Option<Arc<ThreadsafeFunction<EventPayload>>>>,
    tree: Arc<Mutex<RetainedTree>>,
    initialized: Arc<Mutex<bool>>,
    file_dialog_state: Arc<Mutex<crate::file_dialogs::DialogState>>,
    alert_state: Arc<Mutex<crate::file_dialogs::DialogState>>,
    /// Shared with SoloView so napi methods can read the live selection
    /// without an App context. Paint and napi calls can use different threads.
    selection: SharedSelection,
    #[cfg(ui_thread)]
    ui_commands: Mutex<Option<mpsc::UnboundedSender<UiCommand>>>,
}

#[napi]
impl SoloRenderer {
    /// The window `id` is painted in. Resolved here, on the calling thread,
    /// because the tree lives with the renderer, not on the main thread.
    fn window_of(&self, id: u64) -> WindowTarget {
        match self.tree.lock().unwrap().window_root_of(id) {
            Some(root) => WindowTarget::Root(root),
            None => WindowTarget::Main,
        }
    }

    /// The owner of the open context menu, if one is open. Used to route
    /// menu keys and cancels to the window that paints the menu.
    #[cfg(all(not(target_os = "macos"), ui_thread))]
    fn context_menu_owner(&self) -> Option<u64> {
        crate::context_menu_gpui::owner()
    }

    /// `window_of` for an optional element; none means the main window.
    #[cfg(feature = "automation")]
    fn window_of_arg(&self, element_id: Option<f64>) -> Result<WindowTarget> {
        Ok(match element_id {
            Some(id) => self.window_of(to_element_id(id)?),
            None => WindowTarget::Main,
        })
    }

    fn event_callback_for_view(&self) -> Option<EventCallback> {
        self.event_callback.lock().unwrap().clone().map(|tsf| {
            Arc::new(move |payload: EventPayload| {
                tsf.call(Ok(payload), ThreadsafeFunctionCallMode::NonBlocking);
            }) as EventCallback
        })
    }

    #[cfg(ui_thread)]
    fn send_ui_command(&self, command: UiCommand) -> Result<()> {
        self.ui_commands
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| Error::from_reason("GPUI application is not initialized"))?
            .unbounded_send(command)
            .map_err(|_| Error::from_reason("The GPUI UI thread is not running"))
    }

    /// Run `update` against the root view of `target`'s window and return its
    /// result. On macOS this is `update_window_in`, which forwards from the
    /// Worker; elsewhere the closure runs on the `solo-ui` thread. `query`
    /// names the call in the timeout errors there.
    fn query_window<R: Send + 'static>(
        &self,
        target: WindowTarget,
        query: Option<&'static str>,
        update: impl FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>) -> R
            + Send
            + 'static,
    ) -> Result<R> {
        #[cfg(target_os = "macos")]
        {
            let _ = query;
            return update_window_in(target, update);
        }
        #[cfg(ui_thread)]
        {
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::View(
                target,
                Box::new(move |view, window, cx| {
                    response.send(update(view, window, cx)).ok();
                }),
            ))?;
            return wait_ui(receiver, query);
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (target, query, update);
            Err(Error::from_reason("Unsupported operating system"))
        }
    }

    /// Run `update` against the app without a particular window, on the UI
    /// thread off macOS. File dialogs need only the app; they open their own
    /// platform window.
    fn query_app<R: Send + 'static>(
        &self,
        query: &'static str,
        update: impl FnOnce(&mut gpui::App) -> R + Send + 'static,
    ) -> Result<R> {
        #[cfg(target_os = "macos")]
        {
            let _ = query;
            return app_update(update);
        }
        #[cfg(ui_thread)]
        {
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::App(Box::new(move |cx| {
                response.send(update(cx)).ok();
            })))?;
            return wait_ui(receiver, Some(query));
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (query, update);
            Err(Error::from_reason("Unsupported operating system"))
        }
    }

    fn in_window<R: Send + 'static>(
        &self,
        target: WindowTarget,
        update: impl FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>) -> R
            + Send
            + 'static,
    ) -> Result<R> {
        self.query_window(target, None, update)
    }

    /// `in_window` for a call with no result: off macOS it is queued, and the
    /// JS thread does not wait for the UI thread.
    fn post_to_window(
        &self,
        target: WindowTarget,
        update: impl FnOnce(&mut SoloView, &mut gpui::Window, &mut gpui::Context<SoloView>)
            + Send
            + 'static,
    ) -> Result<()> {
        #[cfg(target_os = "macos")]
        return update_window_in(target, update);

        #[cfg(ui_thread)]
        {
            return self.send_ui_command(UiCommand::View(target, Box::new(update)));
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (target, update);
            Err(Error::from_reason("Unsupported operating system"))
        }
    }

    /// Run `f` against the window on the GPUI UI thread and wait for its
    /// result; the counterpart of macOS `on_main`.
    #[cfg(all(not(target_os = "macos"), feature = "automation"))]
    fn on_ui<T: Send + 'static>(
        &self,
        f: impl FnOnce(gpui::AnyView, &mut gpui::Window, &mut gpui::App) -> T + Send + 'static,
    ) -> Result<T> {
        #[cfg(ui_thread)]
        {
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::Window(
                WindowTarget::Main,
                Box::new(move |root, window, cx| {
                    response.send(f(root, window, cx)).ok();
                }),
            ))?;
            return wait_ui(receiver, None);
        }
        #[cfg(not(ui_thread))]
        {
            let _ = f;
            Err(Error::from_reason("Unsupported operating system"))
        }
    }

    /// Run `f` on the thread that paints. Paint-time registries (painted
    /// bounds and text) are its thread-locals, so reading them from the JS
    /// thread would see empty copies.
    #[cfg(feature = "automation")]
    fn on_paint_thread<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        #[cfg(target_os = "macos")]
        {
            if worker_main::must_forward() {
                return on_main(move || Ok(f()));
            }
            return Ok(f());
        }
        #[cfg(not(target_os = "macos"))]
        self.on_ui(move |_, _, _| f())
    }

    /// Dispatch input to `target`'s window and wait. The root view is not
    /// leased: dispatch can synchronously draw and render it.
    #[cfg(feature = "automation")]
    fn input_in_window<R: Send + 'static>(
        &self,
        target: WindowTarget,
        dispatch: impl FnOnce(&mut gpui::Window, &mut gpui::App) -> R + Send + 'static,
    ) -> Result<R> {
        #[cfg(target_os = "macos")]
        return update_window_for_input(target, dispatch);

        #[cfg(not(target_os = "macos"))]
        {
            #[cfg(ui_thread)]
            {
                let (response, receiver) = sync_channel(1);
                self.send_ui_command(UiCommand::Window(
                    target,
                    Box::new(move |_, window, cx| {
                        response.send(dispatch(window, cx)).ok();
                    }),
                ))?;
                return wait_ui(receiver, None);
            }
            #[cfg(not(ui_thread))]
            {
                let _ = (target, dispatch);
                Err(Error::from_reason("Unsupported operating system"))
            }
        }
    }

    /// `input_in_window` without waiting off macOS.
    #[cfg(feature = "automation")]
    fn post_input(
        &self,
        target: WindowTarget,
        dispatch: impl FnOnce(&mut gpui::Window, &mut gpui::App) + Send + 'static,
    ) -> Result<()> {
        #[cfg(target_os = "macos")]
        return update_window_for_input(target, dispatch);

        #[cfg(ui_thread)]
        {
            return self.send_ui_command(UiCommand::Window(
                target,
                Box::new(move |_, window, cx| dispatch(window, cx)),
            ));
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (target, dispatch);
            Err(Error::from_reason("Unsupported operating system"))
        }
    }

    /// Repaint the windows in `dirty`.
    fn invalidate(&self, dirty: DirtyWindows) -> Result<()> {
        #[cfg(target_os = "macos")]
        return invalidate_windows(dirty);

        #[cfg(ui_thread)]
        {
            if dirty.is_empty() {
                return Ok(());
            }
            return self.send_ui_command(UiCommand::Invalidate(dirty));
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = dirty;
            Err(Error::from_reason(
                "The production Solo renderer does not support this operating system",
            ))
        }
    }

    /// Repaint every window, for changes outside the tree.
    fn request_invalidate(&self) -> Result<()> {
        let all = self.tree.lock().unwrap().all_windows();
        self.invalidate(all)
    }

    #[napi(constructor)]
    pub fn new(event_callback: Option<ThreadsafeFunction<EventPayload>>) -> Self {
        let _ = env_logger::try_init();
        Self {
            event_callback: Mutex::new(event_callback.map(Arc::new)),
            tree: Arc::new(Mutex::new(RetainedTree::new())),
            initialized: Arc::new(Mutex::new(false)),
            file_dialog_state: Arc::new(Mutex::new(Default::default())),
            alert_state: Arc::new(Mutex::new(Default::default())),
            selection: SharedSelection::default(),
            #[cfg(ui_thread)]
            ui_commands: Mutex::new(None),
        }
    }

    /// Initialize GPUI using the native event-loop architecture for this OS.
    #[napi]
    pub fn init(&self, options: Option<WindowOptions>) -> Result<()> {
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = options;
            return Err(Error::from_reason(
                "The production Solo renderer does not support this operating system",
            ));
        }

        #[cfg(target_os = "macos")]
        {
            if !worker_main::enabled() {
                return Err(Error::from_reason(
                    "On macOS, Solo apps run in a Worker started by the bootstrap that \
                     @solo/solid/vite generates. Build with Vite and run the built entry with Bun.",
                ));
            }
            return self.init_worker_mode(options);
        }

        #[cfg(ui_thread)]
        return self.init_threaded(options);
    }

    /// Open the window on the worker-mode main loop. Startup errors return
    /// here, so the Worker's `init()` throws.
    #[cfg(target_os = "macos")]
    fn init_worker_mode(&self, options: Option<WindowOptions>) -> Result<()> {
        let options = options.unwrap_or_default();
        validate_window_options(&options)?;
        if *self.initialized.lock().unwrap() {
            return Err(Error::from_reason("Renderer is already initialized"));
        }
        let title = options.title.clone().unwrap_or_else(|| "Solo".to_string());
        let config = MacWindowConfig {
            options,
            tree: self.tree.clone(),
            callback: self.event_callback_for_view(),
            selection: self.selection.clone(),
        };
        on_main(move || {
            if MAC_APPLICATION.with(|state| state.borrow().is_some()) {
                if worker_main::reload_enabled() {
                    return app_update(|cx| reattach_macos_application(config, cx))?;
                }
                return Err(Error::from_reason(
                    "A GPUI application already exists in this process",
                ));
            }
            let quit_mode = quit_mode_for_options(&config.options);
            let activate = activates_on_open(&config.options);
            let screen = config.options.screen.clone();
            MAC_APPLICATION.with(|state| {
                *state.borrow_mut() = Some(MacApplicationState {
                    window: config,
                    menu_bar: None,
                    subscriptions: Vec::new(),
                    appearance_token: None,
                    last_appearance: "light".to_string(),
                    window_closed: false,
                });
            });
            let launched = app_update(|cx| -> Result<()> {
                crate::screens::display_for(screen.as_deref(), cx)?;
                cx.set_quit_mode(quit_mode);
                open_macos_window(cx)?;
                if activate {
                    cx.activate(true);
                }
                register_macos_lifecycle(cx);
                create_macos_menu_bar(&title)
            })
            .and_then(|launched| launched);
            if launched.is_err() {
                MAC_APPLICATION.with(|state| state.borrow_mut().take());
            }
            launched
        })?;
        // URLs that launched the app, or arrived while a `solo dev` reload
        // swapped Workers. Queued behind init, so the JS side has finished
        // `init` before they arrive.
        on_main_async(crate::open_urls::deliver_pending)?;
        on_main_async(crate::notifications::deliver_pending)?;
        *self.initialized.lock().unwrap() = true;
        Ok(())
    }

    #[cfg(ui_thread)]
    fn init_threaded(&self, options: Option<WindowOptions>) -> Result<()> {
        let options = options.unwrap_or_default();
        validate_window_options(&options)?;
        let activate = activates_on_open(&options);
        if *self.initialized.lock().unwrap() {
            return Err(Error::from_reason("Renderer is already initialized"));
        }
        // A second launch forwards its URLs and paths to the running app and
        // exits, so there is never more than one window per app.
        if !crate::open_urls::claim_single_instance()? {
            std::process::exit(0);
        }

        let title = options.title.clone().unwrap_or_else(|| "Solo".to_string());
        if let Some(app_id) = options.app_id.as_deref() {
            set_current_app_id(app_id);
        }
        let window_options = options.clone();
        let tree = self.tree.clone();
        let selection = self.selection.clone();
        let callback = self.event_callback_for_view();
        *UI_EVENT_CALLBACK.lock().unwrap() = callback.clone();
        // `showWindow` reopens this window after it closed, from the latest
        // retained tree, so the UI thread keeps its options and view inputs.
        let application = UiApplication {
            options: options.clone(),
            tree: tree.clone(),
            callback: callback.clone(),
            selection: selection.clone(),
            appearance_token: None,
            last_appearance: "light".to_string(),
        };
        let (command_sender, command_receiver) = mpsc::unbounded();
        install_ui_commands(command_sender.clone());
        let (startup_sender, startup_receiver) = sync_channel(1);
        let exit_startup_sender = startup_sender.clone();

        std::thread::Builder::new()
            .name("solo-ui".to_string())
            .spawn(move || {
                // Set once the loop is up and the window is open; until then a
                // return from `run` is an initialization failure, not a quit.
                let loop_started = std::rc::Rc::new(std::cell::Cell::new(false));
                let started = loop_started.clone();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let platform = gpui_platform::current_platform(false);
                    install_ui_platform(platform.clone());
                    gpui::Application::with_platform(platform).run(move |cx| {
                        init_key_bindings(cx);
                        crate::custom_elements::input::init(cx);
                        crate::text::measure::init(cx);
                        // Element-0 keyboard-layout events; see application.rs.
                        crate::application::observe(cx);
                        crate::screens::observe(cx);
                        crate::notifications::observe(cx);
                        let app_id = window_options.app_id.as_deref().unwrap_or("dev.solo.app");
                        let app_name = window_options.app_name.as_deref().unwrap_or(&title);
                        cx.set_app_identity(app_id, app_name);
                        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                        crate::notifications::linux::set_app_name(app_name);
                        // Linux's PlatformWindow has no native prompts, and
                        // gpui's fallback ignores Enter/Escape.
                        cx.set_prompt_builder(crate::prompt::renderer);
                        UI_APPLICATION.with(|state| *state.borrow_mut() = Some(application));
                        register_ui_lifecycle(cx);
                        let opened = match open_window_in_app(
                            None,
                            tree,
                            callback.clone(),
                            selection,
                            title.clone(),
                            &window_options,
                            None,
                            cx,
                        ) {
                            Ok(opened) => opened,
                            Err(error) => {
                                startup_sender.send(Err(error.reason.clone())).ok();
                                cx.quit();
                                return;
                            }
                        };
                        let initial_window = match opened {
                            OpenedUiWindow::New(window) | OpenedUiWindow::Tab(window) => window,
                        };
                        if let Ok(appearance) = initial_window.update(cx, |_view, window, _cx| {
                            crate::system_appearance::normalized_appearance(window.appearance())
                                .to_string()
                        }) {
                            UI_APPLICATION.with(|state| {
                                if let Some(state) = state.borrow_mut().as_mut() {
                                    state.last_appearance = appearance;
                                }
                            });
                        }
                        // A `menuBar` app outlives its windows, so it quits
                        // only when asked, and `showWindow` (or the status
                        // item's Open) brings the window back.
                        cx.set_quit_mode(quit_mode_for_options(&window_options));
                        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
                        if let Err(error) =
                            create_ui_menu_bar(&window_options, &title, callback)
                        {
                            startup_sender.send(Err(error.reason.clone())).ok();
                            cx.quit();
                            return;
                        }

                        cx.spawn(async move |cx| {
                            run_ui_commands(command_receiver, cx).await;
                        })
                        .detach();
                        if activate {
                            cx.activate(true);
                        }
                        started.set(true);
                        finish_open_ui_window(opened, &window_options, Some(startup_sender), cx);
                    });
                }));

                let error = match result {
                    // The loop only returns when something quit the app.
                    Ok(()) if loop_started.get() => exit_after_quit(),
                    Ok(()) => {
                        "The GPUI event loop exited before initialization completed".to_string()
                    }
                    Err(payload) => format!(
                        "The GPUI UI thread panicked during initialization: {}",
                        panic_message(payload)
                    ),
                };
                exit_startup_sender.try_send(Err(error)).ok();
            })
            .map_err(|error| {
                Error::from_reason(format!("Failed to spawn the GPUI UI thread: {error}"))
            })?;

        startup_receiver
            .recv()
            .map_err(|_| Error::from_reason("The GPUI UI thread stopped during initialization"))?
            .map_err(Error::from_reason)?;

        *self.ui_commands.lock().unwrap() = Some(command_sender);
        *self.initialized.lock().unwrap() = true;
        // The callback stays: `openWindow` builds a view per window, and every
        // one of them emits through this renderer's callback.
        // URLs that launched the app are queued behind init, so the JS side
        // has finished `init` before they arrive.
        crate::open_urls::deliver_pending();
        crate::notifications::deliver_pending();
        Ok(())
    }

    // ── Mutation API ─────────────────────────────────────────────────

    /// Signal that a batch of mutations is complete. Triggers re-render.
    #[napi]
    pub fn commit_mutations(&self) -> Result<()> {
        let dirty = self.tree.lock().unwrap().take_dirty_windows();
        self.invalidate(dirty)
    }

    /// Apply a batch of mutations in a single FFI call.
    ///
    /// Accepts a JSON array of mutation tuples. Each tuple is an array where
    /// the first element is the operation name (string) and remaining elements
    /// are the arguments:
    ///
    ///   ["createElement",    id, "type"]
    ///   ["destroyElement",   id]
    ///   ["appendChild",      parentId, childId]
    ///   ["removeChild",      parentId, childId]
    ///   ["insertBefore",     parentId, childId, beforeId]
    ///   ["setStyle",         id, { ...style } | "{styleJson}"]
    ///   ["setText",          id, "content"]
    ///   ["setEventListener", id, "eventType", true|false]
    ///   ["setRoot",          id]
    ///   ["setCustomProp",      id, "key", value | "{valueJson}"]
    ///   ["setCustomPropValue", id, "key", value]
    ///
    /// Returns accumulated destroyed IDs from all destroyElement ops.
    /// Acquires the tree mutex ONCE for the entire batch.
    #[napi]
    pub fn apply_batch(&self, json: String) -> Result<Vec<f64>> {
        let ops = parse_batch(&json)?;
        let (destroyed, dirty) = {
            let mut tree = self.tree.lock().unwrap();
            let destroyed = apply_batch_to_tree(&mut tree, ops);
            (destroyed, tree.take_dirty_windows())
        };
        self.invalidate(dirty)?;
        Ok(destroyed)
    }

    #[napi]
    pub fn is_initialized(&self) -> bool {
        *self.initialized.lock().unwrap()
    }

    /// Open another window painting the subtree under `root_id`, a parentless
    /// element already created through the mutation API. Its `windowId` is
    /// `root_id`. When it closes, `root_id` receives a `windowClosed` event.
    #[napi]
    pub fn open_window(&self, root_id: f64, options: Option<WindowOptions>) -> Result<()> {
        let root = to_element_id(root_id)?;
        let options = options.unwrap_or_default();
        if options.menu_bar.is_some() {
            return Err(Error::from_reason(
                "menuBar is an application option; set it on the main window",
            ));
        }
        validate_window_options(&options)?;
        if !*self.initialized.lock().unwrap() {
            return Err(Error::from_reason(
                "Renderer is not initialized. Call init() first.",
            ));
        }
        #[cfg(target_os = "macos")]
        {
            self.tree
                .lock()
                .unwrap()
                .add_window_root(root)
                .map_err(Error::from_reason)?;
            let opened = open_secondary_window(root, options);
            if opened.is_err() {
                self.tree.lock().unwrap().window_roots.retain(|id| *id != root);
            }
            return opened;
        }

        #[cfg(ui_thread)]
        {
            self.tree
                .lock()
                .unwrap()
                .add_window_root(root)
                .map_err(Error::from_reason)?;
            let tree = self.tree.clone();
            let callback = self.event_callback_for_view();
            let selection = self.selection.clone();
            let title = options.title.clone().unwrap_or_else(|| "Solo".to_string());
            // One automation clock for the whole app: windows opened later
            // share the clock the main window already uses.
            let clock = self
                .query_window(WindowTarget::Main, Some("opening a window"), |view, _, _| {
                    view.clock.clone()
                })
                .ok();
            let (response, receiver) = sync_channel(1);
            let sent = self.send_ui_command(UiCommand::App(Box::new(move |cx| {
                match open_window_in_app(
                    Some(root), tree, callback, selection, title, &options, clock, cx,
                ) {
                    Ok(opened) => finish_open_ui_window(opened, &options, Some(response), cx),
                    Err(error) => {
                        response.send(Err(error.reason.clone())).ok();
                    }
                }
            })));
            let opened = sent
                .and_then(|()| wait_ui(receiver, Some("opening a window")))
                .and_then(|result| result.map_err(Error::from_reason));
            if opened.is_err() {
                self.tree.lock().unwrap().window_roots.retain(|id| *id != root);
            }
            return opened;
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (root, options);
            Err(Error::from_reason("Multiple windows are supported only on macOS, Linux and Windows"))
        }
    }

    /// Reopen a closed background window or activate the existing window.
    /// With `window_id`, activate that window opened with `openWindow`.
    #[napi]
    pub fn show_window(&self, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return match WindowTarget::from_arg(window_id)? {
            WindowTarget::Main => show_macos_window(),
            WindowTarget::Root(root) => activate_secondary_window(root),
        };

        #[cfg(ui_thread)]
        {
            let target = WindowTarget::from_arg(window_id)?;
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::App(Box::new(move |cx| {
                let open = UI_WINDOWS.with(|windows| windows.borrow().handle(target).ok());
                if let Some(window) = open {
                    if let WindowTarget::Root(root) = target {
                        let _ = window.update(cx, |view, window, cx| {
                            if view.tab().root != Some(root) {
                                view.activate_tab(root);
                                refresh_view(window, cx);
                            }
                        });
                    }
                    match activate_ui_window(window, cx, Some(response.clone())) {
                        Ok(()) => {
                            cx.activate(true);
                            return;
                        }
                        Err(_) if matches!(target, WindowTarget::Main) => {
                            UI_WINDOWS.with(|windows| windows.borrow_mut().main = None);
                        }
                        Err(error) => {
                            response.send(Err(error.reason.clone())).ok();
                            return;
                        }
                    }
                }
                match target {
                    WindowTarget::Root(root) => {
                        response.send(Err(format!("Window {root} is not open"))).ok();
                    }
                    WindowTarget::Main => {
                        if let Err(error) = reopen_main_window(cx, Some(response.clone())) {
                            response.send(Err(error.reason.clone())).ok();
                        }
                    }
                }
            })))?;
            let shown: std::result::Result<(), String> =
                wait_ui(receiver, Some("showing the window"))?;
            return shown.map_err(Error::from_reason);
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Background window lifecycle is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Close the main window, or the window `window_id`. Background
    /// applications keep running.
    #[napi]
    pub fn close_window(&self, window_id: Option<f64>) -> Result<()> {
        let target = WindowTarget::from_arg(window_id)?;
        #[cfg(target_os = "macos")]
        {
            if worker_main::must_forward() {
                return on_main(move || close_macos_window(target));
            }
            return close_macos_window(target);
        }

        #[cfg(ui_thread)]
        {
            // A window in a tab strip closes its tab; the last one closes the
            // native window.
            return self.query_window(target, Some("closing the window"), {
                move |view, window, cx| {
                    match (view::tab_root(target), view.tabs.len()) {
                        (Some(root), tabs) if tabs > 1 => close_tab_on_ui(view, root, window, cx),
                        _ => window.remove_window(),
                    }
                }
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = target;
            Err(Error::from_reason(
                "Background window lifecycle is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Opt the main window, or the window `window_id`, in or out of close
    /// requests: while guarded, its close button leaves it open and emits
    /// `windowCloseRequested`. `closeWindow` always closes.
    #[napi]
    pub fn set_window_close_guard(&self, guarded: bool, window_id: Option<f64>) -> Result<()> {
        let target = WindowTarget::from_arg(window_id)?;
        #[cfg(any(target_os = "macos", ui_thread))]
        return self.query_window(target, Some("setting the window close guard"), {
            move |view, _window, _cx| view.tab_for_mut(target).close_guarded = guarded
        });

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (guarded, target);
            Err(Error::from_reason(
                "Close requests are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Ask to close the main window, or the window `window_id`, as its close
    /// button does: a guarded window stays open and emits
    /// `windowCloseRequested`; any other closes.
    #[napi]
    pub fn request_window_close(&self, window_id: Option<f64>) -> Result<()> {
        let target = WindowTarget::from_arg(window_id)?;
        #[cfg(target_os = "macos")]
        {
            if worker_main::must_forward() {
                return on_main(move || request_macos_window_close(target));
            }
            return request_macos_window_close(target);
        }

        #[cfg(ui_thread)]
        {
            // As on macOS, a guarded window stays open and asks; any other
            // closes through `closeWindow`'s path, so a tab closes its tab.
            let close = self.query_window(
                target,
                Some("requesting the window close"),
                move |view, window, cx| {
                    // A request for one tab replaces a window-level close the
                    // window's ✕ may have left pending, as the strip's ✕ does:
                    // otherwise confirming it (Ctrl+W after declining the
                    // window close) would close the whole window.
                    view.clear_pending_close();
                    if !view.tab_for(target).close_guarded {
                        return true;
                    }
                    view.request_close(target);
                    refresh_view(window, cx);
                    false
                },
            )?;
            if close {
                return self.close_window(window_id);
            }
            return Ok(());
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = target;
            Err(Error::from_reason(
                "Close requests are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// The close handler of the main window, or of the window `window_id`,
    /// kept it open. On Linux the window's close button asks every guarded
    /// tab and closes the whole window once the last of them closes; a
    /// declined tab drops that, so closing it later closes only the tab.
    /// AppKit asks each window on its own, so macOS has nothing to drop.
    #[napi]
    pub fn decline_window_close(&self, window_id: Option<f64>) -> Result<()> {
        let target = WindowTarget::from_arg(window_id)?;
        #[cfg(ui_thread)]
        return self.query_window(target, Some("declining the window close"), {
            |view, _window, _cx| view.clear_pending_close()
        });

        #[cfg(not(ui_thread))]
        {
            let _ = target;
            Ok(())
        }
    }

    /// Enter or leave the standard macOS zoomed state. AppKit owns the saved
    /// normal frame, so restoring uses exactly the platform's previous frame.
    #[napi]
    pub fn set_window_maximized(&self, maximized: bool, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        // AppKit runs the zoom animation before returning, and GPUI drops the
        // moves and resizes it reports while the app is borrowed.
        return with_appkit_window(WindowTarget::from_arg(window_id)?, move |window| {
            if should_toggle_window_zoom(window.isZoomed(), maximized) {
                window.zoom(None);
            }
            Ok(())
        });

        #[cfg(all(target_os = "windows", ui_thread))]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("setting the maximized window state"),
            move |_view, window, _cx| {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                #[link(name = "user32")]
                extern "system" {
                    fn ShowWindow(hWnd: isize, nCmdShow: i32) -> i32;
                }
                const SW_RESTORE: i32 = 9;
                const SW_MAXIMIZE: i32 = 3;
                if let Ok(handle) = window.window_handle() {
                    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                        let hwnd = handle.hwnd.get();
                        let cmd = if maximized { SW_MAXIMIZE } else { SW_RESTORE };
                        unsafe {
                            ShowWindow(hwnd, cmd);
                        }
                        return;
                    }
                }
                if window.is_maximized() != maximized {
                    window.zoom_window();
                }
            },
        );

        #[cfg(all(not(target_os = "macos"), not(target_os = "windows"), ui_thread))]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("setting the maximized window state"),
            move |_view, window, _cx| {
                if window.is_maximized() != maximized {
                    window.zoom_window();
                }
            },
        );

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = (maximized, window_id);
            Err(Error::from_reason(
                "Maximized window state is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Read AppKit's live zoomed state, including native zoom-button changes.
    #[napi]
    pub fn is_window_maximized(&self, window_id: Option<f64>) -> Result<bool> {
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, move |_view, window, _cx| {
            Ok(appkit_window(window)?.isZoomed())
        })?;

        #[cfg(all(target_os = "windows", ui_thread))]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("reading the maximized window state"),
            move |_view, window, _cx| {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                #[link(name = "user32")]
                extern "system" {
                    fn IsZoomed(hWnd: isize) -> i32;
                }
                if let Ok(handle) = window.window_handle() {
                    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                        let hwnd = handle.hwnd.get();
                        return unsafe { IsZoomed(hwnd) != 0 };
                    }
                }
                window.is_maximized()
            },
        );

        #[cfg(all(not(target_os = "macos"), not(target_os = "windows"), ui_thread))]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("reading the maximized window state"),
            |_view, window, _cx| window.is_maximized(),
        );

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Maximized window state is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Opt the app in or out of quit requests: while guarded, a user's request
    /// to quit leaves it running and emits `quitRequested` on element 0.
    /// `quitApplication` always quits.
    #[napi]
    pub fn set_quit_guard(&self, guarded: bool) -> Result<()> {
        #[cfg(any(target_os = "macos", ui_thread))]
        {
            QUIT_GUARDED.store(guarded, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = guarded;
            Err(Error::from_reason(
                "Quit requests are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Explicitly terminate the application, including background apps.
    #[napi]
    pub fn quit_application(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        return quit_macos_application();

        #[cfg(ui_thread)]
        {
            self.query_app("quitting the application", |cx| cx.quit())?;
            return Ok(());
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        Err(Error::from_reason(
            "Explicit application quit is supported only on macOS, Linux and Windows",
        ))
    }

    /// Content size of the main window, or of the window `window_id`, in
    /// logical pixels.
    #[napi]
    pub fn get_window_size(&self, window_id: Option<f64>) -> Result<WindowSize> {
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, |_view, window, _cx| {
            window_size(window)
        });

        #[cfg(ui_thread)]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("reading the window size"),
            |_view, window, _cx| window_size(window),
        );

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Reading the window size is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Where the main window, or the window `window_id`, is: values the
    /// window options take to reopen it there.
    #[napi]
    pub fn get_window_placement(&self, window_id: Option<f64>) -> Result<WindowPlacement> {
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, |view, window, cx| {
            view.window_placement(window, cx)
        });

        #[cfg(ui_thread)]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("reading the window placement"),
            |view, window, cx| view.window_placement(window, cx),
        );

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Reading the window placement is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Enter or leave native fullscreen on the main window, or the window
    /// `window_id`. The transition is animated.
    #[napi]
    pub fn set_window_fullscreen(&self, fullscreen: bool, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return with_appkit_window(WindowTarget::from_arg(window_id)?, move |window| {
            set_appkit_fullscreen(window, fullscreen);
            Ok(())
        });

        #[cfg(ui_thread)]
        {
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::View(
                WindowTarget::from_arg(window_id)?,
                Box::new(move |_view, window, cx| {
                    if window.is_fullscreen() != fullscreen {
                        window.toggle_fullscreen();
                    }
                    // Windows toggles in a task on the UI thread, which runs
                    // its tasks in order. Answering from the next task means
                    // a read that follows sees the new state, and a second
                    // call does not toggle back.
                    cx.spawn(async move |_, _| {
                        response.send(()).ok();
                    })
                    .detach();
                }),
            ))?;
            return wait_ui(receiver, Some("setting the fullscreen window state"));
        }

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = (fullscreen, window_id);
            Err(Error::from_reason(
                "Fullscreen windows are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Read whether the window is in native fullscreen.
    #[napi]
    pub fn is_window_fullscreen(&self, window_id: Option<f64>) -> Result<bool> {
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, |_view, window, _cx| {
            window.is_fullscreen()
        });

        #[cfg(ui_thread)]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("reading the fullscreen window state"),
            |_view, window, _cx| window.is_fullscreen(),
        );

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Fullscreen windows are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Minimize the window into the Dock.
    #[napi]
    pub fn minimize_window(&self, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return with_appkit_window(WindowTarget::from_arg(window_id)?, |window| {
            window.miniaturize(None);
            Ok(())
        });

        #[cfg(ui_thread)]
        return self.query_window(
            WindowTarget::from_arg(window_id)?,
            Some("minimizing the window"),
            |_view, window, _cx| window.minimize_window(),
        );

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Minimizing windows is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Change the window's background: `"opaque"`, `"transparent"` or
    /// `"blurred"`, as the `windowBackground` option.
    #[napi]
    pub fn set_window_background(&self, background: String, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            let appearance = window_background_appearance(&background)?;
            return update_window_in(WindowTarget::from_arg(window_id)?, move |_view, window, _cx| {
                window.set_background_appearance(appearance)
            });
        }

        #[cfg(ui_thread)]
        {
            let appearance = window_background_appearance(&background)?;
            return self.query_window(
                WindowTarget::from_arg(window_id)?,
                Some("setting the window background"),
                move |_view, window, _cx| window.set_background_appearance(appearance),
            );
        }

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = (background, window_id);
            Err(Error::from_reason(
                "Changing the window background is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Resize the window's content to `width` × `height` logical pixels, the
    /// size `getWindowSize` reports.
    #[napi]
    pub fn resize_window(&self, width: f64, height: f64, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return with_appkit_window(WindowTarget::from_arg(window_id)?, move |window| {
            resize_appkit_window(window, width, height)
        });

        #[cfg(all(target_os = "windows", ui_thread))]
        {
            let size = validated_window_size(width, height)?;
            let frame = self.query_window(
                WindowTarget::from_arg(window_id)?,
                Some("resizing the window"),
                move |_view, window, _cx| {
                    let frame = win32_frame_for_content(window, size);
                    if frame.is_none() {
                        window.resize(size);
                    }
                    frame
                },
            )?;
            if let Some(frame) = frame {
                resize_win32_window(frame)?;
            }
            return Ok(());
        }

        #[cfg(all(not(target_os = "windows"), ui_thread))]
        {
            let size = validated_window_size(width, height)?;
            return self.query_window(
                WindowTarget::from_arg(window_id)?,
                Some("resizing the window"),
                move |_view, window, _cx| window.resize(size),
            );
        }

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        {
            let _ = (width, height, window_id);
            Err(Error::from_reason(
                "Resizing windows is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Set the identifier that lets windows sharing it merge into tabs, or
    /// clear it with `None`. AppKit then switches automatic window tabbing on
    /// (set) or off (clear) for the whole process; on Linux the identifier
    /// decides which windows join this one's tab strip, and the tabs it already
    /// has stay (see docs/multiple-windows.md).
    #[napi]
    pub fn set_window_tabbing_identifier(
        &self,
        identifier: Option<String>,
        window_id: Option<f64>,
    ) -> Result<()> {
        let target = WindowTarget::from_arg(window_id)?;
        #[cfg(target_os = "macos")]
        return update_window_in(target, move |_view, window, _cx| {
            window.set_tabbing_identifier(identifier)
        });

        #[cfg(ui_thread)]
        {
            // The main window paints the app's own tree and cannot take part
            // in the tab strip; saying so beats a silent no-op.
            if matches!(target, WindowTarget::Main) && identifier.is_some() {
                return Err(Error::from_reason(
                    "The main window cannot host window tabs on Linux or Windows; set the identifier on a window opened with openWindow()",
                ));
            }
            return self.query_app("setting the window tabbing identifier", move |_cx| {
                UI_WINDOWS.with(|windows| windows.borrow_mut().set_identifier(target, identifier));
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (identifier, target);
            Err(Error::from_reason(
                "Window tabs are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// The window's tabbing identifier. AppKit reports its own default for a
    /// window without one; Linux reports an empty string.
    #[napi]
    pub fn get_window_tabbing_identifier(&self, window_id: Option<f64>) -> Result<String> {
        let target = WindowTarget::from_arg(window_id)?;
        #[cfg(target_os = "macos")]
        return with_appkit_window(target, |window| {
            Ok(window.tabbingIdentifier().to_string())
        });

        #[cfg(ui_thread)]
        {
            return self.query_app("reading the window tabbing identifier", move |_cx| {
                UI_WINDOWS.with(|windows| windows.borrow().identifier(target))
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = target;
            Err(Error::from_reason(
                "Window tabs are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Show or hide the tab overview (Show All Tabs) for the window's tabs.
    /// Linux draws the tab strip in the window, so there is no overview.
    #[napi]
    pub fn toggle_window_tab_overview(&self, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return with_appkit_window(WindowTarget::from_arg(window_id)?, |window| {
            window.toggleTabOverview(None);
            Ok(())
        });

        #[cfg(not(target_os = "macos"))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "The tab overview is macOS-only; on Linux and Windows the tabs are the window's tab strip",
            ))
        }
    }

    /// Open the Emoji & Symbols picker (the Character Viewer) for the window.
    /// AppKit inserts the picked character into the focused text input.
    #[napi]
    pub fn show_character_palette(&self, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, |_view, window, _cx| {
            window.show_character_palette()
        });

        // GPUI's Linux windows have no character palette and do nothing.
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "The character palette is supported only on macOS",
            ))
        }
    }

    /// Mark the window's document as having unsaved changes (the dot in the
    /// close button) or as saved.
    ///
    /// macOS draws the dot; Linux has no window property or protocol field for
    /// it, so the title gains a `*` marker instead (`SoloView::native_title`).
    #[napi]
    pub fn set_window_document_edited(&self, edited: bool, window_id: Option<f64>) -> Result<()> {
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, move |_view, window, _cx| {
            window.set_window_edited(edited)
        });

        #[cfg(ui_thread)]
        {
            let target = WindowTarget::from_arg(window_id)?;
            return self.post_to_window(target, move |view, window, cx| {
                view.tab_for_mut(target).document_edited = edited;
                refresh_view(window, cx);
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (edited, window_id);
            Err(Error::from_reason(
                "Document windows are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Show the file the window edits in its title bar, with its icon and
    /// path menu, or clear it with `None`. The path must be absolute.
    ///
    /// Off macOS the path is only kept and read back: no window protocol
    /// carries it to the window manager.
    #[napi]
    pub fn set_window_document_path(&self, path: Option<String>, window_id: Option<f64>) -> Result<()> {
        let path = document_path(path)?;
        #[cfg(target_os = "macos")]
        return update_window_in(WindowTarget::from_arg(window_id)?, move |_view, window, _cx| {
            window.set_document_path(path.as_deref())
        });

        #[cfg(ui_thread)]
        {
            let target = WindowTarget::from_arg(window_id)?;
            let path = path.map(|path| path.to_string_lossy().into_owned());
            return self.post_to_window(target, move |view, _window, _cx| {
                view.tab_for_mut(target).document_path = path;
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (path, window_id);
            Err(Error::from_reason(
                "Document windows are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Whether the window's document is marked as edited.
    #[napi]
    pub fn is_window_document_edited(&self, window_id: Option<f64>) -> Result<bool> {
        #[cfg(target_os = "macos")]
        return with_appkit_window(WindowTarget::from_arg(window_id)?, |window| {
            Ok(window.isDocumentEdited())
        });

        #[cfg(ui_thread)]
        {
            let target = WindowTarget::from_arg(window_id)?;
            return self.query_window(target, Some("the document edited state"), {
                move |view, _window, _cx| view.tab_for(target).document_edited
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Document windows are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// The file the window edits, `None` when unset.
    #[napi]
    pub fn get_window_document_path(&self, window_id: Option<f64>) -> Result<Option<String>> {
        #[cfg(target_os = "macos")]
        return with_appkit_window(WindowTarget::from_arg(window_id)?, |window| {
            Ok(represented_filename(window))
        });

        #[cfg(ui_thread)]
        {
            let target = WindowTarget::from_arg(window_id)?;
            return self.query_window(target, Some("the document path"), {
                move |view, _window, _cx| view.tab_for(target).document_path.clone()
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = window_id;
            Err(Error::from_reason(
                "Document windows are supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Replace application commands atomically. Linux has no global menu bar,
    /// so the commands are reachable through their shortcuts there; the menu
    /// names still validate, which keeps one app definition portable.
    #[napi]
    pub fn set_application_commands(&self, json: String) -> Result<()> {
        #[cfg(any(target_os = "macos", ui_thread))]
        {
            let commands = crate::application_commands::parse_application_commands(&json)?;
            #[cfg(target_os = "macos")]
            {
                return update_window(move |view, window, cx| {
                    // init transfers callback ownership into SoloView and clears
                    // the constructor slot. Reuse the live view's callback.
                    crate::application_commands::replace_application_commands(
                        commands,
                        view.event_callback.clone(),
                        cx,
                    )?;
                    window.refresh();
                    Ok(())
                })?;
            }
            #[cfg(ui_thread)]
            {
                return self.query_window(
                    WindowTarget::Main,
                    Some("application commands"),
                    move |view, window, cx| {
                        crate::application_commands::replace_application_commands(
                            commands,
                            view.event_callback.clone(),
                            cx,
                        )?;
                        window.refresh();
                        Ok(())
                    },
                )?;
            }
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = json;
            Err(Error::from_reason(
                "Application commands are not supported on this operating system",
            ))
        }
    }

    /// Replace the macOS status-item presentation, or restore the initial
    /// icon, tooltip, and built-in Open/Quit menu when passed null.
    #[napi]
    pub fn set_menu_bar(&self, json: Option<String>) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            return set_macos_menu_bar(json);
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
        {
            let callback = self.event_callback_for_view();
            let updated: std::result::Result<(), String> = self.query_app(
                "configuring the menu bar",
                move |_cx| {
                    MENU_BAR.with(|slot| {
                        let mut slot = slot.borrow_mut();
                        match slot.as_mut() {
                            Some(menu_bar) => menu_bar
                                .update(json.as_deref(), callback)
                                .map_err(|error| error.reason.clone()),
                            None => Err(
                                "The application was not created with menuBar options".to_string()
                            ),
                        }
                    })
                },
            )?;
            return updated.map_err(Error::from_reason);
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd", target_os = "windows")))]
        {
            let _ = json;
            Err(Error::from_reason(
                "Menu-bar configuration is supported only on macOS, Linux and Windows",
            ))
        }
    }

    /// Show the macOS file-open dialog without blocking the JavaScript or UI
    /// thread. The returned promise resolves to selected paths, or `null` on
    /// cancellation.
    #[napi]
    pub fn select_files(
        &self,
        options_json: String,
    ) -> Result<AsyncTask<crate::file_dialogs::OpenDialogTask>> {
        #[cfg(any(target_os = "macos", ui_thread))]
        {
            if !*self.initialized.lock().unwrap() {
                return Err(Error::from_reason(
                    "Renderer is not initialized. Call init() first.",
                ));
            }
            let options = crate::file_dialogs::parse_open_options(&options_json)?;
            let lease = crate::file_dialogs::DialogLease::acquire(self.file_dialog_state.clone())?;
            #[cfg(target_os = "macos")]
            let receiver = update_window(move |_view, _window, cx| {
                cx.prompt_for_paths(options.to_path_prompt_options())
            })?;
            #[cfg(ui_thread)]
            let receiver = self.query_app("file dialog", move |cx| {
                cx.prompt_for_paths(options.to_path_prompt_options())
            })?;
            return Ok(crate::file_dialogs::OpenDialogTask::new(receiver, lease));
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = options_json;
            Err(Error::from_reason(
                "File dialogs are not supported on this operating system",
            ))
        }
    }

    /// Show a native alert (an `NSAlert` sheet on macOS) on the main window,
    /// or on the `openWindow` window whose root is `window_id`. The promise
    /// resolves to the index of the clicked button. One alert may be open at
    /// a time; a second request rejects instead of queueing.
    #[napi]
    pub fn show_alert(
        &self,
        options_json: String,
        window_id: Option<f64>,
    ) -> Result<AsyncTask<crate::alerts::AlertTask>> {
        #[cfg(any(target_os = "macos", ui_thread))]
        {
            if !*self.initialized.lock().unwrap() {
                return Err(Error::from_reason(
                    "Renderer is not initialized. Call init() first.",
                ));
            }
            let options = crate::alerts::parse_alert_options(&options_json)?;
            let target = WindowTarget::from_arg(window_id)?;
            let lease = crate::file_dialogs::DialogLease::acquire_as(
                self.alert_state.clone(),
                crate::alerts::ALERT_ALREADY_OPEN,
            )?;
            let receiver = self.query_window(target, Some("alert"), move |_view, window, cx| {
                options.show(window, cx)
            })?;
            return Ok(crate::alerts::AlertTask::new(receiver, lease));
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = (options_json, window_id);
            Err(Error::from_reason(
                "Alerts are not supported on this operating system",
            ))
        }
    }

    /// Show the macOS save-destination dialog without blocking the JavaScript
    /// or UI thread. The returned promise resolves to a path, or `null` on
    /// cancellation. Solo never creates or writes the selected path.
    #[napi]
    pub fn select_save_path(
        &self,
        options_json: String,
    ) -> Result<AsyncTask<crate::file_dialogs::SaveDialogTask>> {
        #[cfg(any(target_os = "macos", ui_thread))]
        {
            if !*self.initialized.lock().unwrap() {
                return Err(Error::from_reason(
                    "Renderer is not initialized. Call init() first.",
                ));
            }
            let options = crate::file_dialogs::parse_save_options(&options_json)?;
            let lease = crate::file_dialogs::DialogLease::acquire(self.file_dialog_state.clone())?;
            #[cfg(target_os = "macos")]
            let receiver = update_window(move |_view, _window, cx| {
                cx.prompt_for_new_path(
                    &options.initial_directory,
                    options.suggested_name.as_deref(),
                )
            })?;
            #[cfg(ui_thread)]
            let receiver = self.query_app("save dialog", move |cx| {
                cx.prompt_for_new_path(
                    &options.initial_directory,
                    options.suggested_name.as_deref(),
                )
            })?;
            return Ok(crate::file_dialogs::SaveDialogTask::new(receiver, lease));
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = options_json;
            Err(Error::from_reason(
                "File dialogs are not supported on this operating system",
            ))
        }
    }

    /// Replace or remove the system-appearance observer and return the current
    /// normalized appearance. The token is echoed in change events so the Solid
    /// layer can discard notifications queued for an old owner.
    #[napi]
    pub fn set_system_appearance_subscription(&self, token: Option<String>) -> Result<String> {
        #[cfg(target_os = "macos")]
        {
            set_macos_system_appearance_subscription(token)
        }
        #[cfg(ui_thread)]
        {
            if token.as_deref().is_some_and(str::is_empty) {
                return Err(Error::from_reason(
                    "System appearance subscription token must not be empty",
                ));
            }
            self.query_app("system appearance", move |cx| -> Result<String> {
                UI_APPLICATION.with(|state| {
                    if let Some(state) = state.borrow_mut().as_mut() {
                        state.appearance_token = token.clone();
                    }
                });
                let main = UI_WINDOWS.with(|windows| windows.borrow().main);
                let Some(window) = main else {
                    return UI_APPLICATION
                        .with(|state| {
                            state
                                .borrow()
                                .as_ref()
                                .map(|state| state.last_appearance.clone())
                        })
                        .ok_or_else(|| Error::from_reason("GPUI application is not initialized"));
                };
                let appearance = window
                    .update(cx, move |view, window, cx| {
                        view.set_system_appearance_subscription(token, window, cx)
                    })
                    .map_err(|error| Error::from_reason(error.to_string()))??;
                UI_APPLICATION.with(|state| {
                    if let Some(state) = state.borrow_mut().as_mut() {
                        state.last_appearance = appearance.clone();
                    }
                });
                Ok(appearance)
            })?
        }
        #[cfg(not(any(target_os = "macos", ui_thread)))]
        {
            let _ = token;
            Err(Error::from_reason(
                "System appearance is not supported on this operating system",
            ))
        }
    }

    /// `"hidden"` | `"minimal"` | `"full"`. Paints into the scene after layout.
    #[napi]
    pub fn set_debug_frame_overlay(&self, mode: String) -> Result<String> {
        #[cfg(feature = "profiling")]
        {
            let mode = parse_debug_frame_overlay_mode(&mode)?;
            return self.debug_frame_overlay(move |window| window.set_debug_frame_overlay_mode(mode));
        }
        #[cfg(not(feature = "profiling"))]
        {
            let _ = mode;
            Err(profiling_required())
        }
    }

    /// Hidden → minimal → full → hidden.
    #[napi]
    pub fn cycle_debug_frame_overlay(&self) -> Result<String> {
        #[cfg(feature = "profiling")]
        return self.debug_frame_overlay(|window| window.cycle_debug_frame_overlay_mode());

        #[cfg(not(feature = "profiling"))]
        Err(profiling_required())
    }

    #[napi]
    pub fn get_debug_frame_overlay(&self) -> Result<String> {
        #[cfg(feature = "profiling")]
        return self.debug_frame_overlay(|_| {});

        #[cfg(not(feature = "profiling"))]
        Err(profiling_required())
    }

    /// Clears the last 1000 draw samples. Frame count stays.
    #[napi]
    pub fn reset_debug_frame_overlay_stats(&self) -> Result<()> {
        #[cfg(feature = "profiling")]
        return self
            .debug_frame_overlay(|window| window.reset_debug_frame_overlay_stats())
            .map(drop);

        #[cfg(not(feature = "profiling"))]
        Err(profiling_required())
    }

    /// Apply `change` to the main window's overlay and return its mode.
    #[cfg(feature = "profiling")]
    fn debug_frame_overlay(
        &self,
        change: impl FnOnce(&mut gpui::Window) + Send + 'static,
    ) -> Result<String> {
        self.query_window(
            WindowTarget::Main,
            Some("debug frame overlay query"),
            move |_view, window, _cx| {
                change(window);
                debug_frame_overlay_mode_name(window.debug_frame_overlay_mode()).to_string()
            },
        )
    }

    #[napi]
    pub fn set_window_title(&self, title: String, window_id: Option<f64>) -> Result<()> {
        let target = WindowTarget::from_arg(window_id)?;
        self.post_to_window(target, move |view, window, cx| {
            view.tab_for_mut(target).title = title;
            refresh_view(window, cx);
        })
    }

    #[napi]
    pub fn focus_element(&self, element_id: f64) -> Result<()> {
        let id = to_element_id(element_id)?;
        self.post_to_window(self.window_of(id), move |view, window, cx| {
            view.focus_element(id, window, cx);
            refresh_view(window, cx);
        })
    }

    #[napi]
    pub fn blur(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            if worker_main::must_forward() {
                return on_main(blur_all_windows);
            }
            return blur_all_windows();
        }

        #[cfg(ui_thread)]
        {
            return self.query_app("blurring the windows", |cx| {
                for window in UI_WINDOWS.with(|windows| windows.borrow().all()) {
                    window.update(cx, |_view, window, cx| window.blur(cx)).ok();
                }
            });
        }

        #[cfg(not(any(target_os = "macos", ui_thread)))]
        Err(Error::from_reason("Unsupported operating system"))
    }

    // ── Selection API ────────────────────────────────────────────────

    /// The current text selection joined in document order, or null.
    #[napi]
    pub fn get_selected_text(&self) -> Option<String> {
        self.selection.lock().selected_text()
    }

    /// Drop the current selection and request a repaint.
    #[napi]
    pub fn clear_selection(&self) -> Result<()> {
        self.selection.lock().clear();
        self.request_invalidate()
    }

    // ── Scroll API ───────────────────────────────────────────────────

    /// Set the scroll offset of a scrollable element.
    /// x and y are negative pixel values (scroll down = more negative y).
    #[napi]
    pub fn scroll_to(&self, element_id: f64, x: f64, y: f64) -> Result<()> {
        let id = to_element_id(element_id)?;
        self.post_to_window(self.window_of(id), move |view, window, cx| {
            view.scroll_to(id, x as f32, y as f32);
            refresh_view(window, cx);
        })
    }

    /// Scroll a child into view by its index in the children list.
    #[napi]
    pub fn scroll_to_item(&self, element_id: f64, index: f64) -> Result<()> {
        let id = to_element_id(element_id)?;
        let index = index as usize;
        self.post_to_window(self.window_of(id), move |view, window, cx| {
            view.scroll_to_item(id, index);
            refresh_view(window, cx);
        })
    }

    /// Get the current scroll offset of a scrollable element.
    /// Returns [x, y] or null if the element has no scroll handle.
    #[napi]
    pub fn get_scroll_offset(&self, element_id: f64) -> Result<Option<Vec<f64>>> {
        let id = to_element_id(element_id)?;
        let offset = self.query_window(
            self.window_of(id),
            Some("GPUI scroll query"),
            move |view, _window, _cx| view.scroll_offset(id),
        )?;
        Ok(offset.map(|[x, y]| vec![x, y]))
    }

    /// Call `method` on a custom element, such as a `<textarea>` controller
    /// method. `args_json` and the result are JSON; a failed call throws.
    #[napi]
    pub fn call_element(&self, element_id: f64, method: String, args_json: String) -> Result<String> {
        let id = to_element_id(element_id)?;
        let args = parse_call_args(&args_json)?;
        let result = self.query_window(
            self.window_of(id),
            Some("GPUI element call"),
            move |view, window, cx| view.call_element(id, &method, args, window, cx),
        )?;
        call_result_json(result)
    }
}

/// The arguments of a `callElement`, which must be JSON.
pub(crate) fn parse_call_args(args_json: &str) -> Result<serde_json::Value> {
    serde_json::from_str(args_json)
        .map_err(|error| Error::from_reason(format!("callElement arguments are not JSON: {error}")))
}

/// A `callElement` result as JSON, or its error as an exception.
pub(crate) fn call_result_json(
    result: std::result::Result<serde_json::Value, String>,
) -> Result<String> {
    result
        .map(|value| value.to_string())
        .map_err(Error::from_reason)
}

#[cfg(not(feature = "profiling"))]
fn profiling_required() -> Error {
    Error::from_reason("Debug frame overlays require a build with the profiling feature")
}

#[cfg(feature = "automation")]
#[napi]
impl SoloRenderer {
    /// Draw the latest committed tree in every window before returning, so
    /// automation input and reads see it. The live counterpart of
    /// `TestSoloRenderer::flush`. Off macOS the draw runs on the UI thread,
    /// after every command sent before it, such as a focus change.
    #[napi]
    pub fn flush(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        return draw_windows_now();

        // The frame is drawn but not yet shown; GPUI presents it on the
        // window's next frame request.
        #[cfg(ui_thread)]
        {
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::Flush)?;
            self.send_ui_command(UiCommand::App(Box::new(move |_cx| {
                response.send(()).ok();
            })))?;
            return wait_ui(receiver, Some("drawing the windows"));
        }

        #[cfg(all(not(target_os = "macos"), not(ui_thread)))]
        Err(Error::from_reason("Unsupported operating system"))
    }

    #[napi]
    pub fn get_automation_tree(&self) -> Result<String> {
        self.request_invalidate()?;
        let bounds = self.on_paint_thread(crate::automation::all_bounds)?;
        let json = self.tree.lock().unwrap().to_json(&bounds);
        serde_json::to_string(&json)
            .map_err(|e| Error::from_reason(format!("JSON serialization failed: {}", e)))
    }

    /// JSON array of the trees of the windows opened with `openWindow`.
    #[napi]
    pub fn get_window_automation_trees(&self) -> Result<String> {
        let bounds = self.on_paint_thread(crate::automation::all_bounds)?;
        let json = self.tree.lock().unwrap().windows_to_json(&bounds);
        serde_json::to_string(&json)
            .map_err(|e| Error::from_reason(format!("JSON serialization failed: {}", e)))
    }

    #[napi]
    pub fn get_element_bounds(&self, id: f64) -> Result<Option<Vec<f64>>> {
        let id = to_element_id(id)?;
        let bounds = self.on_paint_thread(move || crate::automation::get_bounds(id))?;
        Ok(bounds.map(|bounds| vec![bounds.x, bounds.y, bounds.width, bounds.height]))
    }

    #[napi]
    pub fn get_all_text(&self) -> Vec<String> {
        crate::automation::collect_text(&self.tree.lock().unwrap())
    }

    #[napi]
    pub fn get_painted_text(&self) -> Result<Vec<String>> {
        self.on_paint_thread(crate::text::painted_text)
    }

    #[napi]
    pub fn simulate_click(
        &self,
        x: f64,
        y: f64,
        button: Option<u32>,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_click(window, cx, x, y, button.unwrap_or(0));
        })
    }

    #[napi]
    pub fn simulate_mouse_down(
        &self,
        x: f64,
        y: f64,
        button: Option<u32>,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_mouse_down(window, cx, x, y, button.unwrap_or(0));
        })
    }

    #[napi]
    pub fn simulate_mouse_up(
        &self,
        x: f64,
        y: f64,
        button: Option<u32>,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_mouse_up(window, cx, x, y, button.unwrap_or(0));
        })
    }

    #[napi]
    pub fn simulate_mouse_move(
        &self,
        x: f64,
        y: f64,
        pressed_button: Option<u32>,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_mouse_move(window, cx, x, y, pressed_button);
        })
    }

    #[napi]
    pub fn simulate_scroll_wheel(
        &self,
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.post_input(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_scroll_wheel(window, cx, x, y, delta_x, delta_y);
        })
    }

    /// Drag a `draggable` element from `(fromX, fromY)` to `(toX, toY)`;
    /// matches `TestSoloRenderer::simulate_drag`.
    #[napi]
    pub fn simulate_drag(
        &self,
        from_x: f64,
        from_y: f64,
        to_x: f64,
        to_y: f64,
        drop: Option<bool>,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_drag(
                window,
                cx,
                (from_x, from_y),
                (to_x, to_y),
                drop.unwrap_or(true),
            );
        })
    }

    /// Drag files from outside the app over `(x, y)` without dropping them.
    #[napi]
    pub fn simulate_file_drag_over(
        &self,
        paths: Vec<String>,
        x: f64,
        y: f64,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_file_drag_over(window, cx, paths, x, y);
        })
    }

    /// Drop files from outside the app at `(x, y)`, as a Finder drop would.
    #[napi]
    pub fn simulate_file_drop(
        &self,
        paths: Vec<String>,
        x: f64,
        y: f64,
        element_id: Option<f64>,
    ) -> Result<()> {
        self.input_in_window(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_file_drop(window, cx, paths, x, y);
        })
    }

    /// Route automation keys to an open context menu on the UI thread. The
    /// menu takes them before the window sees them, as the macOS helper does;
    /// a closed menu leaves the keystrokes to the focused element.
    #[cfg(all(not(target_os = "macos"), ui_thread))]
    fn dispatch_menu_keys(&self, keys: &[gpui::Keystroke]) -> Result<bool> {
        if !crate::context_menu_gpui::is_open() {
            return Ok(false);
        }
        let keys = keys.to_vec();
        // The menu belongs to the owner's window; notifying the main window
        // would leave a menu in a secondary window stale.
        let target = self
            .context_menu_owner()
            .map_or(WindowTarget::Main, |id| self.window_of(id));
        self.query_window(
            target,
            Some("routing keys to the context menu"),
            move |_view, _window, cx| {
                let mut handled = false;
                for key in &keys {
                    handled |= crate::context_menu_gpui::handle_key(&key.key);
                }
                if handled {
                    cx.notify();
                }
                handled
            },
        )
    }

    /// Type a space-separated sequence of keystrokes, e.g. `"a enter cmd-s"`.
    ///
    /// Text is inserted through GPUI's input pipeline, so it lands in whatever
    /// element has focus. That is the point: this is a real key event, not a
    /// JS-bound value write, so `onChange` and `onKeyDown` fire as they would
    /// for a human. Focus the target first — see `focus_element`.
    #[napi]
    pub fn simulate_keystrokes(&self, keystrokes: String, element_id: Option<f64>) -> Result<()> {
        // Parsed here, on the calling thread, so a malformed key is reported
        // to the caller even where the dispatch is queued without waiting.
        let keys = crate::automation::parse_keystrokes(&keystrokes).map_err(Error::from_reason)?;

        #[cfg(target_os = "macos")]
        if crate::context_menu::dispatch_keys(&keys) {
            return Ok(());
        }

        #[cfg(all(not(target_os = "macos"), ui_thread))]
        if self.dispatch_menu_keys(&keys)? {
            return Ok(());
        }

        self.post_input(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_keystrokes(window, cx, &keys);
        })
    }

    /// A key down with no matching key up.
    ///
    /// Fires `onKeyDown` but does **not** insert text — use
    /// [`Self::simulate_keystrokes`] to type. Matches
    /// `TestSoloRenderer::simulate_key_down`.
    #[napi]
    pub fn simulate_key_down(
        &self,
        keystroke: String,
        is_held: Option<bool>,
        element_id: Option<f64>,
    ) -> Result<()> {
        let key = crate::automation::parse_keystroke(&keystroke).map_err(Error::from_reason)?;
        let is_held = is_held.unwrap_or(false);

        #[cfg(target_os = "macos")]
        if crate::context_menu::dispatch_keys(std::slice::from_ref(&key)) {
            return Ok(());
        }

        #[cfg(all(not(target_os = "macos"), ui_thread))]
        if self.dispatch_menu_keys(std::slice::from_ref(&key))? {
            return Ok(());
        }

        self.post_input(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_key_down(window, cx, &key, is_held);
        })
    }

    /// A key up, paired with [`Self::simulate_key_down`].
    #[napi]
    pub fn simulate_key_up(&self, keystroke: String, element_id: Option<f64>) -> Result<()> {
        let key = crate::automation::parse_keystroke(&keystroke).map_err(Error::from_reason)?;
        self.post_input(self.window_of_arg(element_id)?, move |window, cx| {
            crate::automation::dispatch_key_up(window, cx, &key);
        })
    }

    #[napi]
    pub fn clock_pause(&self) -> Result<f64> {
        self.with_clock(|clock| clock.pause())
    }

    #[napi]
    pub fn clock_set(&self, now_ms: f64) -> Result<f64> {
        self.with_clock(move |clock| clock.set_ms(now_ms))
    }

    #[napi]
    pub fn clock_fast_forward(&self, delta_ms: f64) -> Result<f64> {
        self.with_clock(move |clock| clock.fast_forward_ms(delta_ms))
    }

    #[napi]
    pub fn clock_resume(&self) -> Result<f64> {
        self.with_clock(|clock| clock.resume())
    }

    /// Change the clock every window shares, then repaint the main window.
    fn with_clock(
        &self,
        change: impl FnOnce(&crate::automation::AutomationClock) -> f64 + Send + 'static,
    ) -> Result<f64> {
        self.in_window(WindowTarget::Main, move |view, _window, cx| {
            let now_ms = change(&view.clock);
            cx.notify();
            now_ms
        })
    }

    #[napi]
    pub fn capture_screenshot(&self, path: String) -> Result<()> {
        #[cfg(all(target_os = "macos", feature = "test-support"))]
        {
            let image = update_window(move |_view, window, cx| {
                cx.notify();
                window.refresh();
                window.render_to_image()
            })?
            .map_err(|e| Error::from_reason(format!("Screenshot capture failed: {}", e)))?;
            image
                .save(&path)
                .map_err(|e| Error::from_reason(format!("Failed to save screenshot: {}", e)))?;
            Ok(())
        }

        // The capture reads back what the OS compositor or window server shows,
        // so it waits for the latest tree to be presented. Next-frame callbacks
        // run before that frame draws and presents: frame N shows the tree,
        // frame N+1 reads.
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
        {
            let (response, receiver) = sync_channel(1);
            self.send_ui_command(UiCommand::Window(
                WindowTarget::Main,
                Box::new(move |root, window, cx| {
                    cx.notify(root.entity_id());
                    window.refresh();
                    window.on_next_frame(move |window, _cx| {
                        window.on_next_frame(move |window, _cx| {
                            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                            let res = capture_x11_window(window, &path);
                            #[cfg(target_os = "windows")]
                            let res = capture_windows_window(window, &path);
                            response.send(res).ok();
                        });
                    });
                }),
            ))?;
            return match receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(result) => result.map_err(Error::from_reason),
                Err(RecvTimeoutError::Timeout) => Err(Error::from_reason(
                    "Timed out after 2 seconds waiting for a frame to capture",
                )),
                Err(RecvTimeoutError::Disconnected) => Err(Error::from_reason(
                    "The GPUI window closed or its UI thread stopped before the capture",
                )),
            };
        }

        #[cfg(not(any(
            all(target_os = "macos", feature = "test-support"),
            target_os = "linux",
            target_os = "freebsd",
            target_os = "windows"
        )))]
        {
            let _ = path;
            Err(Error::from_reason(
                "captureScreenshot needs the test-support build on macOS",
            ))
        }
    }
}

/// Save the window's pixels as a PNG, read back from the X server. GPUI's
/// `render_to_image` exists only on macOS and its test platform.
#[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "automation"))]
fn capture_x11_window(window: &gpui::Window, path: &str) -> std::result::Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder};

    let handle = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
    let xid = match handle.as_raw() {
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        RawWindowHandle::Xlib(handle) => handle.window as u32,
        _ => return Err("captureScreenshot on Linux needs an X11 window; Wayland is not supported".into()),
    };
    let x11_error = |e: &dyn std::fmt::Display| format!("X11 screenshot failed: {e}");
    let (conn, _) = x11rb::connect(None).map_err(|e| x11_error(&e))?;
    let geometry = conn
        .get_geometry(xid)
        .map_err(|e| x11_error(&e))?
        .reply()
        .map_err(|e| x11_error(&e))?;
    let (width, height) = (geometry.width, geometry.height);
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, xid, 0, 0, width, height, !0)
        .map_err(|e| x11_error(&e))?
        .reply()
        .map_err(|e| x11_error(&e))?;

    // TrueColor at 24 or 32 bits of depth is stored as 32-bit B, G, R, X
    // pixels; at 32 bits per pixel scanlines carry no padding.
    let setup = conn.setup();
    let bits_per_pixel = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == reply.depth)
        .map(|format| format.bits_per_pixel);
    if bits_per_pixel != Some(32) || setup.image_byte_order != ImageOrder::LSB_FIRST {
        return Err(format!(
            "X11 screenshot failed: unsupported pixel format (depth {}, {:?} bits per pixel)",
            reply.depth, bits_per_pixel
        ));
    }
    let byte_len = usize::from(width) * usize::from(height) * 4;
    let Some(data) = reply.data.get(..byte_len) else {
        return Err("X11 screenshot failed: the server returned a short image".into());
    };
    let rgba = data
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
        .collect();
    image::RgbaImage::from_raw(u32::from(width), u32::from(height), rgba)
        .ok_or_else(|| "X11 screenshot failed: image size mismatch".to_string())?
        .save(path)
        .map_err(|e| format!("Failed to save screenshot: {e}"))
}

/// Save the window's pixels as a PNG, read back from the Win32 window via GDI/DWM.
#[cfg(all(target_os = "windows", feature = "automation"))]
fn capture_windows_window(window: &gpui::Window, path: &str) -> std::result::Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    type HWND = isize;
    type HDC = isize;
    type HBITMAP = isize;
    type HGDIOBJ = isize;
    type BOOL = i32;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct BITMAPINFOHEADER {
        biSize: u32,
        biWidth: i32,
        biHeight: i32,
        biPlanes: u16,
        biBitCount: u16,
        biCompression: u32,
        biSizeImage: u32,
        biXPelsPerMeter: i32,
        biYPelsPerMeter: i32,
        biClrUsed: u32,
        biClrImportant: u32,
    }

    #[repr(C)]
    struct RGBQUAD {
        rgbBlue: u8,
        rgbGreen: u8,
        rgbRed: u8,
        rgbReserved: u8,
    }

    #[repr(C)]
    struct BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER,
        bmiColors: [RGBQUAD; 1],
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetClientRect(hWnd: HWND, lpRect: *mut RECT) -> BOOL;
        fn GetDC(hWnd: HWND) -> HDC;
        fn ReleaseDC(hWnd: HWND, hDC: HDC) -> i32;
        fn PrintWindow(hWnd: HWND, hdcBlt: HDC, nFlags: u32) -> BOOL;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn DeleteObject(ho: HGDIOBJ) -> BOOL;
        fn DeleteDC(hdc: HDC) -> BOOL;
        fn BitBlt(
            hdcDest: HDC,
            nXDest: i32,
            nYDest: i32,
            nWidth: i32,
            nHeight: i32,
            hdcSrc: HDC,
            nXSrc: i32,
            nYSrc: i32,
            dwRop: u32,
        ) -> BOOL;
        fn GetDIBits(
            hdc: HDC,
            hbm: HBITMAP,
            start: u32,
            cLines: u32,
            lpvBits: *mut std::ffi::c_void,
            lpbmi: *mut BITMAPINFO,
            usage: u32,
        ) -> i32;
    }

    const SRCCOPY: u32 = 0x00CC0020;
    const DIB_RGB_COLORS: u32 = 0;
    const BI_RGB: u32 = 0;
    const PW_CLIENTONLY: u32 = 1;
    const PW_RENDERFULLCONTENT: u32 = 2;

    let handle = HasWindowHandle::window_handle(window).map_err(|e| e.to_string())?;
    let hwnd: HWND = match handle.as_raw() {
        RawWindowHandle::Win32(win32) => win32.hwnd.get(),
        _ => return Err("captureScreenshot on Windows needs a Win32 window".into()),
    };

    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
        return Err("Windows screenshot failed: GetClientRect failed".into());
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return Err(format!("Windows screenshot failed: invalid dimensions {width}x{height}"));
    }

    unsafe {
        let hdc_window = GetDC(hwnd);
        if hdc_window == 0 {
            return Err("Windows screenshot failed: GetDC failed".into());
        }
        let hdc_mem = CreateCompatibleDC(hdc_window);
        if hdc_mem == 0 {
            ReleaseDC(hwnd, hdc_window);
            return Err("Windows screenshot failed: CreateCompatibleDC failed".into());
        }
        let hbm = CreateCompatibleBitmap(hdc_window, width, height);
        if hbm == 0 {
            DeleteDC(hdc_mem);
            ReleaseDC(hwnd, hdc_window);
            return Err("Windows screenshot failed: CreateCompatibleBitmap failed".into());
        }
        let old_hbm = SelectObject(hdc_mem, hbm);

        let mut captured = PrintWindow(hwnd, hdc_mem, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0;
        if !captured {
            captured = PrintWindow(hwnd, hdc_mem, PW_CLIENTONLY) != 0;
        }
        if !captured {
            captured = BitBlt(hdc_mem, 0, 0, width, height, hdc_window, 0, 0, SRCCOPY) != 0;
        }

        if !captured {
            SelectObject(hdc_mem, old_hbm);
            DeleteObject(hbm);
            DeleteDC(hdc_mem);
            ReleaseDC(hwnd, hdc_window);
            return Err("Windows screenshot failed: PrintWindow and BitBlt failed".into());
        }

        SelectObject(hdc_mem, old_hbm);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }],
        };

        let byte_len = (width as usize) * (height as usize) * 4;
        let mut bgra = vec![0u8; byte_len];
        let scanlines = GetDIBits(
            hdc_mem,
            hbm,
            0,
            height as u32,
            bgra.as_mut_ptr() as *mut std::ffi::c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        DeleteObject(hbm);
        DeleteDC(hdc_mem);
        ReleaseDC(hwnd, hdc_window);

        if scanlines == 0 {
            return Err("Windows screenshot failed: GetDIBits returned no scanlines".into());
        }

        let rgba: Vec<u8> = bgra
            .chunks_exact(4)
            .flat_map(|px| [px[2], px[1], px[0], 255])
            .collect();
        image::RgbaImage::from_raw(width as u32, height as u32, rgba)
            .ok_or_else(|| "Windows screenshot failed: image size mismatch".to_string())?
            .save(path)
            .map_err(|e| format!("Failed to save screenshot: {e}"))
    }
}

#[cfg(ui_thread)]
impl Drop for SoloRenderer {
    fn drop(&mut self) {
        self.ui_commands.lock().unwrap().take();
    }
}

/// The tree mutation methods `SoloRenderer` and `TestSoloRenderer` share.
/// Each expands to its own `#[napi] impl` block over the type's `tree`, so
/// the two renderers cannot drift apart on the protocol. Callers need
/// `napi_derive::napi` in scope.
macro_rules! tree_mutation_api {
    ($renderer:ty) => {
        #[napi]
        impl $renderer {
            #[napi]
            pub fn create_element(&self, id: f64, element_type: String) -> napi::Result<()> {
                let id = $crate::renderer::to_element_id(id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.create_element(id, element_type);
                Ok(())
            }

            /// Destroy an element and all descendants. Returns array of destroyed IDs
            /// so JS can clean up event handlers for the entire subtree.
            #[napi]
            pub fn destroy_element(&self, id: f64) -> napi::Result<Vec<f64>> {
                let id = $crate::renderer::to_element_id(id)?;
                let mut tree = self.tree.lock().unwrap();
                let destroyed = tree.destroy_element(id);
                Ok(destroyed.iter().map(|&id| id as f64).collect())
            }

            #[napi]
            pub fn append_child(&self, parent_id: f64, child_id: f64) -> napi::Result<()> {
                let parent_id = $crate::renderer::to_element_id(parent_id)?;
                let child_id = $crate::renderer::to_element_id(child_id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.append_child(parent_id, child_id);
                Ok(())
            }

            #[napi]
            pub fn remove_child(&self, parent_id: f64, child_id: f64) -> napi::Result<()> {
                let parent_id = $crate::renderer::to_element_id(parent_id)?;
                let child_id = $crate::renderer::to_element_id(child_id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.remove_child(parent_id, child_id);
                Ok(())
            }

            #[napi]
            pub fn insert_before(&self, parent_id: f64, child_id: f64, before_id: f64) -> napi::Result<()> {
                let parent_id = $crate::renderer::to_element_id(parent_id)?;
                let child_id = $crate::renderer::to_element_id(child_id)?;
                let before_id = $crate::renderer::to_element_id(before_id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.insert_before(parent_id, child_id, before_id);
                Ok(())
            }

            #[napi]
            pub fn set_style(&self, id: f64, style_json: String) -> napi::Result<()> {
                let id = $crate::renderer::to_element_id(id)?;
                let style: $crate::style::StyleDesc = serde_json::from_str(&style_json)
                    .map_err(|e| napi::Error::from_reason(format!("Failed to parse style: {}", e)))?;
                let mut tree = self.tree.lock().unwrap();
                tree.set_style(id, style);
                Ok(())
            }

            #[napi]
            pub fn set_text(&self, id: f64, content: String) -> napi::Result<()> {
                let id = $crate::renderer::to_element_id(id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.set_text(id, content);
                Ok(())
            }

            #[napi]
            pub fn set_event_listener(&self, id: f64, event_type: String, has_handler: bool) -> napi::Result<()> {
                let id = $crate::renderer::to_element_id(id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.set_event_listener(id, event_type, has_handler);
                Ok(())
            }

            /// Set the root element (called from appendChildToContainer).
            #[napi]
            pub fn set_root(&self, id: f64) -> napi::Result<()> {
                let id = $crate::renderer::to_element_id(id)?;
                let mut tree = self.tree.lock().unwrap();
                tree.set_root(id);
                Ok(())
            }

            /// Set a custom prop on an element (for non-div/text elements like input, editor, diff).
            /// Key is the prop name, value is JSON-encoded.
            #[napi]
            pub fn set_custom_prop(&self, id: f64, key: String, value_json: String) -> napi::Result<()> {
                let id = $crate::renderer::to_element_id(id)?;
                let value: serde_json::Value = serde_json::from_str(&value_json)
                    .map_err(|e| napi::Error::from_reason(format!("Failed to parse custom prop value: {}", e)))?;
                let mut tree = self.tree.lock().unwrap();
                tree.set_custom_prop(id, key, value);
                Ok(())
            }

            /// Get a custom prop value from an element. Returns JSON string or null.
            #[napi]
            pub fn get_custom_prop(&self, id: f64, key: String) -> napi::Result<Option<String>> {
                let id = $crate::renderer::to_element_id(id)?;
                let tree = self.tree.lock().unwrap();
                Ok(tree
                    .get_custom_prop(id, &key)
                    .map(|v| serde_json::to_string(v).unwrap_or_default()))
            }
        }
    };
}
#[cfg(all(feature = "test-support", any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use tree_mutation_api;

tree_mutation_api!(SoloRenderer);

// ── Event emission ───────────────────────────────────────────────────

/// Helper to convert a GPUI Point<Pixels> to (f64, f64).
pub(crate) fn point_to_xy(p: gpui::Point<gpui::Pixels>) -> (f64, f64) {
    (f64::from(f32::from(p.x)), f64::from(f32::from(p.y)))
}

/// Convert GPUI MouseButton to our u32 encoding: 0=left, 1=middle, 2=right.
pub(crate) fn mouse_button_to_u32(button: gpui::MouseButton) -> u32 {
    match button {
        gpui::MouseButton::Left => 0,
        gpui::MouseButton::Middle => 1,
        gpui::MouseButton::Right => 2,
        gpui::MouseButton::Navigate(_) => 3,
    }
}

/// General-purpose event emitter. Builds a default EventPayload, lets the
/// caller customize it via a closure, then sends it through the callback.
/// Production: queues on Node.js event loop via ThreadsafeFunction.
/// Tests: pushes to a synchronous Vec for drainEvents().
pub(crate) fn emit_event_full(
    callback: &Option<EventCallback>,
    element_id: u64,
    event_type: &str,
    build: impl FnOnce(&mut EventPayload),
) {
    if let Some(cb) = callback {
        let mut payload = EventPayload {
            element_id: element_id as f64,
            event_type: event_type.to_string(),
            ..Default::default()
        };
        build(&mut payload);
        cb(payload);
    }
}

// ── Types ────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
#[napi(object)]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
}

/// Validate a requested content size and convert it to GPUI pixels. Linux's
/// `PlatformWindow::resize` takes the same shape, so both platforms share the
/// check.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn validated_window_size(width: f64, height: f64) -> Result<gpui::Size<gpui::Pixels>> {
    if !(width.is_finite() && width > 0.0 && height.is_finite() && height > 0.0) {
        return Err(Error::from_reason(format!(
            "Window size must be positive and finite, got {width}×{height}"
        )));
    }
    Ok(gpui::size(gpui::px(width as f32), gpui::px(height as f32)))
}

/// A Win32 window and the outer size that gives it a content area of the
/// requested size.
#[cfg(all(target_os = "windows", ui_thread))]
struct Win32Frame {
    hwnd: isize,
    width: i32,
    height: i32,
}

#[cfg(all(target_os = "windows", ui_thread))]
#[repr(C)]
#[derive(Default)]
struct Win32Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[cfg(all(target_os = "windows", ui_thread))]
#[link(name = "user32")]
extern "system" {
    fn GetWindowRect(hwnd: isize, rect: *mut Win32Rect) -> i32;
    fn GetClientRect(hwnd: isize, rect: *mut Win32Rect) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        insert_after: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
}

/// The frame that gives `window` a content area of `size`: the content size
/// in device pixels plus the window's current border. `None` without a Win32
/// handle.
#[cfg(all(target_os = "windows", ui_thread))]
fn win32_frame_for_content(
    window: &gpui::Window,
    size: gpui::Size<gpui::Pixels>,
) -> Option<Win32Frame> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // Called as the trait's method: on `&Window`, GPUI's own `window_handle`
    // (an `AnyWindowHandle`) would be picked instead.
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let hwnd = handle.hwnd.get();
    let (mut outer, mut content) = (Win32Rect::default(), Win32Rect::default());
    if unsafe { GetWindowRect(hwnd, &mut outer) == 0 || GetClientRect(hwnd, &mut content) == 0 } {
        return None;
    }
    let scale = window.scale_factor();
    let device = |pixels: gpui::Pixels| (f32::from(pixels) * scale).round() as i32;
    Some(Win32Frame {
        hwnd,
        width: device(size.width) + (outer.right - outer.left) - (content.right - content.left),
        height: device(size.height) + (outer.bottom - outer.top) - (content.bottom - content.top),
    })
}

/// Resize from the calling thread rather than through `Window::resize`,
/// which GPUI applies from a task spawned on the UI thread: a size read
/// straight after it could still see the old size. Called from another
/// thread, `SetWindowPos` sends the size messages to the window's UI thread
/// and waits until it has handled them, so GPUI's own resize callback has
/// updated the window when this returns.
#[cfg(all(target_os = "windows", ui_thread))]
fn resize_win32_window(frame: Win32Frame) -> Result<()> {
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    let resized = unsafe {
        SetWindowPos(
            frame.hwnd,
            0,
            0,
            0,
            frame.width,
            frame.height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if resized == 0 {
        return Err(Error::from_reason("SetWindowPos failed to resize the window"));
    }
    Ok(())
}

pub(crate) fn window_size(window: &gpui::Window) -> WindowSize {
    let size = window.viewport_size();
    WindowSize {
        width: f64::from(f32::from(size.width)),
        height: f64::from(f32::from(size.height)),
    }
}

#[derive(Debug, Clone)]
#[napi(object)]
pub struct WindowOptions {
    /// Application identifier the desktop groups the window under, such as
    /// `dev.solo.tasks`. On Linux it becomes X11 `WM_CLASS` and Wayland
    /// `xdg_toplevel.app_id` (matching `StartupWMClass`). On Windows it is used
    /// as the AppUserModelID for notifications and taskbar grouping. Ignored on macOS.
    pub app_id: Option<String>,
    pub app_name: Option<String>,
    pub title: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub min_width: Option<f64>,
    pub min_height: Option<f64>,
    pub resizable: Option<bool>,
    pub fullscreen: Option<bool>,
    /// Plain alpha transparency. Prefer `window_background` when you need blur.
    pub transparent: Option<bool>,
    /// Hide the native titlebar so the app can draw chrome under the traffic lights.
    pub titlebar_transparent: Option<bool>,
    /// `"opaque"` | `"transparent"` | `"blurred"`. `transparent: true` is the
    /// same as `"transparent"` when this is unset.
    pub window_background: Option<String>,
    pub traffic_light_x: Option<f64>,
    pub traffic_light_y: Option<f64>,
    /// Keep the application alive after its window closes and install a status
    /// item with built-in Open and Quit actions: a macOS menu-bar item, or a
    /// Linux StatusNotifierItem.
    pub menu_bar: Option<MenuBarOptions>,
    /// Make the window key when it opens. Defaults to true. `false` also
    /// leaves the application where it is instead of bringing it forward.
    pub focus: Option<bool>,
    /// Show the window when it opens. Defaults to true. A hidden window
    /// appears on `showWindow`.
    pub show: Option<bool>,
    /// `"normal"` (default) | `"popup"`, above all other windows without
    /// activating the app | `"floating"`, above normal windows.
    pub kind: Option<String>,
    /// Whether the user can drag the window. Defaults to true.
    pub movable: Option<bool>,
    /// The app draws its own titlebar (with `titlebarTransparent`) and moves
    /// the window from `windowDragRegion` elements. AppKit then neither drags
    /// from the titlebar strip nor delays clicks there. Defaults to false;
    /// only macOS reads it.
    pub app_owns_titlebar_drag: Option<bool>,
    /// Whether the user can minimize the window. Defaults to true.
    pub minimizable: Option<bool>,
    /// Windows sharing an identifier can join as native tabs (macOS).
    pub tabbing_identifier: Option<String>,
    /// Render in the Display P3 color space (macOS). Defaults to false.
    pub use_display_p3: Option<bool>,
    /// Open on this screen, an `id` from `getScreens()` (macOS). Defaults to
    /// the main screen. Opening fails when no connected screen has the id.
    pub screen: Option<String>,
    /// Left edge of the window from its screen's left edge, in the
    /// coordinates `getScreens()` and `getWindowPlacement()` use. Needs `y`;
    /// without both the window opens centered. Wayland ignores them.
    pub x: Option<f64>,
    /// Top edge of the window from its screen's top edge.
    pub y: Option<f64>,
}

#[derive(Debug, Clone)]
#[napi(object)]
pub struct MenuBarOptions {
    /// Absolute path to the status item's icon: an AppKit template image on
    /// macOS, a PNG pixmap on Linux.
    pub icon_path: String,
    pub tooltip: Option<String>,
}

fn quit_mode_for_options(options: &WindowOptions) -> gpui::QuitMode {
    if options.menu_bar.is_some() {
        gpui::QuitMode::Explicit
    } else {
        gpui::QuitMode::LastWindowClosed
    }
}

fn validate_menu_bar_options(options: &MenuBarOptions) -> Result<()> {
    if !std::path::Path::new(&options.icon_path).is_absolute() {
        return Err(Error::from_reason(
            "Menu-bar iconPath must be an absolute file path",
        ));
    }
    Ok(())
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            app_id: None,
            app_name: None,
            title: Some("Solo".to_string()),
            width: Some(800.0),
            height: Some(600.0),
            min_width: None,
            min_height: None,
            resizable: Some(true),
            fullscreen: Some(false),
            transparent: Some(false),
            titlebar_transparent: Some(false),
            window_background: None,
            traffic_light_x: None,
            traffic_light_y: None,
            menu_bar: None,
            focus: None,
            show: None,
            kind: None,
            movable: None,
            app_owns_titlebar_drag: None,
            minimizable: None,
            tabbing_identifier: None,
            use_display_p3: None,
            screen: None,
            x: None,
            y: None,
        }
    }
}

/// Checks the window options a window cannot open with.
pub(crate) fn validate_window_options(options: &WindowOptions) -> Result<()> {
    if let Some(kind) = options.kind.as_deref() {
        if window_kind(kind).is_none() {
            return Err(Error::from_reason(format!(
                "Window kind must be \"normal\", \"popup\" or \"floating\", not {kind:?}"
            )));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd", target_os = "windows")))]
    if options.menu_bar.is_some() {
        return Err(Error::from_reason(
            "The menuBar option is supported only on macOS, Linux and Windows",
        ));
    }
    if let Some(menu_bar) = options.menu_bar.as_ref() {
        validate_menu_bar_options(menu_bar)?;
    }
    if cfg!(not(any(target_os = "macos", ui_thread))) && options.screen.is_some() {
        return Err(Error::from_reason(
            "The screen window option is supported only on macOS, Linux and Windows",
        ));
    }
    validate_position(options)
}

fn window_kind(kind: &str) -> Option<gpui::WindowKind> {
    match kind {
        "normal" => Some(gpui::WindowKind::Normal),
        "popup" => Some(gpui::WindowKind::PopUp),
        "floating" => Some(gpui::WindowKind::Floating),
        _ => None,
    }
}

/// Whether opening this window should bring the application forward. A window
/// opened unfocused or hidden leaves the frontmost application alone.
fn activates_on_open(options: &WindowOptions) -> bool {
    options.focus.unwrap_or(true) && options.show.unwrap_or(true)
}

fn to_gpui_window_options(
    options: &WindowOptions,
    bounds: gpui::Bounds<gpui::Pixels>,
    display_id: Option<gpui::DisplayId>,
) -> gpui::WindowOptions {
    let title = options.title.clone().unwrap_or_else(|| "Solo".to_string());
    let titlebar_transparent = options.titlebar_transparent.unwrap_or(false);
    let traffic_light_position = match (options.traffic_light_x, options.traffic_light_y) {
        (Some(x), Some(y)) => Some(gpui::point(gpui::px(x as f32), gpui::px(y as f32))),
        _ => None,
    };
    let window_background = match options.window_background.as_deref().and_then(parse_window_background) {
        Some(appearance) => appearance,
        None if options.transparent.unwrap_or(false) => gpui::WindowBackgroundAppearance::Transparent,
        None => gpui::WindowBackgroundAppearance::Opaque,
    };
    let window_min_size = match (options.min_width, options.min_height) {
        (Some(width), Some(height)) => {
            Some(gpui::size(gpui::px(width as f32), gpui::px(height as f32)))
        }
        _ => None,
    };
    let window_bounds = if options.fullscreen.unwrap_or(false) {
        gpui::WindowBounds::Fullscreen(bounds)
    } else {
        gpui::WindowBounds::Windowed(bounds)
    };
    gpui::WindowOptions {
        app_id: options.app_id.clone(),
        window_bounds: Some(window_bounds),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: titlebar_transparent,
            traffic_light_position,
        }),
        focus: options.focus.unwrap_or(true),
        show: options.show.unwrap_or(true),
        // Validated where the window is requested.
        kind: options
            .kind
            .as_deref()
            .and_then(window_kind)
            .unwrap_or(gpui::WindowKind::Normal),
        is_movable: options.movable.unwrap_or(true),
        app_owns_titlebar_drag: options.app_owns_titlebar_drag.unwrap_or(false),
        is_resizable: options.resizable.unwrap_or(true),
        is_minimizable: options.minimizable.unwrap_or(true),
        // Linux has no platform titlebar unless the app asks for client
        // decorations. An app that draws under the titlebar
        // (`titlebarTransparent`) needs them, or the window manager paints a
        // second titlebar above the app's own.
        window_decorations: (titlebar_transparent
            && cfg!(any(target_os = "linux", target_os = "freebsd")))
            .then_some(gpui::WindowDecorations::Client),
        window_background,
        window_min_size,
        tabbing_identifier: options.tabbing_identifier.clone(),
        use_display_p3: options.use_display_p3.unwrap_or(false),
        display_id,
        // GPUI defers a frame that an inactive window requests within about
        // 33 ms of its last one, and retries on the display link. An occluded
        // window has no display link, and Solo's `setNeedsDisplay` fallback
        // (`refresh_view`) asks only once, so the deferred frame was lost: a
        // background window kept painting a stale tree.
        inactive_frame_interval: None,
        ..Default::default()
    }
}

#[cfg(target_os = "macos")]
#[napi]
impl SoloRenderer {
    /// Present a lifecycle-managed native menu without blocking the app loop.
    #[napi]
    pub fn show_context_menu(
        &self,
        json: String,
    ) -> Result<AsyncTask<crate::context_menu::ContextMenuTask>> {
        let tree = self.tree.clone();
        // The menu opens in the owner element's window; `show` validates the id.
        let owner = serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|value| value["elementId"].as_f64())
            .and_then(|id| to_element_id(id).ok());
        let target = owner.map_or(WindowTarget::Main, |id| self.window_of(id));
        let scripted = crate::context_menu::automation_attached();
        let task = update_window_in(target, move |_view, window, _cx| {
            crate::context_menu::show(&json, &tree.lock().unwrap(), window, scripted)
        })??;
        Ok(AsyncTask::new(task))
    }

    #[napi]
    pub fn cancel_context_menu(&self, request_id: f64) -> Result<()> {
        crate::context_menu::cancel(to_element_id(request_id)?);
        Ok(())
    }

    /// An automation client attached. Context menus opened from now on are
    /// scripted: they take keys only from automation and never open on screen,
    /// so they stay independent of the user's own input and of app focus.
    #[napi]
    pub fn attach_automation(&self) {
        crate::context_menu::attach_automation();
    }

    /// Evaluate an expression in a mounted macOS WebView without blocking JS.
    #[napi(js_name = "evaluateWebviewJavaScript")]
    pub fn evaluate_webview_javascript(
        &self,
        element_id: f64,
        script: String,
    ) -> Result<AsyncTask<crate::native_view::EvaluateJavaScriptTask>> {
        let element_id = to_element_id(element_id)?;
        if !*self.initialized.lock().unwrap() {
            return Err(Error::from_reason(
                "Renderer is not initialized. Call init() first.",
            ));
        }
        let receiver = update_window_in(self.window_of(element_id), move |_view, _window, _cx| {
            crate::native_view::with_registry(|registry| {
                registry
                    .evaluate_javascript(element_id, &script)
                    .map_err(|error| Error::from_reason(error.to_string()))
            })
        })??;
        Ok(crate::native_view::EvaluateJavaScriptTask::new(receiver))
    }

    /// Resolve when the intended macOS WebView document has finished loading.
    #[napi]
    pub fn wait_webview_ready(
        &self,
        element_id: f64,
    ) -> Result<AsyncTask<crate::native_view::WebviewReadyTask>> {
        let element_id = to_element_id(element_id)?;
        if !*self.initialized.lock().unwrap() {
            return Err(Error::from_reason(
                "Renderer is not initialized. Call init() first.",
            ));
        }
        let receiver = update_window_in(self.window_of(element_id), move |_view, _window, _cx| {
            crate::native_view::with_registry(|registry| {
                registry
                    .wait_for_ready(element_id)
                    .map_err(|error| Error::from_reason(error.to_string()))
            })
        })??;
        Ok(crate::native_view::WebviewReadyTask::new(receiver))
    }

    /// Resolve a pending native WebView navigation request.
    #[napi]
    pub fn allow_webview_navigation(&self, element_id: f64, navigation_id: f64) -> Result<()> {
        self.decide_webview_navigation(element_id, navigation_id, true)
    }

    /// Cancel a pending native WebView navigation request.
    #[napi]
    pub fn cancel_webview_navigation(&self, element_id: f64, navigation_id: f64) -> Result<()> {
        self.decide_webview_navigation(element_id, navigation_id, false)
    }

    fn decide_webview_navigation(
        &self,
        element_id: f64,
        navigation_id: f64,
        allow: bool,
    ) -> Result<()> {
        let element_id = to_element_id(element_id)?;
        let navigation_id = to_element_id(navigation_id)?;
        update_window_in(self.window_of(element_id), move |_view, _window, _cx| {
            let resolved = crate::native_view::with_registry(|registry| {
                registry.decide_navigation(element_id, navigation_id, allow)
            });
            if resolved {
                Ok(())
            } else {
                Err(Error::from_reason(format!(
                    "WebView navigation request {navigation_id} is no longer pending"
                )))
            }
        })?
    }
}

/// Context menus off macOS paint inside the app window; see
/// `context_menu_gpui`. Navigation keys reach them through the view's capture
/// listener, and the waiting `MenuTask` resolves when the session settles.
#[cfg(all(not(target_os = "macos"), ui_thread))]
#[napi]
impl SoloRenderer {
    #[napi]
    pub fn show_context_menu(
        &self,
        json: String,
    ) -> Result<AsyncTask<crate::context_menu_gpui::MenuTask>> {
        let tree = self.tree.clone();
        // The menu opens in the owner element's window; `show` validates the id.
        let owner = serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|value| value["elementId"].as_f64())
            .and_then(|id| to_element_id(id).ok());
        let target = owner.map_or(WindowTarget::Main, |id| self.window_of(id));
        let receiver = self.query_window(
            target,
            Some("opening the context menu"),
            move |_view, window, cx| -> Result<std::sync::mpsc::Receiver<Option<String>>> {
                let previous_focus = window.focused(cx);
                let focus = cx.focus_handle();
                let receiver = crate::context_menu_gpui::show(
                    &json,
                    &tree.lock().unwrap(),
                    focus.clone(),
                    previous_focus,
                )?;
                focus.focus(window, cx);
                // Physical keys reach the menu before any key binding or
                // focused input, whichever element currently has focus.
                let weak = cx.weak_entity();
                let subscription = cx.intercept_keystrokes(move |event, window, cx| {
                    if crate::context_menu_gpui::handle_key(&event.keystroke.key) {
                        crate::context_menu_gpui::restore_focus(window, cx);
                        if let Some(view) = weak.upgrade() {
                            view.update(cx, |_view, cx| cx.notify());
                        }
                        cx.stop_propagation();
                    }
                });
                crate::context_menu_gpui::set_interceptor(subscription);
                cx.notify();
                Ok(receiver)
            },
        )??;
        Ok(AsyncTask::new(crate::context_menu_gpui::MenuTask::new(
            receiver,
        )))
    }

    #[napi]
    pub fn cancel_context_menu(&self, request_id: f64) -> Result<()> {
        let request_id = to_element_id(request_id)?;
        let target = self
            .context_menu_owner()
            .map_or(WindowTarget::Main, |id| self.window_of(id));
        self.query_window(
            target,
            Some("cancelling the context menu"),
            move |_view, window, cx| {
                if crate::context_menu_gpui::cancel(request_id) {
                    crate::context_menu_gpui::restore_focus(window, cx);
                    cx.notify();
                }
            },
        )
    }
}

#[cfg(all(not(target_os = "macos"), not(ui_thread)))]
#[napi]
impl SoloRenderer {
    #[napi]
    pub fn show_context_menu(&self, _json: String) -> Result<()> {
        Err(Error::from_reason(
            "Context menus are supported only on macOS, Linux and Windows",
        ))
    }

    #[napi]
    pub fn cancel_context_menu(&self, _request_id: f64) -> Result<()> {
        Ok(())
    }
}

/// `<webview>` on Linux: the same capabilities as macOS, routed through the
/// UI thread's window registry (the view itself lives on the webview
/// thread; see `native_view/webview_linux.rs`).
#[cfg(all(not(target_os = "macos"), ui_thread))]
#[napi]
impl SoloRenderer {
    /// Evaluate an expression in a mounted Linux WebView without blocking JS.
    #[napi(js_name = "evaluateWebviewJavaScript")]
    pub fn evaluate_webview_javascript(
        &self,
        element_id: f64,
        script: String,
    ) -> Result<AsyncTask<crate::native_view::EvaluateJavaScriptTask>> {
        let element_id = to_element_id(element_id)?;
        if !*self.initialized.lock().unwrap() {
            return Err(Error::from_reason(
                "Renderer is not initialized. Call init() first.",
            ));
        }
        let receiver = self.query_window(
            self.window_of(element_id),
            Some("evaluating webview JavaScript"),
            move |_view, _window, _cx| {
                crate::native_view::with_registry(|registry| {
                    registry
                        .evaluate_javascript(element_id, &script)
                        .map_err(|error| Error::from_reason(error.to_string()))
                })
            },
        )??;
        Ok(crate::native_view::EvaluateJavaScriptTask::new(
            receiver,
        ))
    }

    /// Resolve when the intended Linux WebView document has finished loading.
    #[napi]
    pub fn wait_webview_ready(
        &self,
        element_id: f64,
    ) -> Result<AsyncTask<crate::native_view::WebviewReadyTask>> {
        let element_id = to_element_id(element_id)?;
        if !*self.initialized.lock().unwrap() {
            return Err(Error::from_reason(
                "Renderer is not initialized. Call init() first.",
            ));
        }
        let receiver = self.query_window(
            self.window_of(element_id),
            Some("waiting for the webview"),
            move |_view, _window, _cx| {
                crate::native_view::with_registry(|registry| {
                    registry
                        .wait_for_ready(element_id)
                        .map_err(|error| Error::from_reason(error.to_string()))
                })
            },
        )??;
        Ok(crate::native_view::WebviewReadyTask::new(receiver))
    }

    /// Resolve a pending native WebView navigation request.
    ///
    /// Unlike macOS, the decision is fire-and-forget (the `PolicyDecision`
    /// lives on the webview thread): an already-decided request is dropped
    /// rather than reported.
    #[napi]
    pub fn allow_webview_navigation(&self, element_id: f64, navigation_id: f64) -> Result<()> {
        self.decide_webview_navigation(element_id, navigation_id, true)
    }

    /// Cancel a pending native WebView navigation request.
    #[napi]
    pub fn cancel_webview_navigation(&self, element_id: f64, navigation_id: f64) -> Result<()> {
        self.decide_webview_navigation(element_id, navigation_id, false)
    }

    fn decide_webview_navigation(
        &self,
        element_id: f64,
        navigation_id: f64,
        allow: bool,
    ) -> Result<()> {
        let element_id = to_element_id(element_id)?;
        let navigation_id = to_element_id(navigation_id)?;
        self.query_window(
            self.window_of(element_id),
            Some("deciding a webview navigation"),
            move |_view, _window, _cx| {
                let _ = crate::native_view::with_registry(|registry| {
                    registry.decide_navigation(element_id, navigation_id, allow)
                });
                Ok::<(), Error>(())
            },
        )?
    }
}
