# Solo

Native, GPU-rendered desktop apps written in TypeScript and Solid.

Solo renders Solid components straight to the GPU through
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), the UI
framework behind the Zed editor. There is no browser engine and no DOM: your
JSX becomes native elements in a Rust tree, painted with Metal, Vulkan or
DirectX.

Solo's current release is
[`0.7.0`](https://github.com/octacity-org/solo/releases/tag/v0.7.0). It
publishes prebuilt native bindings for six targets, each with and without
automation, test-renderer bindings for macOS and Linux, the macOS menu helpers, and `@solo/solid` and `@solo/native`
package tarballs. There is no npm package, so you build Solo from source or
[use a release](#using-a-release-instead-of-a-checkout). macOS is the
primary platform; see [Platform status](#platform-status).

## Contents

- [Quick start](#quick-start)
- [Requirements](#requirements)
- [How it works](#how-it-works)
- [What you can build](#what-you-can-build)
- [Development loop](#development-loop)
- [Shipping an app](#shipping-an-app)
- [Automation](#automation)
- [Testing](#testing)
- [Platform status](#platform-status)
- [Current boundaries](#current-boundaries)
- [Packages](#packages)
- [Acknowledgements](#acknowledgements)

## Quick start

```bash
git clone https://github.com/octacity-org/solo.git
cd solo
bun install
bun run build                  # native addon, then @solo/solid
cd examples/solid-counter
bun run start                  # vite build, then bun dist/index.js
```

The first native build compiles GPUI and takes a few minutes.

An app is a Solid component passed to `render()`:

```tsx
import { createSignal } from "solid-js"
import { render, View, Text, Button } from "@solo/solid"

function Counter() {
  const [count, setCount] = createSignal(0)
  return (
    <View style={{ display: "flex", gap: 12 }}>
      <Text>{count()}</Text>
      <Button onClick={() => setCount((v) => v + 1)}>Increment</Button>
    </View>
  )
}

render(() => <Counter />, { title: "Counter", width: 480, height: 320 })
```

and a Vite config that compiles JSX for Solo:

```ts
import { defineConfig } from "vite"
import { solidUniversal } from "@solo/solid/vite"

export default defineConfig({
  plugins: [solidUniversal()],
  build: { ssr: "index.tsx", outDir: "dist", target: "node20" },
})
```

Applications import only `@solo/solid`, plus `solid-js` (Solid 2,
`2.0.6`).

### Using a release instead of a checkout

Releases after 0.4.0 also attach `solo-solid-<version>.tgz` and
`solo-native-<version>.tgz`. The native tarball is only the loader. Point
`@solo/native` at it with `overrides`, so `@solo/solid`'s dependency on it does
not go to npm:

```json
{
  "dependencies": { "@solo/solid": "./vendor/solo-solid-0.7.0.tgz" },
  "overrides": { "@solo/native": "./vendor/solo-native-0.7.0.tgz" }
}
```

Then put your platform's binding from the same release beside the loader, as
`node_modules/@solo/native/solo-native.<platform>.node` (for example
`solo-native.darwin-arm64.node`). Each platform has two: `solo-native.*.node`
is the lean one for shipping, and `solo-native-automation.*.node` adds the
automation server that `solidUniversal({ automation: true })` and
`@solo/solid/automation` tests drive; rename it to `solo-native.*.node` when
you copy it. From 0.7.0, macOS and Linux also have
`solo-native-testing.*.node`, with the test renderer that
`@solo/solid/testing` needs; Windows `solo-native-testing.*.node` bindings
ship in releases after 0.7.0. Use it the same way, for tests only: it is
larger and must not ship in an app. On Windows, the test renderer uses wgpu's
Vulkan/OpenGL backends and requires a Vulkan or OpenGL driver (such as a GPU
driver or Mesa lavapipe). On macOS, an app with context menus also needs
`solo-context-menu.darwin-<arch>` from the release in the same directory.

Tests of an installed Solo also need Vitest to process Solo and Solid itself.
Otherwise Solid's server build loads, and signals never update the window:

```ts
// vitest.config.ts
import { solidUniversal } from "@solo/solid/vite"

export default {
  plugins: [solidUniversal()],
  test: {
    server: {
      deps: { inline: [/@solo\/solid/, "solid-js", "@solidjs/signals", "@solidjs/universal"] },
    },
  },
}
```

## Requirements

| Tool | Version |
|---|---|
| Bun | required to run apps; Node is not supported on macOS |
| Rust | 1.98.1, pinned in `rust-toolchain.toml` to match GPUI |
| Xcode Metal Toolchain (macOS) | `xcodebuild -downloadComponent MetalToolchain` |

## How it works

```mermaid
flowchart TD
    App["Your app (TSX + Solid)"]
    Solid["@solo/solid: Solid custom renderer"]
    Core["@solo/solid core: mutation batching, events (internal)"]
    Native["@solo/native: retained element tree in Rust (napi-rs)"]
    GPUI["GPUI: layout and GPU painting"]

    App --> Solid --> Core --> Native --> GPUI
```

Solo is description-driven. Solid never keeps a JavaScript DOM. Each reactive
update queues the smallest set of native mutations (`createElement`,
`appendChild`, `setText`, `setStyle`, and so on), and one `applyBatch` call
per microtask sends them to Rust. A signal that changes one label produces
one `setText`, not a re-render.

Native events arrive by element id and dispatch to your Solid handlers.

On macOS, GPUI owns the process main thread and your app runs in a Bun
`Worker`. A production build emits two files for this: `index.js`, which
starts the native loop, and `index.app.js`, your app.

## What you can build

**Elements.** `View`, `Text`, `Button`, `VirtualList` and `DataGrid`
components, plus the native elements `div`, `text`, `img`, `svg`, `canvas`, `input`,
`textarea`, `anchored`, `code`, `diff` (unified patches), `markdown` (GFM),
`virtual-list`, `data-grid` and `webview` (a real WKWebView on macOS, a WebKitGTK child
window on Linux/X11, WebView2 on Windows).

**Styling.** A CSS-like subset (`StyleDesc`) applied natively: flexbox,
borders (`borderWidth`, per-side widths, `borderColor`, `borderStyle: "solid" | "dashed"`),
shadows (`boxShadow` as an object, array of objects, or CSS string), linear
gradients (`background: "linear-gradient(<angle>, <stop>, <stop>)"`), opacity,
pseudo-states (`hover`, `active`, `focus`, `focusVisible`, `dragOver`, `fileDragOver`),
scrolling, and text styles (`fontStyle: "normal" | "italic"`,
`textDecoration: "none" | "underline" | "line-through"`, weight, family,
alignment, line height, and clamping). GPUI's default `display` is block, so
set `display: "flex"` wherever you use flex properties.

**Large lists.** `VirtualList` mounts only the rows near the viewport:

```tsx
<VirtualList
  items={entries()}
  key={(entry) => entry.path}
  estimatedItemHeight={30}
  overdraw={300}
  renderRow={(entry) => <Row entry={entry} />}
/>
```

Rows outside the mounted range paint as placeholders at the estimated height,
so a row can appear one frame after it scrolls into view. The row holding
focus stays mounted.

**Large tables.** `DataGrid` is for tables too wide or long for a list of
row components, such as query results. It keeps the cell strings in native
memory and paints only the cells in view, so scrolling runs no JavaScript.
The app loads rows when the grid asks for them:

```tsx
let grid!: DataGridController
<DataGrid
  ref={(controller) => (grid = controller)}
  columns={[{ key: "id", width: 80, align: "end" }, { key: "name" }, { key: "email" }]}
  rowCount={total()}
  frozenColumns={1}
  onNeedRows={async ({ start, end }) => grid.setRows(start, await fetchRows(start, end))}
/>
```

The header row and `frozenColumns` stay in place. Rows not loaded yet paint
as placeholders. Cells are strings or `null`, which paints as NULL. Users
can select cells by click, drag, Shift and Cmd/Ctrl-click, or with the
arrow keys. Cmd/Ctrl+C copies the selected cells as tab-separated text, and
dragging a header edge resizes a column. `onCellContextMenu` and
`onCellDoubleClick` report the cell's row, column key and window position,
which `createContextMenu().show()` takes as its anchor; a right click
selects the cell first unless it is already selected. A `theme` prop sets
its colours and font. The `ref` is a
`ScrollController` whose `scrollToItem` takes a row, plus `setRows`,
`clearRows`, `getSelection` and `setSelection`. On an M1 MacBook Pro,
a 40-column grid scrolling at 3,000 px/s takes about 4 ms per frame (p95);
the same table built on `VirtualList` takes about 40 ms. See
[`examples/result-grid`](examples/result-grid) for 200,000 rows loaded in
pages of 500.

**Drawing.** `<canvas>` paints a list of draw commands: rectangles,
circles, lines, SVG paths (`M L H V Q C A Z`) and text, with fills, strokes
and dashes. Coordinates are local to the element, and drawing is clipped to
its bounds. Compute the list from signals; a new list repaints on the next
frame without touching the rest of the tree:

```tsx
const commands = createMemo((): CanvasCommand[] => [
  { op: "rect", x: 0, y: 0, width: 320, height: 160, radius: 6, fill: "#181825" },
  { op: "path", d: toPath(values()), stroke: "#89b4fa", lineWidth: 2 },
  { op: "line", x1: 0, y1: 80, x2: 320, y2: 80, stroke: "#313244", dash: [4, 4] },
  { op: "circle", cx: 300, cy: 40, r: 4, fill: "#f5c2e7" },
  { op: "text", x: 312, y: 150, text: "today", align: "end", baseline: "bottom" },
])
<canvas commands={commands()} style={{ width: 320, height: 160 }} />
```

Rectangle and circle strokes are drawn inside the shape, like a border.
Text takes its colour, size, weight and family from the element's style
unless the command sets them. A command that does not parse is skipped
with a warning. `CanvasCommand` lists every field; see
[`examples/canvas-chart`](examples/canvas-chart) for a live chart.

**Drag and drop.** Mark an element `draggable` and give it the value to
carry as `dragData`. Targets receive that value as `data` in `onDrop`:

```tsx
<For each={items()}>
  {(item, index) => (
    <View
      draggable
      dragData={index()}
      onDrop={(event) => move(event.data as number, index())}
      style={{ height: 32, dragOver: { backgroundColor: "#313244" } }}
    >
      <Text>{item.title}</Text>
    </View>
  )}
</For>
```

While the pointer moves, a translucent copy of the source's box follows it.
The value stays in native code during the drag and is any JSON value.
Sources get `onDragStart` and `onDragEnd`. Targets get `onDragOver` on
every pointer move (with `x`, `y` and `data`, to work out an insertion
point) and `onDragLeave` when the pointer leaves or the drag ends over
them. Only the innermost target under the pointer gets `onDrop`. The
`dragOver` style applies while an in-app drag hovers the element. A click
that does not move is still a click. With `dragFiles`, the element's files
can also be dropped into other apps, on macOS and Wayland; see
[Dropping files onto elements](docs/file-drop.md#dragging-files-out). [`examples/tasks`](examples/tasks) reorders its rows this
way.

**Form controls.** Solo ships controlled form components. Each takes its
value as a prop and reports changes through `onChange`. Each works with the
mouse and with the keyboard alone:

```tsx
const [done, setDone] = createSignal(false)
const [filter, setFilter] = createSignal("all")
<Checkbox checked={done()} onChange={setDone} label="Done" />
<Select
  options={[{ value: "all", label: "All" }, { value: "done", label: "Done" }]}
  value={filter()}
  onChange={setFilter}
/>
```

| Component | Props | Keyboard |
|---|---|---|
| `Checkbox`, `Switch` | `checked`, `onChange(checked)`, `label` | Space or Enter toggles |
| `RadioGroup` | `options`, `value`, `onChange(value)`, `direction` | Arrow keys move the selection, wrapping at the ends |
| `Select` | `options`, `value`, `onChange(value)`, `placeholder` | Space, Enter or an arrow opens it; arrows, Home and End move; Enter picks; Escape or Tab closes |
| `Slider` | `value`, `onChange(value)`, `min`, `max`, `step` | Arrows step; Home and End jump to the ends |
| `Tooltip` | `content`, `delay` (ms, default 500), `side`, children | Shows while its children hover or hold focus |
| `Popover` | `open`, `onOpenChange(open)`, `trigger`, children, `side`, `align` | Space or Enter on the trigger toggles; Escape closes |
| `Dialog` | `open`, `onOpenChange(open)`, `title`, children | Tab and Shift-Tab stay inside; Escape closes; focus goes back to where it was |

`options` is a list of `{ value, label }`. A `Select` list, a `Popover` and
a `Dialog` paint inside the window, above the rest of the tree; a click
outside them closes them. A `Dialog` covers the window with a dimmed scrim.
They nest: a `Select` inside a `Dialog` or `Popover` may reach past its
panel, and Escape closes only the innermost one that is open.

Every control takes `style`, merged over its root, and `testId`. Parts get
derived test ids: `<testId>-option-<i>` for radio and select options,
`<testId>-list` for an open select list, `<testId>-thumb` for a slider
thumb and `<testId>-trigger` for a popover trigger. The default look uses
the same tokens as the native components and follows the system's light or
dark appearance. A `theme` prop overrides tokens (`bg`, `border`, `text`,
`textMuted`, `accent`) or pins `appearance: "light" | "dark"`.
[`examples/tasks`](examples/tasks) uses `Checkbox`, `Select` and `Tooltip`.

The controls are built from plain elements, and these element props are
available to your own components too:

- `trapFocus` keeps Tab and Shift-Tab inside the element while it is
  mounted, focuses its first tab stop when it mounts and gives focus back
  when it unmounts.
- `onFocusIn` and `onFocusOut` fire when focus enters or leaves the element
  or any descendant. `onFocus` and `onBlur` fire for the element itself.
  Focus events fire only while the window is active.
- `cover` on `<anchored>` stretches it over the whole window, for scrims
  and modal layers.
- `pointerCapture` keeps the element's `onMouseMove` and `onMouseUp` firing
  after a left-button press on it, wherever the pointer goes, until the
  button is released. `Slider` uses it, so a drag keeps following the
  pointer outside the slider and the window.
- Each of `onClick`, `onMouseDown`, `onMouseUp` and `onMouseMove` goes to
  the innermost element under the pointer that listens for it, so a button
  inside a clickable row takes its own clicks and the row gets the rest,
  over filled children too. Hover and active styles, `cursor`,
  `onMouseEnter` and `onMouseLeave` apply to every element under the
  pointer. A filled element blocks the pointer only for what it is painted
  over outside its own subtree; give such an overlay
  `pointerEvents: "none"` to let the pointer through.

**Motion.** The `motion` prop animates an element's style natively, every
frame, without running JavaScript:

```tsx
<For each={toasts()}>
  {(toast) => (
    <View
      motion={{
        initial: { opacity: 0, translateY: 12, backgroundColor: "#313244" },
        animate: { opacity: 1, translateY: 0, backgroundColor: "#45475a" },
        exit: { opacity: 0, translateX: 40 },
        transition: { duration: 0.2, ease: "easeOut" },
      }}
    >
      <Text>{toast.text}</Text>
    </View>
  )}
</For>
```

- `initial` is where a new element starts (`false` starts it at `animate`).
  A new `animate` value animates from wherever the element is now.
- Animatable: `width`, `height`, `opacity`, `top`, `right`, `bottom`, `left`,
  `borderRadius`, `backgroundColor`, `borderColor`, `color`, `translateX` and
  `translateY`. Colours blend in OKLab, so a midpoint keeps its lightness.
  A translate moves the element after layout; its siblings stay where they
  are.
- `exit` is where the element animates to after it is removed. It stays on
  screen in its old place for the transition, then the native tree destroys
  it. Solid is done with it at once, so its listeners, focus and dragging are
  gone during the exit, and the pointer passes through it to what is
  behind. A keyed move, where the element is removed and
  inserted again in the same update, does not exit.
- `transition` takes `duration` and `delay` in seconds (0.3 and 0 by
  default) and `ease`: `"linear"`, `"ease"`, `"easeIn"`, `"easeOut"` (the
  default), `"easeInOut"` or cubic-bezier points `[x1, y1, x2, y2]`.
- `exit` works for children of a `div` or `View`. A `VirtualList` or other
  native element that lays out its own children destroys a removed child at
  once.
- Tests can step an animation: pause the test renderer's clock with
  `clockPause()`, then `clockFastForward(ms)` and `flush()` to draw the frame
  at that time.

**Scrolling.** Nested scroll containers pass wheel input to their ancestors.
Set `overscrollBehavior: "contain"` (or `overscrollBehaviorX` /
`overscrollBehaviorY`) to stop it at an inner container.

To scroll from code, take the `ref` of a `View` whose style scrolls, or of a
`VirtualList` or `DataGrid`. It is a `ScrollController`:

```tsx
let results!: ScrollController
<VirtualList ref={(list) => (results = list)} items={rows()} renderRow={renderRow} />

results.scrollToItem(500)      // the least scroll that shows item 500
results.scrollTo({ y: 0 })     // an axis left out keeps its offset
results.scrollOffset()         // { x, y }
```

Offsets are positive pixels, like DOM `scrollLeft`/`scrollTop`. An offset
past the end is clamped to the content when the next frame lays it out. On
a `View` that does not scroll, `scrollOffset()` returns `{ x: 0, y: 0 }`
and the other methods do nothing.

To follow where it is scrolled to, use `onScrollChange` on the same
elements. It reports the painted offset (`scrollX`, `scrollY`) and how far
each axis can scroll (`maxScrollX`, `maxScrollY`; 0 for an axis that does
not scroll), at most once per frame. It fires for any cause: the wheel, the
scrollbar, `scrollTo`, `scrollToItem`, `followTail`, or content that grows
or shrinks under the offset. Content that overflows is reported on the
first frame. `onScroll`
is different: it is the raw wheel input. A header that follows a body
through `onScrollChange` is drawn a frame behind it.

**Layout measurement.** Pass `onLayout` to any element to receive its painted
bounds (`x`, `y`, `width`, `height`) in window coordinates. It fires on the
first painted frame and whenever the bounds change, at most once per frame,
and works in release builds without automation enabled. Reacting to `onLayout`
by changing layout takes effect on the following frame.

**Text measurement.** `measureText(texts, font)` returns how wide each
string paints on one line, in pixels, shaped by the same text system as
`<text>` and `DataGrid`. It needs no frame, so a column can be sized to its
content before it paints:

```ts
const widths = measureText(values, { fontSize: 13 })
const width = Math.ceil(Math.max(...widths)) + 16
```

**Syntax highlighting.** Tree-sitter highlighting for `code`, `diff` and
markdown code blocks is opt-in: build `@solo/native` with a `syntax-*`
feature (`syntax-all` adds every grammar, about 8 MB). Without one, code
renders as plain text.

**Text editors.** `<input>` and `<textarea>` report each change as edits with
a revision, report caret and selection moves, keep the caret when `value`
changes, and take edits, selections and highlights from code through their
`ref`, so an app can highlight with any tokenizer or parser it chooses.
`captureKeys` hands keys such as Up, Down, Enter and Tab to the app, for a
completion list driven from the keyboard. `masked` hides the text of a
password `<input>`. For documents, a `<textarea>` can insert lines on Enter and
indent on Tab, set its scroll position, style text with bold, larger sizes and
backgrounds, and underline misspelled words. See
[text-editor.md](docs/text-editor.md).

**Markdown.** `<markdown>` draws GFM, images from files, checkboxes the app can
act on, footnotes and common HTML tags, lists its headings and scrolls to them,
and builds only the visible part of a long document. See
[markdown.md](docs/markdown.md).

**Desktop integration.** Everything below works on macOS. Linux and Windows
coverage is listed under [Platform status](#platform-status).

| Feature | API | Guide |
|---|---|---|
| More windows sharing app state | `openWindow()` | [multiple-windows.md](docs/multiple-windows.md) |
| Screens, and opening a window on one | `getScreens()`, `onScreensChanged()`, the `screen` window option | [multiple-windows.md](docs/multiple-windows.md#screens) |
| Fullscreen, minimize, background and size of an open window | `toggleFullscreen()`, `minimize()`, `setBackground()`, `resize()` | [multiple-windows.md](docs/multiple-windows.md#window-state) |
| Confirm before a window closes | `onCloseRequest`, `requestClose()` | [multiple-windows.md](docs/multiple-windows.md#close-requests) |
| Unsaved-changes marker and title-bar file icon | `setDocumentEdited()`, `setDocumentPath()` | [multiple-windows.md](docs/multiple-windows.md#document-windows) |
| Window tabs | `tabbingIdentifier`, `setTabbingIdentifier()`, `toggleTabOverview()` | [multiple-windows.md](docs/multiple-windows.md#window-tabs) |
| App-drawn titlebars that drag and double-click like the system one | `windowDragRegion`, `appOwnsTitlebarDrag` | [multiple-windows.md](docs/multiple-windows.md#custom-titlebars) |
| Context menus | `createContextMenu()` | [context-menus.md](docs/context-menus.md) |
| Application commands | `registerApplicationCommand()` | [application-commands.md](docs/application-commands.md) |
| Menu-bar apps that outlive their windows | `render(..., { menuBar })`, `configureMenuBar()` | [menu-bar-apps.md](docs/menu-bar-apps.md) |
| Reopen on the app-icon click | `onApplicationReopen()` | [menu-bar-apps.md](docs/menu-bar-apps.md#getting-the-window-back) |
| Alerts | `showAlert()` | [alerts.md](docs/alerts.md) |
| Notification Center notifications and their buttons | `showNotification()`, `dismissNotification()`, `onNotificationResponse()` | [notifications.md](docs/notifications.md) |
| Open, folder and save dialogs | `selectFiles()`, `selectSavePath()` | [file-dialogs.md](docs/file-dialogs.md) |
| Files dropped from Finder | `onFileDrop`, `fileDragOver` style | [file-drop.md](docs/file-drop.md) |
| Deep links and opened files | `onOpenUrls()`, `registerUrlScheme()` | [deep-links.md](docs/deep-links.md) |
| Dock reopen, menu and recent documents | `onApplicationReopen()`, `configureDockMenu()`, `addRecentDocument()` | [dock.md](docs/dock.md) |
| App data, config, cache and log directories; bundled resources; app name and version | `appPaths()`, `ensureDir()`, `appInfo()` | [app-directories.md](docs/app-directories.md) |
| URLs, clipboard, Finder, Trash | `openExternalUrl()`, `readClipboardText()`, `writeClipboardText()`, `openPath()`, `revealPath()`, `moveToTrash()` | [desktop-actions.md](docs/desktop-actions.md) |
| Light and dark mode | `createSystemAppearance()` | [system-appearance.md](docs/system-appearance.md) |
| Hide, restart, alert sound, thermal state, keyboard layout, scroll-bar preference | `hideApplication()`, `restartApplication()`, `beep()`, `createThermalState()`, `createKeyboardLayout()`, `shouldAutoHideScrollbars()` | [application.md](docs/application.md) |

## Development loop

```bash
cd examples/solid-counter
bun run dev                    # runs `solo dev`
```

On macOS, `solo dev` rebuilds on save and restarts only the app's Worker. On
Linux and Windows it runs the app as a child process and replaces it after each good
build; a crash waits for the next build, a clean exit ends the session.
The process, GPUI and the window stay up, and the counter repaints about
0.4 s after a save. App state starts fresh on each reload.

Rust changes need a native rebuild and an app restart. For native work,
`bun run dev` at the repository root rebuilds the addon and reruns the
screenshot tests.

## Shipping an app

Configure your app metadata in `package.json` and run `solo package`:

```json
{
  "name": "tasks",
  "version": "0.1.0",
  "solo": {
    "name": "Tasks",
    "identifier": "dev.solo.tasks",
    "icon": {
      "macos": "assets/icon.icns",
      "linux": "assets/icon.png"
    },
    "urlSchemes": ["solo-tasks"]
  }
}
```

```bash
solo package
```

- **macOS:** builds `dist/<Name>.app` (including `Info.plist`, icon, URL
  schemes, and the context-menu helper when present) and a ULMO-compressed
  `dist/<Name>.dmg`. Signs ad hoc by default; set `SOLO_SIGN_IDENTITY` (or
  `APPLE_SIGN_IDENTITY`, plus optional `SOLO_ENTITLEMENTS`) to sign with a
  Developer ID and hardened runtime (when `SOLO_ENTITLEMENTS` is unset, Solo
  supplies default entitlements for the main executable: JIT for Bun's
  JavaScriptCore, and `com.apple.security.cs.disable-library-validation`,
  without which the app can't load Solo's native addon and quits at launch; a
  custom file must include them too). Add notarization credentials
  (`SOLO_NOTARY_PROFILE`, or `APPLE_ID` + `APPLE_TEAM_ID` +
  `APPLE_APP_SPECIFIC_PASSWORD`, or `APPLE_API_KEY` + `APPLE_API_KEY_ID` +
  `APPLE_API_ISSUER`) to submit via `notarytool` and staple the `.dmg`.
- **Linux:** compiles the executable with a freedesktop `.desktop` entry and
  optional `.png`/`.svg` icon into `dist/<slug>-<version>-linux-<arch>.tar.gz`.

To compile manually without `solo package`, build with Vite and list both
outputs as Bun entrypoints (Bun embeds a Worker only when listed):

```bash
vite build
bun build dist/index.js dist/index.app.js --compile --trim --minify --outfile MyApp
```

The native addon is embedded in the executable. `--trim` leaves out Bun's
command line, which an app never uses; on Bun 1.5 it about halves the
executable.

An app can start Workers of its own. Import the Worker's module with
`?worker&inline` so Vite bundles it into the app (add
`/// <reference types="vite/client" />` for its type):

```ts
import Parser from "./parser.ts?worker&inline"
const parser = new Parser()
```

`new Worker(new URL("./parser.ts", import.meta.url))` is not bundled and
fails in the compiled executable; the build warns about it.

For the smallest app:

- Build the native addon with `bun run build:release` in `packages/native`.
  This leaves out test support and syntax grammars.
- Compile with `--aot --trim` on a Bun build that supports them (a Bun canary
  at the time of writing).

Built that way, the counter example is a single 40,215,634-byte (40.2 MB)
executable. On macOS, an app that uses context menus also ships the
389,088-byte menu helper next to it; inside an `.app`, it goes in
`Contents/Resources`. Linux and Windows menus are drawn in-window and need nothing extra.

## Automation

Solo apps speak a Playwright-style automation protocol over stdio. It covers
element lookup by test id, text or type; clicks, mouse, keyboard and wheel
input; scrolling; bounds; screenshots; and clock control. An app serves it
whenever its stdin is not a TTY. Use the client from
`@solo/solid/automation`; [`examples/tasks/diagnose-scroll.mts`](examples/tasks/diagnose-scroll.mts)
is a working driver.

Development and test builds always include the server. Production builds
leave it out, since it keeps Node's stdio streams in the app (about 5.9 MB of
the tasks app's executable). Build with `SOLO_AUTOMATION=1 vite build`, or
pass `solidUniversal({ automation: true })`, when tests need to drive a
production build.

## Testing

```bash
cd packages/solid && bun run test       # vitest; use `bun run test`, not `bun test`
cd packages/native && cargo test --features test-support --lib --test layout_probe
```

- `MockNativeRenderer` records every mutation, so tests can assert protocol
  traffic on any platform.
- On macOS, Linux and Windows, `createSolidNativeTestRoot()` from
  `@solo/solid/testing` drives a GPU-backed test renderer (Metal on macOS,
  wgpu Vulkan/OpenGL on Linux and Windows; Windows requires a Vulkan or OpenGL
  driver, or Mesa lavapipe in headless CI): real frames, hit testing, selection
  and screenshots. A few native tests are skipped on Linux and Windows where
  GPUI's headless test platform cannot drive the behavior yet;
  each skip names the reason.
- Tests that open real, on-screen context menus are skipped unless
  `SOLO_INTERACTIVE_MENUS=1` is set. Run them on an idle machine, since a
  click or key at the computer can dismiss an open menu.

## Platform status

| Platform | Status |
|---|---|
| macOS | Primary. Windows, input, desktop APIs, `<webview>`, live automation and the GPU test renderer. |
| Linux (Wayland, X11) | Windows and physical input, multiple windows (Solo-drawn tabs, document markers, close requests, window state, screens), client-side decorations, in-window context menus and alerts, status-item menu-bar apps, portal file dialogs, desktop actions and clipboard, freedesktop Trash and recent documents, system appearance, deep links and single-instance launches, Secret Service credential storage, system notifications, `solo dev`, compiled production builds, live automation and the GPU test renderer. Platform limits are listed under [Current boundaries](#current-boundaries). |
| Windows | Partial. A window with input, live automation and the GPU test renderer, multiple windows (Solo-drawn tabs, document markers, close requests, window state, screens), Action Center notifications, Credential Manager storage, notification-area (tray) menu-bar apps, in-window context menus and alerts, file dialogs, file drop, application commands (as key bindings), system appearance, `<webview>` (WebView2), deep links and single-instance launches, app directories, desktop actions, clipboard, `beep` and `solo dev`. Missing APIs are listed under [Current boundaries](#current-boundaries). |

Every platform builds in CI. The macOS, Linux and Windows test suites run in CI,
including the `examples/tasks` live automation suite and the `@solo/solid`
GPU-backed native suites.

## Current boundaries

- Not published to npm. A pushed `v*` tag publishes a GitHub release with
  lean and automation-enabled native bindings for all six targets, the macOS
  menu helpers, and tarballs of `@solo/solid` and `@solo/native`'s loader.
- Desktop integration is the same on macOS and Linux: desktop actions, file
  dialogs, alerts, multiple windows, window tabs, document windows, menus and
  the application controls all work. The macOS Dock menu and tab overview
  have no Linux counterpart: `configureDockMenu` and `toggleTabOverview`
  throw, and `onApplicationReopen` runs on a status-item click instead.
- Linux platform limits: live automation screenshots need X11;
  `createThermalState` throws (GPUI has no Linux thermal feed).
- Windows has no `addRecentDocument`, `createThermalState` (Windows exposes no
  public user-mode API that maps onto the four thermal levels, and GPUI always
  reports `Nominal`), or `hideOtherApplications`/`showAllApplications`. Those
  APIs throw or reject. `hideApplication` hides the app's own windows until
  shown again, and `configureDockMenu` populates the taskbar Jump List.
- `<webview>` is WKWebView on macOS, a WebKitGTK child window on Linux/X11
  and WebView2 on Windows. Embedding another toolkit's surface is impossible
  on Wayland, so Linux on Wayland shows a clear error instead. Windows
  reports an error when the WebView2 runtime is missing.
- Native code has no hot reload: Rust changes need a rebuild and restart.
- Solid is the only supported frontend. React support was removed.

## Packages

| Package | Role |
|---|---|
| [`@solo/solid`](packages/solid) | The public package: components, `render()`, `solo` CLI, Vite plugin, automation client and test helpers. Its framework-free kernel (mutation protocol, batching, event registry, mock renderer) lives in `src/core/`. |
| [`@solo/native`](packages/native) | Internal Rust and napi-rs addon: retained tree, GPUI elements, text, automation host, test renderer. |

| Example | Shows |
|---|---|
| [`examples/solid-counter`](examples/solid-counter) | The smallest app |
| [`examples/canvas-chart`](examples/canvas-chart) | A live line chart drawn with `<canvas>` |
| [`examples/tasks`](examples/tasks) | A task manager: store state, keyed lists, scrolling, input, automation tests, packaging |
| [`examples/result-grid`](examples/result-grid) | A `DataGrid` over 200,000 rows × 40 columns loaded in pages, with automation tests |
| [`examples/webview-preview`](examples/webview-preview) | A native web view beside a native pane (macOS, Linux/X11) |

GPUI comes from a pinned revision of upstream `zed-industries/zed`; see
[docs/gpui-dependency.md](docs/gpui-dependency.md).

## Acknowledgements

Solo began as a fork of GPUIX and has since become an independent,
Solid-first desktop framework on GPUI. Inherited license notices are kept in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
