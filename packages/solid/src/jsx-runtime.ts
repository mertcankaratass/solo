/// JSX types for @solo/solid.
///
/// @solidjs/babel-plugin compiles user JSX to universal runtime calls and never
/// imports this module at runtime — it exists so TypeScript can type-check
/// Solid JSX with `"jsxImportSource": "@solo/solid"` (see the
/// solid-js/universal README). Types are deliberately permissive: the native
/// protocol accepts style objects, event handlers and custom props.

import type { Element as SolidElement } from "solid-js"
import type { MotionProps, StyleDesc } from "@solo/core"
import type { EventPayload } from "@solo/native"
import type {
  WebviewController,
  WebviewNavigationRequestEvent,
} from "./webview.js"
import type { TextareaController } from "./textarea.js"
import type { ScrollController } from "./scroll.js"
import type { DataGridController } from "./data-grid.js"

export interface SoloIntrinsicProps {
  style?: StyleDesc
  children?: unknown
  onClick?: (event: EventPayload) => void
  onMouseDown?: (event: EventPayload) => void
  onMouseUp?: (event: EventPayload) => void
  onMouseEnter?: (event: EventPayload) => void
  onMouseLeave?: (event: EventPayload) => void
  onMouseMove?: (event: EventPayload) => void
  onMouseDownOutside?: (event: EventPayload) => void
  /**
   * Files or folders were dropped on this element from outside the app,
   * e.g. from Finder. `paths` holds their absolute paths; `x`/`y` the drop
   * point. Highlight the target with the `fileDragOver` style.
   */
  onFileDrop?: (event: EventPayload) => void
  /**
   * After a left-button press on this element, its `onMouseMove` and
   * `onMouseUp` keep firing wherever the pointer goes, even outside the
   * window, until the button is released. For sliders, splitters and other
   * drag handles.
   */
  pointerCapture?: boolean
  /**
   * In-app drag and drop. A `draggable` element can be dragged with the
   * mouse; while it moves, a translucent copy of its box follows the pointer.
   * `dragData` is the value it carries, delivered as `data` to the targets.
   */
  draggable?: boolean
  /** Any JSON value; see `draggable`. */
  dragData?: unknown
  /** This `draggable` element started a drag. `data` is its `dragData`. */
  onDragStart?: (event: EventPayload) => void
  /**
   * This element's drag ended, dropped or not; fires after any `drop`.
   */
  onDragEnd?: (event: EventPayload) => void
  /**
   * An in-app drag moved over this element. Fires on every pointer move, with
   * `x`/`y` and the source's `data`, so a list can work out an insertion
   * point. Highlight the target with the `dragOver` style.
   */
  onDragOver?: (event: EventPayload) => void
  /** An in-app drag left this element, or ended over it. */
  onDragLeave?: (event: EventPayload) => void
  /**
   * An in-app drag was dropped on this element. `data` is the source's
   * `dragData`; `x`/`y` the drop point. Only the innermost listening element
   * under the pointer gets it.
   */
  onDrop?: (event: EventPayload) => void
  onKeyDown?: (event: EventPayload) => void
  onKeyUp?: (event: EventPayload) => void
  onFocus?: (event: EventPayload) => void
  onBlur?: (event: EventPayload) => void
  /** Focus moved onto this element or one of its descendants. */
  onFocusIn?: (event: EventPayload) => void
  /** Focus moved off this element and all of its descendants. */
  onFocusOut?: (event: EventPayload) => void
  /**
   * `<div>`: keep Tab and Shift-Tab inside this element while it is mounted.
   * Mounting it focuses its first tab stop, unless focus is already inside;
   * unmounting it gives focus back to what had it before.
   */
  trapFocus?: boolean
  onScroll?: (event: EventPayload) => void
  /**
   * A scroll container, `<virtual-list>` or `<data-grid>`: where it is scrolled to changed,
   * or how far it can scroll. `scrollX`/`scrollY` are the painted offset and
   * `maxScrollX`/`maxScrollY` the extent, in pixels; an axis that does not
   * scroll has an extent of 0. At most one per frame, whatever moved it.
   */
  onScrollChange?: (event: EventPayload) => void
  /**
   * The element's painted bounds in window coordinates (`x`, `y`, `width`,
   * `height`) changed. Fires on the first painted frame and whenever the
   * bounds change, at most once per frame. Reacting by changing layout takes
   * effect on the following frame.
   */
  onLayout?: (event: EventPayload) => void
  /**
   * `<input>`/`<textarea>`: the text changed. `revision` is its revision,
   * `edits` the edits that made it (apply them in order) and `origin` what
   * caused them. `value`, the new text, is set for `<input>` only; read a
   * textarea's text with its controller's `getText()`.
   */
  onChange?: (event: EventPayload) => void
  /**
   * `<input>`/`<textarea>`: the selection or caret moved. `selections` holds
   * UTF-16 offsets, primary last; `caret` is where the primary caret is drawn,
   * in window coordinates. `<data-grid>`: the selected cells changed;
   * `cellRanges` holds them, primary last. At most one per frame.
   */
  onSelectionChange?: (event: EventPayload) => void
  /** `<input>`/`<textarea>`: the text was submitted. `value` is the text. */
  onSubmit?: (event: EventPayload) => void
  onToggleFile?: (event: EventPayload) => void
  onShowMore?: (event: EventPayload) => void
  onLineClick?: (event: EventPayload) => void
  onLinkClick?: (event: EventPayload) => void
  /**
   * `<virtual-list itemCount>`: the items to mount changed, from `rangeStart`
   * up to `rangeEnd`, plus `focusedIndex` while a row has focus.
   */
  onRangeChange?: (event: EventPayload) => void
  testId?: string
  /**
   * Animate the element's style natively, every frame, without re-running
   * JavaScript: from `initial` to `animate`, and to `exit` when it is removed.
   */
  motion?: MotionProps
  /**
   * `<div>`: dragging it moves the window, and a double-click zooms or
   * minimizes it as the user's macOS setting says. For app-drawn titlebars.
   */
  windowDragRegion?: boolean
  [key: string]: unknown
}

/// `<webview>` embeds a real WKWebView. macOS only — there is no WebView2 or
/// WebKitGTK implementation, so on other platforms the element renders
/// nothing. The web view is a native child view, not painted content: it
/// composites above GPUI, takes part in normal layout, and owns its own input.
export interface WebviewProps extends SoloIntrinsicProps {
  /** Absolute URL to load. Changing it navigates the existing view. */
  url?: string
  /** Generated HTML to load. Cannot be supplied together with `url`. */
  html?: string
  /** Base URL used to resolve relative links and resources in `html`. */
  baseUrl?: string
  /** Overrides WebKit's default user agent string. */
  userAgent?: string
  /** Fired when the main frame finishes loading. `value` is the URL. */
  onLoad?: (event: EventPayload) => void
  /** Fired when a navigation starts, including link clicks and redirects. */
  onNavigation?: (event: EventPayload) => void
  /**
   * Fired before a link navigation is committed. Use the controller to allow
   * or cancel it. Fragment-only requests are allowed automatically; requests
   * for a new window are cancelled automatically.
   */
  onNavigationRequest?: (event: WebviewNavigationRequestEvent) => void
  /** Fired when a load fails. `value` is `"<url> — <reason>"`. */
  onLoadError?: (event: EventPayload) => void
  /** Stable controller for the mounted WebView. */
  ref?: (controller: WebviewController) => void
}

/// `<div>` and `<virtual-list>`: elements that can scroll.
export interface ScrollableProps extends SoloIntrinsicProps {
  /** Scrolls the element from code while its style scrolls. */
  ref?: (controller: ScrollController) => void
}

/// `<input>` and `<textarea>`: native text editors.
export interface TextEditorProps extends SoloIntrinsicProps {
  /** Stable controller for the mounted editor. */
  ref?: (controller: TextareaController) => void
  /**
   * Keys the app handles itself, e.g. `["up", "down", "enter", "tab",
   * "escape"]` while a completion list is open. The editor leaves them
   * alone (no caret move, newline, submit, focus step or typed text) and
   * reports them through `onKeyDown`. Spelled like command shortcuts; each
   * entry matches its exact modifiers, so `"enter"` leaves `shift-enter`.
   */
  captureKeys?: string[]
}

/// `<data-grid>`: the native grid behind `DataGrid`, which maps its events
/// to plain objects. Use `DataGrid` unless you need the raw payloads.
export interface DataGridElementProps extends SoloIntrinsicProps {
  /** Stable controller for the mounted grid. */
  ref?: (controller: DataGridController) => void
  /** Rows from `rangeStart` up to `rangeEnd` are in view and not loaded. */
  onNeedRows?: (event: EventPayload) => void
  /** A column drag ended: column index `column` is now `width` pixels. */
  onColumnResize?: (event: EventPayload) => void
  /** Cell (`row`, `column`) was right-clicked at `x`/`y`. */
  onCellContextMenu?: (event: EventPayload) => void
  /** Cell (`row`, `column`) was double-clicked at `x`/`y`. */
  onCellDoubleClick?: (event: EventPayload) => void
}

/// One `<canvas>` draw command. Coordinates are element-local logical pixels;
/// colours are CSS hex or `rgb()`/`rgba()` strings. A command that does not
/// parse is skipped with a warning and the rest still paint.
export type CanvasCommand =
  | {
      op: "rect"
      x: number
      y: number
      width: number
      height: number
      /** Corner radius. */
      radius?: number
      fill?: string
      /** Drawn inside the rectangle, like a border. */
      stroke?: string
      /** Stroke width; defaults to 1. */
      lineWidth?: number
    }
  | {
      op: "circle"
      cx: number
      cy: number
      r: number
      fill?: string
      /** Drawn inside the circle, like a border. */
      stroke?: string
      lineWidth?: number
    }
  | {
      op: "line"
      x1: number
      y1: number
      x2: number
      y2: number
      stroke: string
      lineWidth?: number
      /** Dash and gap lengths, as in SVG `stroke-dasharray`. */
      dash?: number[]
    }
  | {
      op: "path"
      /** SVG path data: `M L H V Q C A Z`, absolute or relative. */
      d: string
      fill?: string
      stroke?: string
      lineWidth?: number
      dash?: number[]
    }
  | {
      op: "text"
      /** Anchor point; see `align` and `baseline`. */
      x: number
      y: number
      text: string
      /** Defaults to the element's `color` style. */
      color?: string
      fontSize?: number
      fontWeight?: number | string
      fontFamily?: string
      /** Where `x` falls on the text. Defaults to `"start"`. */
      align?: "start" | "center" | "end"
      /** Where `y` falls on the line. Defaults to `"top"`. */
      baseline?: "top" | "middle" | "bottom"
    }

/// `<canvas>`: paints `commands` in order, clipped to its bounds. Give it a
/// size with `style`. A new `commands` value repaints it on the next frame.
export interface CanvasProps extends SoloIntrinsicProps {
  commands?: readonly CanvasCommand[]
}

export namespace JSX {
  // Solid's own element type, so <Show>, <For> and render() accept Solo JSX.
  export type Element = SolidElement

  export interface IntrinsicElements {
    div: ScrollableProps
    text: SoloIntrinsicProps
    img: SoloIntrinsicProps
    svg: SoloIntrinsicProps
    canvas: CanvasProps
    input: TextEditorProps
    textarea: TextEditorProps
    anchored: SoloIntrinsicProps
    code: SoloIntrinsicProps
    diff: SoloIntrinsicProps
    markdown: SoloIntrinsicProps
    "virtual-list": ScrollableProps
    webview: WebviewProps
    "data-grid": DataGridElementProps
  }
}

// Never called at runtime — @solidjs/babel-plugin emits universal ops instead.
export function jsx(_type: string, _props: Record<string, unknown>, _key?: string): JSX.Element {
  throw new Error("jsx-runtime is types-only; compile JSX with @solidjs/babel-plugin")
}

export const jsxs = jsx

export function Fragment(_props: { children?: unknown }): JSX.Element {
  throw new Error("jsx-runtime is types-only; compile JSX with @solidjs/babel-plugin")
}
