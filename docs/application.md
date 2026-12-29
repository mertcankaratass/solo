# Application controls

`@solo/solid` exposes app-wide controls and system state that are not tied to
one window.

```tsx
import {
  createKeyboardLayout,
  createThermalState,
  hideApplication,
  restartApplication,
  shouldAutoHideScrollbars,
  Text,
  View,
} from "@solo/solid"

function Status() {
  const thermal = createThermalState()
  const layout = createKeyboardLayout()
  return <View>
    <Text>{thermal() === "nominal" ? "Cool" : `Thermal: ${thermal()}`}</Text>
    <Text>{`Keyboard: ${layout().name}`}</Text>
  </View>
}
```

| function | behavior | platforms |
|---|---|---|
| `hideApplication()` | hides the app (Cmd+H on macOS; hides all open Solo windows on Windows until shown again) | macOS, Windows |
| `hideOtherApplications()` | hides every other app, as Hide Others does | macOS |
| `showAllApplications()` | shows the apps that Hide Others hid, as Show All does | macOS |
| `createThermalState()` | accessor for `"nominal"`, `"fair"`, `"serious"` or `"critical"` | macOS |
| `createKeyboardLayout()` | accessor for the selected input source, `{ id, name }`, such as `{ id: "com.apple.keylayout.US", name: "U.S." }` | macOS, Linux |
| `shouldAutoHideScrollbars()` | true when the desktop hides scroll bars until scrolling | macOS, Linux |
| `restartApplication()` | quits, then opens the app again; see [Restart](#restart) | macOS, Linux |
| `beep()` | plays the system alert sound, for invalid input or a failed action | macOS, Linux, Windows |

## Thermal state and keyboard layout

`createThermalState()` and `createKeyboardLayout()` work like
`createSystemAppearance()`: call them inside a Solid component or owner. The
first value is read at once; later values follow the system's notifications,
without polling. An accessor stops updating when its owner is disposed.

Under `solo dev`, a reload starts the app again, and its accessors read the
current values afresh.

Thermal state reports how hard the system works to stay cool. At `"serious"`
or `"critical"`, consider pausing background work such as indexing or
animations.

`shouldAutoHideScrollbars()` has no change notification, because GPUI offers
none. Read it again when it matters, for example when a view mounts.

## Restart

`restartApplication()` quits the app without calling `onQuitRequest`, then opens
the app bundle again once the old process has exited. JS `exit` handlers run
before the old process ends, as on any quit.

Only a packaged `.app` can restart. Run any other way (`solo dev`, or
`bun app.js`), the executable is `bun` itself, so there is nothing to reopen:
`restartApplication()` throws and the app keeps running.

On Linux the same rule is applied to the running executable: a compiled
`bun build --compile` binary restarts into a new PID of itself, while an app
started with `bun` or `node` throws instead of reopening the runtime.
GPUI's Linux restart waits for this process to exit before re-executing it.
Until the Linux quit path that ends the process lands, the old process can
stay alive with no window after `restartApplication()`; this follows in the
same stack.

## Platforms

macOS has a native feed for every control above. On Linux:

- `createKeyboardLayout()` follows the X11/Wayland keyboard map.
- `shouldAutoHideScrollbars()` reports the desktop's scroll-bar preference.
- `restartApplication()` works only in a compiled app binary, as described
  above.
- `beep()` rings the X11 or Wayland bell of the active window, so it throws
  while no window is open. macOS and Windows play the alert sound with or
  without one.
- `createThermalState()` throws: GPUI always reports `Nominal` on Linux, and a
  value that never changes would look like a reading.
- `hideApplication()`, `hideOtherApplications()` and `showAllApplications()`
  throw: GPUI only logs them on Linux, and silently doing nothing is worse
  than a clear error.

On Windows:

- `hideApplication()` hides every open Solo window (`ShowWindow(SW_HIDE)`),
  removing them from the screen and taskbar while keeping the process and Solid
  state alive. Calling `showWindow()` restores the target window and any other
  windows hidden by `hideApplication()`.
- `hideOtherApplications()` and `showAllApplications()` throw: Windows has no
  system-wide "hide other applications" mechanism, and GPUI's Windows backend
  leaves them unimplemented.
- `createThermalState()` throws: Windows exposes no public user-mode API that
  maps honestly onto the `nominal` / `fair` / `serious` / `critical` thermal
  levels (Win32 effective power modes reflect power-plan sliders rather than
  thermal pressure, and raw thermal zone queries are legacy/OEM-specific), and
  GPUI's Windows backend always reports `Nominal`. Solo throws instead of
  returning a constant reading.
- `beep()` plays the default system sound via `MessageBeep(MB_OK)` with or
  without an open window.
- The other Windows application controls above are untested or unsupported.
## Limits

- Changing the keyboard layout or thermal state is up to the user and the
  system; Solo only reports them.
