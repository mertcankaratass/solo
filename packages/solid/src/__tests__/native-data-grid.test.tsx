/// DataGrid on the GPU test renderer: what it paints, the rows it asks for,
/// selection by mouse and keyboard, copying, column resizing and scrolling.

import fs from "fs"
import path from "path"
import { beforeAll, describe, expect, it } from "vitest"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import { DataGrid, View } from "../components.js"
import type { CellRange, DataGridCellEvent, DataGridColumn, DataGridController } from "../data-grid.js"
import type { TextareaController } from "../textarea.js"
import { expectScreenshotsDiffer, SHOTS_DIR } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip
const secondary = process.platform === "darwin" ? "cmd" : "ctrl"

beforeAll(() => {
  fs.mkdirSync(SHOTS_DIR, { recursive: true })
})

// An id column 80 px wide, frozen, then c1..c9 at 100 px. In a 600 × 300
// grid with 24 px rows, the header takes 24 px and rows 0..11 show, and
// the scrolling view is 520 px wide: c1 starts at x 80, c2 at 180, …
const COLUMNS: DataGridColumn[] = [
  { key: "id", width: 80, align: "end" },
  ...Array.from({ length: 9 }, (_, n) => ({ key: `c${n + 1}`, width: 100 })),
]
const ROW_HEIGHT = 24

/** Row `row`'s cells; every seventh row has a null in c3. */
function rowAt(row: number): (string | null)[] {
  return COLUMNS.map((column, index) =>
    index === 0 ? String(row) : index === 3 && row % 7 === 0 ? null : `r${row}c${index}`,
  )
}

function rows(start: number, end: number): (string | null)[][] {
  return Array.from({ length: end - start }, (_, offset) => rowAt(start + offset))
}

/** The centre of cell (`row`, `column`) at no scroll, in window pixels. */
function cellCenter(row: number, column: number): [number, number] {
  const x = column === 0 ? 40 : 80 + (column - 1) * 100 + 50
  return [x, ROW_HEIGHT + row * ROW_HEIGHT + ROW_HEIGHT / 2]
}

describeNative("DataGrid", () => {
  function mount(options: { load?: boolean; rowCount?: number; withEditor?: boolean } = {}) {
    const t = createSolidNativeTestRoot()
    const needs: { start: number; end: number }[] = []
    const selections: CellRange[][] = []
    const resizes: { column: number; key: string; width: number }[] = []
    const menus: DataGridCellEvent[] = []
    let grid!: DataGridController
    let editor: TextareaController | undefined
    t.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: 600 }}>
        <DataGrid
          ref={(c) => (grid = c)}
          testId="grid"
          columns={COLUMNS}
          rowCount={options.rowCount ?? 1000}
          rowHeight={ROW_HEIGHT}
          frozenColumns={1}
          style={{ width: 600, height: 300 }}
          onNeedRows={(range) => {
            needs.push(range)
            if (options.load !== false) grid.setRows(range.start, rows(range.start, range.end))
          }}
          onSelectionChange={(event) => selections.push(event.ranges)}
          onColumnResize={(event) => resizes.push(event)}
          onCellContextMenu={(event) => menus.push(event)}
        />
        {options.withEditor ? (
          <textarea ref={(c: TextareaController) => (editor = c)} style={{ width: 600, height: 80 }} />
        ) : null}
      </View>
    ))
    t.getPaintedText()
    return { t, grid, needs, selections, resizes, menus, editor: () => editor! }
  }

  it("paints the header and only the cells in view", () => {
    const { t } = mount()
    const painted = t.getPaintedText()
    expect(painted).toEqual(expect.arrayContaining(["id", "c1", "c5", "0", "r0c1", "r11c5", "NULL"]))
    // c6 starts at x 580, so its first pixels show; c7 starts past the edge.
    expect(painted).toContain("r0c6")
    expect(painted).not.toContain("c7")
    expect(painted).not.toContain("r0c7")
    expect(painted).not.toContain("r12c1")
  })

  it("asks for the unloaded rows in view plus the overdraw, once per change", () => {
    const { t, grid, needs } = mount()
    // Rows 0..12 show; 20 more below.
    expect(needs).toEqual([{ start: 0, end: 32 }])

    t.getPaintedText()
    expect(needs).toHaveLength(1)

    grid.scrollTo({ y: 500 * ROW_HEIGHT })
    t.getPaintedText()
    expect(needs.at(-1)).toEqual({ start: 480, end: 532 })
    expect(t.getPaintedText()).toContain("r500c1")
  })

  it("paints rows not loaded yet as placeholders, and asks again after clearRows", () => {
    const { t, grid, needs } = mount({ load: false })
    expect(needs).toEqual([{ start: 0, end: 32 }])
    expect(t.getPaintedText()).toEqual(expect.arrayContaining(["id", "c1"]))
    expect(t.getPaintedText()).not.toContain("r0c1")

    grid.setRows(0, rows(0, 32))
    expect(t.getPaintedText()).toContain("r0c1")

    grid.clearRows({ start: 0, end: 5 })
    t.getPaintedText()
    expect(needs.at(-1)).toEqual({ start: 0, end: 5 })
    expect(t.getPaintedText()).not.toContain("r0c1")
    expect(t.getPaintedText()).toContain("r5c1")
  })

  it("keeps the header and the frozen column in place when scrolled", () => {
    const { t, grid } = mount()
    grid.scrollTo({ x: 250, y: 100 * ROW_HEIGHT })
    const painted = t.getPaintedText()
    // The frozen id column and the header row stay.
    expect(painted).toEqual(expect.arrayContaining(["id", "100", "111", "c3", "r100c3"]))
    // c1 and c2 scrolled out under the frozen column.
    expect(painted).not.toContain("c1")
    expect(painted).not.toContain("r100c2")
    expect(grid.scrollOffset()).toEqual({ x: 250, y: 100 * ROW_HEIGHT })
  })

  it("selects with the mouse: a click, a drag, and a header click", () => {
    const { t, grid, selections } = mount()
    const [x, y] = cellCenter(1, 1)
    t.nativeSimulateClick(x, y)
    t.getPaintedText()
    expect(selections.at(-1)).toEqual([{ anchor: { row: 1, column: 1 }, head: { row: 1, column: 1 } }])

    const [toX, toY] = cellCenter(3, 3)
    t.nativeSimulateMouseDown(x, y, 0)
    t.nativeSimulateMouseMove(toX, toY, 0)
    t.nativeSimulateMouseUp(toX, toY, 0)
    t.getPaintedText()
    expect(grid.getSelection()).toEqual([{ anchor: { row: 1, column: 1 }, head: { row: 3, column: 3 } }])

    t.nativeSimulateClick(230, 12)
    t.getPaintedText()
    expect(selections.at(-1)).toEqual([{ anchor: { row: 0, column: 2 }, head: { row: 999, column: 2 } }])
  })

  it("moves and extends the selection with the keyboard, and copies it as TSV", () => {
    const { t, grid, selections, editor } = mount({ withEditor: true })
    const [x, y] = cellCenter(1, 1)
    t.nativeSimulateClick(x, y)
    const node = t.findByType("data-grid")[0]!
    t.nativeSimulateKeystrokes(node.id, `shift-right shift-down shift-down ${secondary}-c`)
    expect(selections.at(-1)).toEqual([{ anchor: { row: 1, column: 1 }, head: { row: 3, column: 2 } }])

    t.nativeSimulateKeystrokes(t.findByType("textarea")[0]!.id, `${secondary}-v`)
    expect(editor().getText()).toBe("r1c1\tr1c2\nr2c1\tr2c2\nr3c1\tr3c2\n")

    // A move without shift collapses onto the new cell, and the keyboard
    // scrolls it into view.
    t.nativeSimulateKeystrokes(node.id, `${secondary}-down`)
    expect(grid.getSelection()).toEqual([{ anchor: { row: 999, column: 2 }, head: { row: 999, column: 2 } }])
    expect(t.getPaintedText()).toContain("r999c2")
  })

  it("copies a null as an empty field", () => {
    const { t, grid, editor } = mount({ withEditor: true })
    grid.setSelection([{ anchor: { row: 7, column: 2 }, head: { row: 7, column: 4 } }])
    const node = t.findByType("data-grid")[0]!
    t.nativeSimulateKeystrokes(node.id, `${secondary}-c`)
    t.nativeSimulateKeystrokes(t.findByType("textarea")[0]!.id, `${secondary}-v`)
    expect(editor().getText()).toBe("r7c2\t\tr7c4\n")
  })

  it("resizes a column by dragging its header edge", () => {
    const { t, grid, resizes } = mount()
    // c1's right edge is at x 180.
    t.nativeSimulateMouseDown(180, 12, 0)
    t.nativeSimulateMouseMove(230, 12, 0)
    t.nativeSimulateMouseUp(230, 12, 0)
    t.getPaintedText()
    expect(resizes).toEqual([{ column: 1, key: "c1", width: 150 }])
    // c2 now starts at 230, so a click at 200 lands in c1.
    t.nativeSimulateClick(200, cellCenter(0, 1)[1])
    expect(grid.getSelection()).toEqual([{ anchor: { row: 0, column: 1 }, head: { row: 0, column: 1 } }])
  })

  it("reports a right click on a cell, and selects it unless it is selected", () => {
    const { t, grid, menus } = mount()
    const elementId = t.findByType("data-grid")[0]!.id
    const [x, y] = cellCenter(2, 3)
    t.nativeSimulateMouseDown(x, y, 2)
    t.nativeSimulateMouseUp(x, y, 2)
    t.getPaintedText()
    expect(menus).toEqual([{ row: 2, column: 3, key: "c3", elementId, x, y }])
    expect(grid.getSelection()).toEqual([{ anchor: { row: 2, column: 3 }, head: { row: 2, column: 3 } }])

    // Inside a selection, the selection stays for the menu to act on.
    grid.setSelection([{ anchor: { row: 1, column: 1 }, head: { row: 4, column: 4 } }])
    const [insideX, insideY] = cellCenter(3, 2)
    t.nativeSimulateMouseDown(insideX, insideY, 2)
    t.nativeSimulateMouseUp(insideX, insideY, 2)
    t.getPaintedText()
    expect(menus.at(-1)).toMatchObject({ row: 3, column: 2, key: "c2" })
    expect(grid.getSelection()).toEqual([{ anchor: { row: 1, column: 1 }, head: { row: 4, column: 4 } }])

    // The header is not a cell.
    t.nativeSimulateMouseDown(230, 12, 2)
    t.nativeSimulateMouseUp(230, 12, 2)
    t.getPaintedText()
    expect(menus).toHaveLength(2)
  })

  it("scrolls with the wheel and reports it", () => {
    const t = createSolidNativeTestRoot()
    const changes: number[][] = []
    t.render(() => (
      <DataGrid
        columns={COLUMNS}
        rowCount={1000}
        style={{ width: 600, height: 300 }}
        onScrollChange={(event) =>
          changes.push([event.scrollX!, event.scrollY!, event.maxScrollX!, event.maxScrollY!])
        }
      />
    ))
    t.getPaintedText()
    // The body is 520 × 276 over 900 × 24,000.
    expect(changes).toEqual([[0, 0, 380, 24_000 - 276]])
    t.renderer.nativeSimulateScrollWheel(300, 150, -30, -40)
    t.getPaintedText()
    expect(changes.at(-1)).toEqual([30, 40, 380, 24_000 - 276])
  })

  it("reveals a row with scrollToItem and the selection with setSelection", () => {
    const { t, grid } = mount()
    grid.scrollToItem(400)
    expect(t.getPaintedText()).toContain("r400c1")

    grid.setSelection([{ anchor: { row: 600, column: 9 }, head: { row: 600, column: 9 } }], { reveal: true })
    const painted = t.getPaintedText()
    expect(painted).toContain("r600c9")
    expect(grid.scrollOffset().x).toBe(380)
  })

  it("rejects bad controller arguments", () => {
    const { grid } = mount()
    expect(() => grid.setRows(-1, [])).toThrow("start must be a non-negative integer")
    expect(() => grid.setRows(0, [[1 as unknown as string]])).toThrow("each cell must be a string or null")
    expect(() => grid.clearRows({ start: 5, end: 2 })).toThrow("range.end must not be before range.start")
    expect(() => grid.setSelection([{ anchor: { row: 0, column: -1 }, head: { row: 0, column: 0 } }])).toThrow(
      "ranges[0].anchor.column must be a non-negative integer",
    )
  })

  it("paints a frozen header and column, placeholders, and a selection", () => {
    const shot = (name: string) => path.join(SHOTS_DIR, `data-grid-${name}.png`)
    const { t, grid } = mount({ load: false })
    t.renderer.captureScreenshot(shot("placeholders"))

    grid.setRows(0, rows(0, 40))
    t.getPaintedText()
    t.renderer.captureScreenshot(shot("loaded"))
    expectScreenshotsDiffer(shot("placeholders"), shot("loaded"))

    grid.setSelection([{ anchor: { row: 1, column: 1 }, head: { row: 4, column: 3 } }])
    t.getPaintedText()
    t.renderer.captureScreenshot(shot("selected"))
    expectScreenshotsDiffer(shot("loaded"), shot("selected"))

    grid.setRows(100, rows(100, 140))
    grid.scrollTo({ x: 250, y: 100 * ROW_HEIGHT })
    t.getPaintedText()
    t.renderer.captureScreenshot(shot("scrolled"))
    expectScreenshotsDiffer(shot("selected"), shot("scrolled"))
  })

  it("takes its colours from the theme prop", () => {
    const shot = (name: string) => path.join(SHOTS_DIR, `data-grid-theme-${name}.png`)
    for (const appearance of ["dark", "light"] as const) {
      const t = createSolidNativeTestRoot()
      let grid!: DataGridController
      t.render(() => (
        <DataGrid
          ref={(c) => (grid = c)}
          columns={COLUMNS}
          rowCount={20}
          theme={{ appearance }}
          style={{ width: 600, height: 300 }}
        />
      ))
      grid.setRows(0, rows(0, 20))
      t.getPaintedText()
      t.renderer.captureScreenshot(shot(appearance))
      t.unmount()
    }
    expectScreenshotsDiffer(shot("dark"), shot("light"))
  })
})
