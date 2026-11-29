/**
 * Result grid — a query-result viewer over 200,000 rows × 40 columns.
 *
 * The rows come from a fake query that answers in pages of 500 a few
 * milliseconds later, as a database driver would. `DataGrid` asks for the
 * rows it is about to paint through `onNeedRows`; the app fetches the pages
 * that cover them and hands each one to the grid's `setRows`. The grid keeps
 * the strings and paints only the cells in view, so scrolling runs no
 * JavaScript and the app never holds more than the pages it fetched.
 */

import { createSignal } from "solid-js"
import { DataGrid, Text, View } from "@solo/solid"
import type { CellRange, DataGridColumn, DataGridController } from "@solo/solid"

export const ROW_COUNT = 200_000
export const COLUMN_COUNT = 40
export const PAGE_SIZE = 500

const COLUMNS: DataGridColumn[] = [
  { key: "id", width: 80, align: "end" },
  ...Array.from({ length: COLUMN_COUNT - 1 }, (_, index) => ({
    key: `col_${String(index + 1).padStart(2, "0")}`,
    width: 140,
  })),
]

/** One cell of the fake result: the id column, then `r<row>c<column>`, NULL now and then. */
function cell(row: number, column: number): string | null {
  if (column === 0) return String(row + 1)
  if ((row + column) % 17 === 0) return null
  return `r${row}c${column}`
}

/** The fake query: one page of rows, a few milliseconds later. */
function fetchPage(page: number): Promise<(string | null)[][]> {
  const start = page * PAGE_SIZE
  const end = Math.min(start + PAGE_SIZE, ROW_COUNT)
  return new Promise((resolve) => {
    setTimeout(() => {
      const rows: (string | null)[][] = []
      for (let row = start; row < end; row++) {
        const cells: (string | null)[] = []
        for (let column = 0; column < COLUMN_COUNT; column++) cells.push(cell(row, column))
        rows.push(cells)
      }
      resolve(rows)
    }, 5)
  })
}

function describeSelection(ranges: CellRange[]): string {
  const primary = ranges[ranges.length - 1]
  if (!primary) return "Selection none"
  const { anchor, head } = primary
  return `Selection ${anchor.row},${anchor.column}-${head.row},${head.column}`
}

const statusStyle = { color: "#a6adc8", fontSize: 12 }

export function ResultGridApp() {
  let grid: DataGridController | undefined
  const requested = new Set<number>()
  const [loadedPages, setLoadedPages] = createSignal(0)
  const [lastRequest, setLastRequest] = createSignal("Rows none")
  const [selection, setSelection] = createSignal("Selection none")
  const [resized, setResized] = createSignal("Resized none")

  function loadRows(range: { start: number; end: number }): void {
    setLastRequest(`Rows ${range.start}-${range.end}`)
    const first = Math.floor(range.start / PAGE_SIZE)
    const last = Math.floor((range.end - 1) / PAGE_SIZE)
    for (let page = first; page <= last; page++) {
      if (requested.has(page)) continue
      requested.add(page)
      void fetchPage(page).then((rows) => {
        grid?.setRows(page * PAGE_SIZE, rows)
        setLoadedPages((count) => count + 1)
      })
    }
  }

  return (
    <View
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        height: "100%",
        backgroundColor: "#1e1e2e",
      }}
    >
      <DataGrid
        testId="result-grid"
        ref={(controller) => (grid = controller)}
        columns={COLUMNS}
        rowCount={ROW_COUNT}
        frozenColumns={1}
        style={{ flexGrow: 1, minHeight: 0 }}
        onNeedRows={loadRows}
        onSelectionChange={(event) => setSelection(describeSelection(event.ranges))}
        onColumnResize={(event) => setResized(`Resized ${event.key} ${Math.round(event.width)}`)}
      />
      <View
        style={{
          display: "flex",
          flexDirection: "row",
          gap: 16,
          paddingLeft: 12,
          paddingRight: 12,
          paddingTop: 6,
          paddingBottom: 6,
        }}
      >
        <Text testId="status-pages" style={statusStyle}>
          {`Pages ${loadedPages()} of ${Math.ceil(ROW_COUNT / PAGE_SIZE)}`}
        </Text>
        <Text testId="status-rows" style={statusStyle}>{lastRequest()}</Text>
        <Text testId="status-selection" style={statusStyle}>{selection()}</Text>
        <Text testId="status-resized" style={statusStyle}>{resized()}</Text>
      </View>
    </View>
  )
}
