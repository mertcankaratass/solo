/// Semantic primitives for Solo apps.
///
/// Thin wrappers over existing native intrinsic elements — no new Rust.
/// Written against the runtime ops directly (rather than JSX) so the package
/// builds with plain tsc; compiled user JSX lands on the same ops anyway.

import type { EventPayload } from "@solo/native"
import type { MotionProps, SoloTheme, StyleDesc } from "@solo/core"
import { createMemo, createSignal, For, merge, untrack } from "solid-js"
import type { Accessor } from "solid-js"
import { createComponent, universal } from "./runtime.js"
import type { SoloSolidNode } from "./runtime.js"
import type { ScrollController } from "./scroll.js"
import type { CellRange, DataGridCellEvent, DataGridColumn, DataGridController } from "./data-grid.js"

export interface ViewProps {
  style?: StyleDesc
  /** Native style animation; see `MotionProps`. */
  motion?: MotionProps
  children?: unknown
  onClick?: (event: EventPayload) => void
  onMouseDown?: (event: EventPayload) => void
  onMouseUp?: (event: EventPayload) => void
  onMouseEnter?: (event: EventPayload) => void
  onMouseLeave?: (event: EventPayload) => void
  /**
   * After a left-button press on this element, its `onMouseMove` and
   * `onMouseUp` keep firing wherever the pointer goes, even outside the
   * window, until the button is released. For sliders, splitters and other
   * drag handles.
   */
  pointerCapture?: boolean
  /**
   * The view can be dragged inside the app. A translucent copy of its box
   * follows the pointer, carrying `dragData` to the targets as `data`.
   */
  draggable?: boolean
  /** Any JSON value; see `draggable`. */
  dragData?: unknown
  /** This `draggable` view started a drag. `data` is its `dragData`. */
  onDragStart?: (event: EventPayload) => void
  /** This view's drag ended, dropped or not; fires after any `drop`. */
  onDragEnd?: (event: EventPayload) => void
  /**
   * An in-app drag moved over the view: every pointer move, with `x`/`y` and
   * the source's `data`. Highlight it with the `dragOver` style.
   */
  onDragOver?: (event: EventPayload) => void
  /** An in-app drag left the view, or ended over it. */
  onDragLeave?: (event: EventPayload) => void
  /**
   * An in-app drag was dropped on the view. `data` is the source's
   * `dragData`; `x`/`y` the drop point. Only the innermost listening element
   * under the pointer gets it.
   */
  onDrop?: (event: EventPayload) => void
  /** Stable locator id for automation and tests. */
  testId?: string
  /**
   * Dragging this view moves the window, and a double-click zooms or
   * minimizes it as the user's macOS setting says. For app-drawn titlebars.
   */
  windowDragRegion?: boolean
  /**
   * Receives the view's `ScrollController`, which scrolls it from code once
   * its style scrolls (`overflow`, `overflowX` or `overflowY: "scroll"`).
   */
  ref?: (controller: ScrollController) => void
  /**
   * Once the view scrolls: where it is scrolled to changed, or how far it
   * can scroll. `scrollX`/`scrollY` are the painted offset and
   * `maxScrollX`/`maxScrollY` the extent, in pixels; an axis that does not
   * scroll has an extent of 0. At most one per frame, whatever moved it.
   */
  onScrollChange?: (event: EventPayload) => void
  /**
   * The view's painted bounds in window coordinates (`x`, `y`, `width`,
   * `height`) changed. Fires on the first painted frame and whenever the
   * bounds change, at most once per frame.
   */
  onLayout?: (event: EventPayload) => void
}

/** A flex container. Maps to the native "div" element. */
export function View(props: ViewProps): SoloSolidNode {
  const el = universal.createElement("div")
  universal.spread(el, props as Record<string, unknown>)
  return el
}

export interface TextProps {
  style?: StyleDesc
  children?: unknown
  /** Stable locator id for automation and tests. */
  testId?: string
  /**
   * The text element's painted bounds in window coordinates (`x`, `y`,
   * `width`, `height`) changed. At most once per frame.
   */
  onLayout?: (event: EventPayload) => void
}

/** Styled text content. Maps to the native "text" element. */
export function Text(props: TextProps): SoloSolidNode {
  const el = universal.createElement("text")
  // spread handles style, events, custom props AND the (reactive) children.
  universal.spread(el, props as Record<string, unknown>)
  return el
}

const BUTTON_BASE_STYLE: StyleDesc = {
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  paddingLeft: 20,
  paddingRight: 20,
  paddingTop: 10,
  paddingBottom: 10,
  backgroundColor: "#a6e3a1",
  borderRadius: 8,
  cursor: "pointer",
}

export interface ButtonProps extends Omit<ViewProps, "style"> {
  style?: StyleDesc
  /** Opt into native Tab focus/Space/Enter activation, e.g. tabIndex={0}. */
  tabIndex?: number
}

/** A clickable button. A native "div" with sensible default styles. */
export function Button(props: ButtonProps): SoloSolidNode {
  const el = universal.createElement("div")
  const merged = merge(props, {
    get style(): StyleDesc {
      return { ...BUTTON_BASE_STYLE, ...props.style }
    },
  })
  universal.spread(el, merged as Record<string, unknown>)
  return el
}

export interface VirtualListProps<T> {
  items: readonly T[]
  /** Builds one row. Runs again only when the row's item changes. */
  renderRow: (item: T, index: Accessor<number>) => unknown
  /** Row identity across `items` updates. Defaults to the item itself. */
  key?: (item: T, index: number) => unknown
  /** A fixed height for every row; it also serves as the estimate. */
  itemHeight?: number
  /** Height assumed for rows not yet measured, and for placeholders. Default 32. */
  estimatedItemHeight?: number
  /** Extra pixels mounted above and below the viewport. Default 512. */
  overdraw?: number
  alignment?: "top" | "bottom"
  /** Keep the newest row in view as items are appended. */
  followTail?: boolean
  style?: StyleDesc
  /** Stable locator id for automation and tests. */
  testId?: string
  /** Receives the list's `ScrollController`; `scrollToItem` takes an item index. */
  ref?: (controller: ScrollController) => void
  /**
   * Where the list is scrolled to changed, or how far it can scroll:
   * `scrollY` and `maxScrollY` in pixels. At most one per frame.
   */
  onScrollChange?: (event: EventPayload) => void
  /**
   * The view's painted bounds in window coordinates (`x`, `y`, `width`,
   * `height`) changed. Fires on the first painted frame and whenever the
   * bounds change, at most once per frame.
   */
  onLayout?: (event: EventPayload) => void
}

/** Pixels of rows mounted before the list reports its first range. */
const INITIAL_EXTENT = 1024

interface MountedRow {
  index: number
  key: unknown
}

/**
 * A virtual list over data. Only the rows in view, plus `overdraw`, exist as
 * Solid nodes and native elements: the native list reports the item range it
 * needs after each layout, and paints a placeholder at the estimated height
 * until a row is mounted.
 */
export function VirtualList<T>(props: VirtualListProps<T>): SoloSolidNode {
  const [range, setRange] = createSignal<{ start: number; end: number; focused?: number }>()
  const estimate = (): number => props.itemHeight ?? props.estimatedItemHeight ?? 32
  const key = (index: number): unknown =>
    props.key ? props.key(props.items[index] as T, index) : props.items[index]
  const mounted = createMemo((): MountedRow[] => {
    const count = props.items.length
    let current = range()
    if (!current) {
      const extent = Math.min(count, Math.ceil(INITIAL_EXTENT / estimate()))
      current = props.alignment === "bottom"
        ? { start: count - extent, end: count }
        : { start: 0, end: extent }
    }
    const end = Math.min(current.end, count)
    const indices: number[] = []
    for (let index = current.start; index < end; index++) indices.push(index)
    // The focused row stays mounted out of range, or it would lose focus.
    const focused = current.focused
    if (focused !== undefined && focused < count && (focused < current.start || focused >= end)) {
      indices.push(focused)
    }
    // Keys are taken now, while each index points into these items: Solid's
    // keyed map also compares the previous rows, whose indices can be past
    // the end of a list that shrank.
    return indices.map((index) => ({ index, key: key(index) }))
  })

  const row = (mountedRow: Accessor<MountedRow>): SoloSolidNode => {
    const el = universal.createElement("div")
    const index = createMemo(() => mountedRow().index)
    const item = createMemo(() => props.items[index()] as T)
    universal.spread(el, {
      get itemIndex() {
        return index()
      },
      get style(): StyleDesc | undefined {
        return props.itemHeight === undefined ? undefined : { height: props.itemHeight }
      },
      children: () => {
        const value = item()
        return untrack(() => props.renderRow(value, index))
      },
    })
    return el
  }

  const el = universal.createElement("virtual-list")
  universal.spread(el, {
    get itemCount() {
      return props.items.length
    },
    get estimatedItemHeight() {
      return estimate()
    },
    get overdraw() {
      return props.overdraw
    },
    get alignment() {
      return props.alignment
    },
    get followTail() {
      return props.followTail
    },
    get style() {
      return props.style
    },
    get testId() {
      return props.testId
    },
    get ref() {
      return props.ref
    },
    get onScrollChange() {
      return props.onScrollChange
    },
    get onLayout() {
      return props.onLayout
    },
    onRangeChange: (event: EventPayload) =>
      setRange({
        start: event.rangeStart ?? 0,
        end: event.rangeEnd ?? 0,
        focused: event.focusedIndex ?? undefined,
      }),
    children: createComponent(For, {
      get each() {
        return mounted()
      },
      keyed: (mountedRow: MountedRow) => mountedRow.key,
      children: row,
    }),
  })
  return el
}

export interface DataGridProps {
  columns: readonly DataGridColumn[]
  /** How many rows the grid has, loaded or not. */
  rowCount: number
  /** The height of every row and of the header, in pixels. Default 24. */
  rowHeight?: number
  /** How many leading columns stay in place when the grid scrolls sideways. */
  frozenColumns?: number
  /** Rows above and below the view that `onNeedRows` asks for too. Default 20. */
  overdraw?: number
  /** Colours and fonts; cell text uses `fontSans` unless `style` sets a font. */
  theme?: SoloTheme
  /**
   * Size and placement. The grid fills the size it is given and scrolls
   * inside it, so give it a width and height or a flex size.
   * `fontFamily` and `fontSize` set the cell font.
   */
  style?: StyleDesc
  /** Stable locator id for automation and tests. */
  testId?: string
  /** Receives the grid's controller, which holds its rows. */
  ref?: (controller: DataGridController) => void
  /**
   * Rows in view, or within `overdraw` of it, are not loaded: load the rows
   * from `start` up to `end` and pass them to `setRows`. Rows already loaded
   * may be inside the range. At most one per frame, and only when the range
   * changed.
   */
  onNeedRows?: (range: { start: number; end: number }) => void
  /** The selected ranges changed, primary last. At most one per frame. */
  onSelectionChange?: (event: { ranges: CellRange[] }) => void
  /** The user finished dragging column `column` (an index) to `width` pixels. */
  onColumnResize?: (event: { column: number; key: string; width: number }) => void
  /**
   * A cell was right-clicked. The grid first selects it, unless it is
   * already selected, so a menu acts on the selection. Pass the event to a
   * context menu's `show()` to open it at the pointer.
   */
  onCellContextMenu?: (event: DataGridCellEvent) => void
  /** A cell was double-clicked; it is selected by then. */
  onCellDoubleClick?: (event: DataGridCellEvent) => void
  /**
   * Where the body is scrolled to changed, or how far it can scroll:
   * `scrollX`/`scrollY` and `maxScrollX`/`maxScrollY` in pixels. At most one
   * per frame.
   */
  onScrollChange?: (event: EventPayload) => void
  /**
   * The view's painted bounds in window coordinates (`x`, `y`, `width`,
   * `height`) changed. Fires on the first painted frame and whenever the
   * bounds change, at most once per frame.
   */
  onLayout?: (event: EventPayload) => void
}

/**
 * A grid for large tables, such as query results. The native `<data-grid>`
 * keeps the rows given to its controller's `setRows` and paints only the
 * cells in view, with the header row and `frozenColumns` fixed in place.
 * Rows not loaded yet paint as placeholders until `onNeedRows` loads them.
 *
 * Click, shift-click and drag select cells; Cmd-click (Ctrl-click off
 * macOS) adds a range. Arrow keys, Page Up/Down and Home/End move the
 * selection, with Shift to extend it, and Cmd/Ctrl+C copies the selected
 * cells of loaded rows as tab-separated text. Dragging a header edge
 * resizes its column. A right click or double click on a cell reports it
 * through `onCellContextMenu` or `onCellDoubleClick`. Editing, sorting and
 * variable row heights are not supported.
 */
export function DataGrid(props: DataGridProps): SoloSolidNode {
  const el = universal.createElement("data-grid")
  universal.spread(el, {
    get columns() {
      return props.columns
    },
    get rowCount() {
      return props.rowCount
    },
    get rowHeight() {
      return props.rowHeight
    },
    get frozenColumns() {
      return props.frozenColumns
    },
    get overdraw() {
      return props.overdraw
    },
    get theme() {
      return props.theme
    },
    get style() {
      return props.style
    },
    get testId() {
      return props.testId
    },
    get ref() {
      return props.ref
    },
    get onNeedRows() {
      const handler = props.onNeedRows
      return handler && ((event: EventPayload) =>
        handler({ start: event.rangeStart ?? 0, end: event.rangeEnd ?? 0 }))
    },
    get onSelectionChange() {
      const handler = props.onSelectionChange
      return handler && ((event: EventPayload) =>
        handler({
          ranges: (event.cellRanges ?? []).map((range) => ({
            anchor: { row: range.anchorRow, column: range.anchorColumn },
            head: { row: range.headRow, column: range.headColumn },
          })),
        }))
    },
    get onColumnResize() {
      const handler = props.onColumnResize
      return handler && ((event: EventPayload) => {
        const column = event.column ?? 0
        handler({ column, key: props.columns[column]?.key ?? "", width: event.width ?? 0 })
      })
    },
    get onCellContextMenu() {
      return cellHandler(props.onCellContextMenu)
    },
    get onCellDoubleClick() {
      return cellHandler(props.onCellDoubleClick)
    },
    get onScrollChange() {
      return props.onScrollChange
    },
    get onLayout() {
      return props.onLayout
    },
  })
  function cellHandler(handler: ((event: DataGridCellEvent) => void) | undefined) {
    return handler && ((event: EventPayload) => {
      const column = event.column ?? 0
      handler({
        row: event.row ?? 0,
        column,
        key: props.columns[column]?.key ?? "",
        elementId: event.elementId,
        x: event.x ?? 0,
        y: event.y ?? 0,
      })
    })
  }
  return el
}
