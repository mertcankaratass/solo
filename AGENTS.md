# AGENTS.md — Solo Codebase Guide

Solo builds native GPU-accelerated desktop apps from **TypeScript/Solid**
over [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)
(Zed's rendering framework). Solid is the only supported frontend runtime.

```
TypeScript / TSX
      ↓
    Solid          ← custom renderer (@solidjs/babel-plugin, universal mode)
      ↓
@solo/core        ← private, framework-free mutation kernel
      ↓
@solo/native      ← napi-rs bridge, retained tree in Rust
      ↓
     GPUI
```

## Package roles

- **`packages/native`** (`@solo/native`): Rust + napi-rs. Owns the retained
  element tree (`RetainedTree`), GPUI element building (`build_element`,
  `apply_styles`), text selection registry, Tree-sitter syntax
  highlighting (opt-in `syntax-*` features, enabled by `test-support`;
  release builds ship without grammars), markdown/diff rendering, native input editors, motion,
  automation host + GPU-backed test renderer (macOS, Linux), and the frame
  clock.
- **`packages/core`** (`@solo/core`): private, framework-free TypeScript
  implementation. The
  mutation protocol vocabulary (`StyleDesc`, `NativeRenderer`), event-handler
  registry, `wrapWithBatching` (queues ops → one `applyBatch` FFI call),
  event-prop mapping, `MockNativeRenderer`, and the automation
  client/protocol. Application code must not import this package directly;
  it remains framework-free as an internal architectural boundary.
- **`packages/solid`** (`@solo/solid`): Solid custom renderer. `src/runtime.ts`
  is the `moduleName` target for `@solidjs/babel-plugin`
  (`generate: "universal"`);
  every op maps onto a native mutation. Ships `View`/`Text`/`Button`
  primitives, window `render()`, `@solo/solid/automation`,
  `@solo/solid/testing`, `@solo/solid/vite`, and a types-only jsx-runtime.
  This is the only `@solo/*` package application developers import.
- React support was removed; see git history.
- Naming: packages/product are `@solo/*` / Solo; the Rust crate
  (`gpuix-native`), napi binary name and internal symbols like `GpuixView`
  still carry legacy names — renaming them is internal-only churn,
  tracked as follow-up.

## Runtime & mutation model

Description-driven, like GPUI itself:

```
signal write → Solid effects → runtime ops → batching queue
    → microtask flush → applyBatch(json) → RetainedTree → cx.notify → paint
```

- Ops: `createElement`, `appendChild`, `insertBefore`, `removeChild`,
  `setText`, `setStyle`, `setEventListener`, `setCustomProp`,
  `destroyElement`. One `applyBatch` per reactive transaction (microtask).
- Queue raw style/prop objects — do not pre-stringify (double-parse cost).
- Removal detaches; still-detached nodes are destroyed at commit so keyed
  moves can re-insert subtrees within one batch.
- Fine-grained property: one signal write must produce exactly the affected
  op(s) (e.g. one `setText`), never a tree rebuild.

## macOS worker mode

On macOS, a production build (`@solo/solid/vite` with `build.ssr`) emits two
entries: `<name>.js`, a bootstrap, and `<name>.app.js`, the app. The
bootstrap (`packages/solid/src/worker.ts`) calls `enableWorkerMainThread()`,
starts the app in a Bun web `Worker`, and enters `runMainLoop()`, GPUI's
ordinary blocking loop on the process main thread. This is the only macOS
path: `SoloRenderer.init` refuses to run without it, and Node is not
supported on macOS. Compile both files with `bun build --compile`.

- The main thread never waits synchronously on the Worker. Main → Worker
  traffic is events only.
- Forwarding rule: any napi method that touches GPUI thread-locals
  (`MAIN_APP`, `GPUI_WINDOW`, `MAC_APPLICATION`, context-menu state) or needs
  `MainThreadMarker` must start with
  `if worker_main::must_forward() { return on_main(move || …) }`
  (`on_main_async` when no result is needed). Forwarded closures own their
  data; never send raw pointers.
- Exit: every way the Worker ends calls `requestProcessExit(code)` from its
  `exit` handler, which exits the process on main. An AppKit quit emits the
  element-0 `applicationQuitRequested` event; the Worker calls
  `process.exit(0)`, with a 2 s fallback in Rust.
- Use the web `Worker`, not `node:worker_threads`: the latter relays stdio
  through the main thread's event loop, which stops in `runMainLoop`. Don't
  import `node:worker_threads` in code that ships either; the main thread
  passes data through the Worker's `env` (`SOLO_APP_WORKER`).
- Shipped code stays off `node:fs` too: `bun build --compile --trim` keeps
  Bun's fs (about 0.5 MB) for any use. Production builds import the platform
  `.node` directly (`\0solo:native` in `vite.ts`), skipping napi-rs's loader
  and its `readFileSync`; keep `NATIVE_EXPORTS` in step with `_native.ts`.
  Its `NAPI_RS_NATIVE_LIBRARY_PATH` override is then unavailable.
- `solo dev` (`packages/solid/src/cli.ts`, `dev.ts`) adds a supervisor Worker
  between main and the app: Vite rebuilds in watch mode, and each good build
  terminates the app Worker and starts a new one. `enableAppReload()` lets the
  new Worker's `init` reattach (`reattach_macos_application`): it swaps the
  window's root view with `replace_root` and resets commands, menu-bar items,
  native views and scroll state. Anything new that an app installs into
  process-wide native state must be reset there too. The supervisor owns
  process exit: a clean app exit ends the process, a crash waits for the next
  build. Events sent to a terminated Worker's callback are dropped safely
  (Bun finalizes its threadsafe functions).

## Multiple windows

One renderer, one `RetainedTree` and one id space serve every window.
`openWindow()` (`packages/solid/src/root.ts`) mounts a parentless root and
calls `SoloRenderer.openWindow(rootId)`; that root is listed in
`tree.window_roots`, and its id is the window id. The main window paints
`tree.root_id`. On macOS the handles live in `GPUI_WINDOW` and
`SECONDARY_WINDOWS` on the main thread; on Linux they are `UI_WINDOWS` on the
`solo-ui` thread, and JS calls carry a `WindowTarget` that the thread
resolves.

- Element-targeted native calls resolve their window with
  `tree.window_root_of(id)`; window methods take an optional window id
  (`WindowTarget`), and an unknown id is an error, never the main window.
- Per-frame registries (text `REGISTRY`/`PAINTED`, automation `BOUNDS`) are
  keyed by `gpui::WindowId`, so one window's frame reset never clears
  another's. New per-frame state must be keyed the same way and dropped in
  `forget_window_state`. Scroll and virtual-list state lives on each window's
  `SoloView`; napi scroll calls reach it through the element's window.
- Release builds (no `automation` feature) record painted bounds only for
  elements with listeners, scroll containers and their children; context
  menus fall back to the nearest painted ancestor.
- A secondary window closing natively emits `windowClosed` on its root; the
  JS side then disposes the tree. `register_macos_lifecycle` and
  `register_ui_lifecycle` do that cleanup per platform;
  `reattach_macos_application` takes the secondary windows out of the registry
  before closing them, so a reloaded app never receives a stale
  `windowClosed`.
- Close requests use the platform's should-close path: AppKit's
  `windowShouldClose:` on macOS and `install_close_guard` on both. Linux's
  WM close button goes through `PlatformWindow::on_should_close`, and a
  guarded window stays open.
- `TestSoloRenderer` mirrors this with windows in `VisualTestState::secondary`
  (offscreen on macOS, headless on Linux); `createSolidNativeTestRoot`
  registers it as the `openWindow` host through `setWindowHost`.
- A `menuBar` app sets `QuitMode::Explicit`, so closing every window leaves
  the process and Solid state alive and `showWindow`/`reopen_main_window`
  paints the retained tree into a new window. macOS hosts the status item in
  the menu bar (`menu_bar/macos.rs`); Linux publishes a StatusNotifierItem
  over D-Bus through `ksni` (`menu_bar/linux.rs`), created once the window
  exists so a session with no watcher fails `init` instead of running hidden.
  Menu callbacks arrive on the tray's own thread: they only emit element-0
  events or `post_ui_command`, never touch GPUI directly.
- Linux has no native tabs: windows opened with the same
  `tabbingIdentifier` join one native window as tabs of it. `SoloView` holds
  the tabs (`Tab`: root, title, document state, close guard) plus the active
  index, so every window-scoped call resolves its tab through `WindowTarget`
  (`tab_for`/`tab_for_mut`) rather than the view as a whole;
  `renderer/tabs.rs` paints the strip. The registry keeps one entry per tab
  root, several sharing a `WindowHandle` — `UiWindows::all`/`matching` dedupe
  by window id, and a native window closing reports every root it hosted.

## Layout invariants

- gpui's default `display` is Block. Any element using flexDirection/
  flexGrow MUST set `display: "flex"` explicitly (Solid users: put it in
  style). build_div forces it nowhere else.
- Scroll containers get `min-height: 0` (both axes when both scroll) so
  Taffy's automatic minimum size doesn't pin them to content height.
- The retained-tree root div is created unstyled by JS; build_div gives it
  `size_full()` so percentage heights resolve against the window.
- Nested scrolling chains to ancestors by default. Set
  `overscrollBehavior: "contain"` (or its axis-specific variant) on an inner
  scroll container when wheel input must stop there, including at a boundary.
- Every `overflow-x: scroll` uses `restrict_scroll_to_axis()` so vertical
  wheels are not remapped horizontally.
- Filled in-flow children use `block_mouse_except_scroll`; plain `occlude`
  is only for absolute/fixed overlays.
- Client-decorated Linux windows get Solo's titlebar and resize strips from
  `renderer/decorations.rs`, driven by `Window::window_decorations()`:
  a `Decorations::Client` window gets them, a server-decorated one is
  untouched. The wrapper goes *inside* the frame-reset wrapper in
  `SoloView::render`, because text painted before that reset is dropped from
  the paint log and `getPaintedText`.

## Text

All painted strings route through `crate::text` (`selectable_text` /
`chrome_text`) so selection and test assertions can see them. Never
`div().child(string)` in new elements.

## Automation

Apps serve a Playwright-style protocol over stdio whenever stdin is not a
TTY (`serveAutomationStdio`). Methods cover tree lookup (testId/text/type),
click/mouse/keyboard/wheel injection, programmatic scrolling, bounds,
screenshots, and clock control. The public client is
`@solo/solid/automation`;
see `examples/tasks/diagnose-scroll.mts`.

Production builds leave the server out unless `solidUniversal({ automation:
true })` or `SOLO_AUTOMATION=1`: stdio keeps Node's streams in a compiled
binary. `@solo/solid/vite` swaps `automation-host.ts` for `automation-off.ts`,
so keep their exports identical and every stdin/stdout access in the host.

Two renderers sit behind the same protocol. `TestSoloRenderer` is the
GPU-backed native test harness; `SoloRenderer` is a live application, adapted
to the same interface by `liveRendererAsTest`. Keep them symmetrical — a
method added to one is expected on the other.

Keyboard has two dispatch paths and picking the wrong one silently does
nothing:

- `Window::dispatch_keystroke` fills in `key_char` via
  `Keystroke::with_simulated_ime` and routes it to the focused element's input
  handler. **This is the only path that inserts text.** `simulateKeystrokes`
  uses it.
- A bare `KeyDownEvent` dispatched with `window.dispatch_event` fires the
  element's `onKeyDown` listener and any matching key binding, but never
  reaches the text buffer. `simulateKeyDown`/`simulateKeyUp` use it, matching
  `TestSoloRenderer`.

Both need the target focused first: an element only installs its input handler
during paint, and only while focused. `liveRendererAsTest` focuses before
dispatching.

Input and painted-state reads act on the last drawn frame, and focus handles
exist only after a render. A live window draws on its next display frame, so
`liveRendererAsTest` calls `SoloRenderer.flush()` (draw every window now)
before each of them, as `testing.ts` calls `TestSoloRenderer.flush()`.
Without it, a command that follows a mutation sees the previous frame: "no
painted bounds", or keystrokes into an input that never got focus.

Keystrokes are parsed on the calling thread, before the platform split, so a
malformed key reaches the controller as `Unsupported` with the offending
token rather than being swallowed by the `UiCommand` channel.

## Testing

- Headless everywhere: `MockNativeRenderer` records each mutation op —
  assert protocol traffic directly (`lifecycle.test.tsx`).
- GPU-backed: `createSolidNativeTestRoot()` from `@solo/solid/testing` — Metal
  on macOS, wgpu (Vulkan) on Linux. Gate with `hasNativeTestRenderer`.
- Layout ground-truth: `packages/native/tests/layout_probe.rs` draws the
  real builder chain headlessly and asserts ScrollHandle geometry.
- Run: `bun run test` inside packages/solid or packages/core;
  `cargo test --features test-support --lib --test layout_probe` in
  packages/native (plain `cargo test` skips the GPU test-renderer tests).
  Use `bun run test`, not `bun test` (vitest).
- Context-menu tests script their menus by default. Tests that open real
  AppKit menus are opt-in: run them with `SOLO_INTERACTIVE_MENUS=1` on an idle
  machine, since any click or key at the machine can dismiss or steer an open
  menu.

## Native child views (`<webview>`)

`<webview>` is the one element GPUI cannot paint. The web engine owns its
surface and composites *above* GPUI, which clears its (Metal) drawable opaquely
every frame, so anything below it is invisible. On macOS it is a WKWebView
subview in the window's NSView hierarchy; on Linux/X11 it is a WebKitGTK child
X window under GPUI's X window, with GTK driven on its own thread. Wayland has
no way to embed another toolkit's surface, so the placeholder reports an error
there (WPE is not implemented).

```text
<webview url=…>
  → WebviewElement        CustomElement: props, events, destroy
    → WebviewPlaceholder  gpui::Element: takes layout space
      → prepaint(bounds)  authoritative post-layout bounds
        → native_view registry → WKWebView.setFrame:  (macOS)
                                X child resize        (Linux/X11)
```

- GPUI owns layout; the platform view owns pixels and input (AppKit on macOS,
  GTK on Linux). Nothing polls bounds from JS: `prepaint` is inside the
  redraw that a resize triggers, so reflow is automatic.
- macOS: the host NSView comes from the public `Window::window_handle()`
  (`raw-window-handle`), not from GPUI's private `MacWindow` — no fork change.
- macOS measures window coordinates from the bottom-left and GPUI from the
  top-left, both in logical points; every frame goes through `to_native_frame`,
  which is unit tested in `packages/native/src/native_view.rs`. Linux/X11 uses
  top-left logical pixels and scales to physical pixels for the X child window
  in `native_view/webview_linux.rs`.
- New child views implement `NativeViewInstance` and are keyed by Solo element
  ID, so `destroy` (unmount) and `destroy_all` (app quit) are the only two
  cleanup paths.

## Native layout gotchas (each cost us a bug)

- Percentage heights need a *definite* parent height chain up to the window;
  build_div sizes the retained root for this.
- Flex items cannot shrink below content without explicit min-size 0.
- `.on_scroll` listeners see every wheel event in the window — always
  position-check before consuming/stopping propagation.
- A zero-area frame still keeps a WKWebView's web process alive, so
  `update_frame` hides the view instead of leaving it mounted.
- GPUI on macOS stops a window's display link while it is occluded, so a
  covered window paints nothing on its own. `invalidate_window` marks the
  NSView as needing display when `window.is_visible()` is false; without that,
  live automation sees no painted bounds for windows that open behind others.

## Iterating on the Rust side

No native hot reload (`solo dev` reloads app JS only): `require()` of a
`.node` dlopens permanently; the UI thread,
GPU device and registries live in its thread-locals. Use
`bun scripts/dev.ts` to rebuild and rerun screenshot tests (~4 s to fresh
PNGs on macOS). After a native rebuild restart the app.

Cargo treats git-checkout dependencies as immutable — after editing a
checked-out crate (e.g. temporary gpui tracing) clear
`target/release/.fingerprint/<crate>-*` or nothing rebuilds.

## GPUI dependency

Pinned git revision of upstream `zed-industries/zed`, same rev for `gpui`,
`gpui_platform`, `gpui_macos`. No fork. See docs/gpui-dependency.md.
macOS builds the app with `Application::new_inaccessible` until the pinned
revision includes zed-industries/zed#65186 (window close crash); revert it
then.
`rust-toolchain.toml` must match the revision's channel.

## Auto-generated files

Never edit by hand (regenerated by napi builds):
`packages/native/index.d.ts`, `index.js`, `*.node`. Note: Linux/macOS
builds generate different declarations (TestGpuixRenderer is
macOS-gated); restore them with `git checkout` if a local Linux build
rewrites them.

## Releasing

CI and releases are an [OmniShip](https://github.com/octacity-org/omniship)
pipeline. `workflow.py` is the source; `omniship.yaml`, `omniship.lock` and
`.github/workflows/{check,build,ship}.yml` are generated from it. After
editing `workflow.py`, run `omniship generate` and commit the results
together; CI fails (`omniship generate --check`) when they are stale.

- `build.yml` (CI) runs on pull requests and pushes to main: Check (Linux and
  macOS test suites, the `examples/tasks` automation suite on Windows, the
  `Cargo.lock` check), then Build (lean
  `build:release` bindings for all six targets and the macOS
  `solo-context-menu` helpers).
- `ship.yml` runs on a pushed `v*` tag and publishes those Build files as a
  GitHub release; nothing else is released. Bump every package version
  before tagging: the release does not compare the tag with them.

The packages are not published to npm. Public package manifests carry a
`prepublishOnly` guard that aborts a local `npm publish`, while `@solo/core`
is explicitly private, so npm publishing takes a deliberate decision rather
than an accidental version bump. When npm publishing returns, stand up a
versioning workflow (changesets or equivalent) in the same change. There is
no `CHANGELOG.md`: the first release starts its history.

## Examples

- `examples/tasks` — dogfood task manager: store state, keyed list, drag reorder,
  scrolling, input composer, automation regression suite, diagnose driver.
- `examples/result-grid` — `<data-grid>` over 200,000 rows × 40 columns,
  loaded in pages of 500 through `onNeedRows`; automation suite.
- `examples/solid-counter` — minimal counter window.
- `examples/canvas-chart` — live line chart drawn with `<canvas>` draw
  commands.
- `examples/webview-preview` — embedded WKWebView (macOS) or WebKitGTK child
  window (Linux/X11) beside a fully native pane, driven by the three
  `<webview>` events.

## Contributing

1. Rust changes: `packages/native/src/`.
2. TS changes: `packages/core` (private kernel) or `packages/solid` (public
   Solid API and renderer).
3. Keep `@solo/core` free of framework imports and out of application code.
