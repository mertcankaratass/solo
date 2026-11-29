/// Types and controller methods for `DataGrid`, the native `<data-grid>`.

import type { NativeRenderer } from "@solo/core"
import { requireCapability } from "./capability.js"
import type { ScrollController } from "./scroll.js"

/** One column of a `DataGrid`. */
export interface DataGridColumn {
  /** Identifies the column across `columns` updates; a dragged width is kept by key. */
  key: string
  /** The header text. Defaults to `key`. */
  title?: string
  /** Width in pixels. Default 120, at least 24. */
  width?: number
  /** Where cell text sits in the column. Default `"start"`. */
  align?: "start" | "center" | "end"
}

/** A cell, by row and column index. */
export interface CellPosition {
  row: number
  column: number
}

/**
 * A cell the user right-clicked or double-clicked. `key` is its column's
 * key; `x` and `y` are the pointer in window coordinates. It is a valid
 * `createContextMenu(...).show()` anchor, so a menu opens at the pointer.
 */
export interface DataGridCellEvent extends CellPosition {
  key: string
  elementId: number
  x: number
  y: number
}

/**
 * A rectangle of cells from `anchor`, where the selection started, to
 * `head`, the corner a shift-move moves. Both are included.
 */
export interface CellRange {
  anchor: CellPosition
  head: CellPosition
}

/**
 * The `ref` of a `DataGrid`. It scrolls like any `ScrollController`, where
 * `scrollToItem` takes a row index, and holds the grid's rows: the grid
 * keeps the strings it is given and paints the visible cells from them, so
 * scrolling runs no JavaScript.
 *
 * Each method first flushes pending mutations, so a `rowCount` or `columns`
 * set just before a call is applied first.
 */
export interface DataGridController extends ScrollController {
  /**
   * Store `rows` from row `start` on, replacing what was there. Each row
   * holds its cells' text in column order; `null` paints as NULL, and a
   * row shorter than `columns` leaves the rest empty. Rows past `rowCount`
   * are kept for when it grows.
   */
  setRows(start: number, rows: readonly (readonly (string | null)[])[]): void
  /**
   * Forget the rows in `range` (from `start` up to `end`), or every row.
   * They paint as placeholders, and `onNeedRows` asks for them again once
   * they are in view.
   */
  clearRows(range?: { start: number; end: number }): void
  /** The selected ranges, primary last. */
  getSelection(): CellRange[]
  /**
   * Replace the selection. Ranges are clamped into the grid. `reveal`
   * scrolls the primary range's head into view.
   */
  setSelection(ranges: readonly CellRange[], options?: { reveal?: boolean }): void
}

function checkIndex(value: unknown, path: string): number {
  if (!Number.isSafeInteger(value) || (value as number) < 0) {
    throw new TypeError(`${path} must be a non-negative integer`)
  }
  return value as number
}

function checkCell(cell: CellPosition | undefined, path: string): CellPosition {
  return {
    row: checkIndex(cell?.row, `${path}.row`),
    column: checkIndex(cell?.column, `${path}.column`),
  }
}

/**
 * The `DataGridController` methods besides scrolling, shared by every
 * `<data-grid>` node through its prototype. They read the grid from `this.id`.
 */
export function createDataGridMethods(
  renderer: () => NativeRenderer,
  flush: () => void,
): Omit<DataGridController, keyof ScrollController> & ThisType<{ id: number }> {
  function call(id: number, method: string, args: unknown = null): unknown {
    const callElement = requireCapability(renderer(), "callElement", "support DataGrid methods")
    flush()
    return JSON.parse(callElement(id, method, JSON.stringify(args)))
  }

  return {
    setRows(this: { id: number }, start, rows) {
      checkIndex(start, "start")
      if (!Array.isArray(rows)) throw new TypeError("rows must be an array")
      call(this.id, "setRows", { start, rows })
    },
    clearRows(this: { id: number }, range) {
      if (range === undefined) {
        call(this.id, "clearRows")
        return
      }
      const start = checkIndex(range.start, "range.start")
      const end = checkIndex(range.end, "range.end")
      if (end < start) throw new RangeError("range.end must not be before range.start")
      call(this.id, "clearRows", { start, end })
    },
    getSelection(this: { id: number }) {
      return call(this.id, "getSelection") as CellRange[]
    },
    setSelection(this: { id: number }, ranges, options) {
      if (!Array.isArray(ranges)) throw new TypeError("ranges must be an array")
      call(this.id, "setSelection", {
        ranges: ranges.map((range, index) => ({
          anchor: checkCell(range?.anchor, `ranges[${index}].anchor`),
          head: checkCell(range?.head, `ranges[${index}].head`),
        })),
        reveal: options?.reveal ?? false,
      })
    },
  }
}
