# Dropping files onto elements

Any element can accept files and folders dragged in from outside the app,
for example from Finder or Thunar. `onFileDrop` receives their absolute
paths, and the `fileDragOver` style highlights the element while a drag
hovers it.

```tsx
<div
  style={{
    padding: 24,
    borderWidth: 2,
    borderColor: "#45475a",
    fileDragOver: { borderColor: "#89b4fa", backgroundColor: "#1e1e2e" },
  }}
  onFileDrop={(event) => importFiles(event.paths ?? [])}
>
  Drop images here
</div>
```

## The event

- `event.paths` lists the absolute paths, in the order the platform reports
  them. Folders are included as paths; Solo does not expand, read or validate
  them. A path that is not valid UTF-8 is converted lossily.
- `event.x` and `event.y` are the drop point in window coordinates.
- The innermost element under the pointer with `onFileDrop` takes the drop.
  Its ancestors do not also receive it.
- A drop on an area without `onFileDrop` does nothing.

## The highlight

`fileDragOver` is a pseudo-style like `hover` and `active`: GPUI applies it
natively, with no JS round trip, while files hover the element, and removes it
when they are dropped or dragged away. It is applied at paint time, after
layout, so use properties that change how the element paints, such as
`backgroundColor`, `borderColor` or `opacity`. Size and spacing properties in
it have no effect.

## Platforms

macOS delivers drops through AppKit's dragging destination protocol. Linux
uses the windowing backend's own protocol: X11's XDND (GPUI's X11 client
handles `XdndEnter`/`XdndDrop` and turns the URIs into `ExternalPaths`), and
Wayland's `wl_data_device` drag-and-drop on the compositor's side. Windows
uses OLE drag and drop (GPUI's Windows backend registers an `IDropTarget` on
the window, reads `CF_HDROP` paths, and maps screen coordinates into logical
window coordinates). All three paths produce the same `ExternalPaths` value,
so `onFileDrop`, `event.paths` and `fileDragOver` behave identically.

Drops from some file managers arrive as plain text rather than `text/uri-list`.
GPUI exposes only URI lists, so those drops are ignored; Solo does not guess
a path from arbitrary text. Dragging from the desktop's file manager is the
supported case.

## Current boundaries

- On Linux and Windows a `<webview>` is a native view above GPUI, so files
  dragged over it go to the web view, not to Solo. The elements underneath or
  around it receive no drop or highlight in that area.
- Dragging elements within the app is separate: see `draggable` and
  `onDrop` under "Drag and drop" in the README.

## Dragging files out

A `draggable` element with `dragFiles` offers those files to other apps, for
example to copy them into a Finder window or attach them to a message:

```tsx
import { canDragFilesOut } from "@solo/solid"

<View
  draggable
  dragData={file.id}
  dragFiles={canDragFilesOut() ? [file.path] : undefined}
>
  <Text>{file.name}</Text>
</View>
```

- `dragFiles` lists absolute paths of files and folders that exist on disk.
  Paths that are gone when the drag leaves the window are skipped. Content
  that is not on disk yet cannot be dragged out.
- Inside the window nothing changes: it is the in-app drag, with `dragData`
  and `onDrop`. When the pointer leaves the window, the system takes the drag
  over and shows the files' icons. Moving back in resumes the in-app drag.
- Other apps are offered a copy, so the originals stay where they are.
- `onDragEnd` fires once, wherever the drag ends. It does not say whether
  another app took the files.

It works on macOS and on Linux under Wayland. GPUI has no outgoing drag on X11
or Windows: there `canDragFilesOut()` is `false` and setting `dragFiles` to a
non-empty list throws.

## Testing

`createSolidNativeTestRoot()` simulates the platform drag:
`renderer.nativeSimulateFileDragOver(paths, x, y)` holds files over a point,
and `renderer.nativeSimulateFileDrop(paths, x, y)` drops them. The live
`SoloRenderer` has the same `simulateFileDragOver` and `simulateFileDrop`
methods in automation builds, on every platform, so an automation suite can
assert the listener, paths and highlight without a real drag.

Real desktop delivery is a platform concern: verify it by dragging one file and
then several from the file manager onto a painted drop target. Under X11 the
window must accept XDND; under Wayland the compositor forwards the drag. Solo
adds no filter of its own, so a failure there is in GPUI's backend, not in the
Solid event wiring.
