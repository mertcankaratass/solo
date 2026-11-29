/// Opt-in benchmark of a result grid built from Solid rows on VirtualList,
/// which chose the DataGrid design (#170), and of the native `DataGrid`
/// that design produced (#172). Not a pass/fail test.
///
///   cd packages/solid && SOLO_GRID_BENCH=1 bun run test -- grid-bench
///
/// Needs the release addon with test-support (`bun run build` in
/// packages/native). Each run prints a table row to stderr.
///
/// The fixture is a 1,200 × 800 horizontal scroll container holding a
/// VirtualList of 1,000,000 rows, 24 px high, of 120 px cells with synthetic
/// text: 40 columns, and 200 in a second variant. Vertical runs scroll with
/// `scrollTo` at 120 Hz at 1,000, 3,000 and 10,000 px/s; the sweep scrolls
/// the container across every column at 3,000 px/s.
///
/// One frame is: the scroll, one draw, then the events the draw raised
/// (the list's `rangeChange`) handled and their mutations committed. Frame
/// time is the sum; JS time is the part after the draw. In an app the JS
/// runs on its own thread, so this total is the conservative one. A
/// placeholder is a row inside the viewport that was not mounted when the
/// frame was drawn, so it painted blank.
///
/// The DataGrid runs use the same viewport, rows and speeds. Its rows are
/// loaded by `onNeedRows` with `setRows`, which is the JS time; "mounted
/// rows" does not apply, and a placeholder is a row in view that was not
/// loaded when the frame was drawn.
///
/// Decision rule: path A (Solid DataGrid) if at 3,000 px/s, for both column
/// counts, p95 frame time is at most 8.3 ms and no frame shows a
/// placeholder. Otherwise path B (native <data-grid>).
///
/// Overrides: SOLO_GRID_BENCH_COLUMNS (default "40,200") and
/// SOLO_GRID_BENCH_FRAMES (vertical frames per speed, default 240).

import fs from "fs"
import { beforeAll, describe, it } from "vitest"
import { flush as flushSolid, onCleanup } from "solid-js"
import { handleSoloEvent } from "@solo/core"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { flushMutations } from "../runtime.js"
import { DataGrid, Text, View, VirtualList } from "../components.js"
import type { ScrollController } from "../scroll.js"
import type { DataGridController } from "../data-grid.js"

const run = hasNativeTestRenderer && process.env.SOLO_GRID_BENCH === "1"
const describeBench = run ? describe : describe.skip

const ROWS = 1_000_000
const ROW_HEIGHT = 24
const CELL_WIDTH = 120
const VIEW_WIDTH = 1200
const VIEW_HEIGHT = 800
const HZ = 120
const SPEEDS = [1000, 3000, 10000]
const SWEEP_SPEED = 3000
const BUDGET_MS = 8.3
const FRAMES = Number(process.env.SOLO_GRID_BENCH_FRAMES ?? 240)
const COLUMNS = (process.env.SOLO_GRID_BENCH_COLUMNS ?? "40,200").split(",").map(Number)

interface Frame {
  total: number
  js: number
  placeholders: number
  mountedRows: number
}

function percentile(values: number[], p: number): number {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))]!
}

function summarize(label: string, columns: number, frames: Frame[], elementsPerRow = columns + 2): string {
  const total = frames.map((frame) => frame.total)
  const js = frames.map((frame) => frame.js)
  const placeholderFrames = frames.filter((frame) => frame.placeholders > 0).length
  const maxPlaceholders = Math.max(...frames.map((frame) => frame.placeholders))
  const mounted = Math.max(...frames.map((frame) => frame.mountedRows))
  return (
    `| ${columns} | ${label} | ${frames.length} | ${percentile(total, 0.5).toFixed(1)} | ` +
    `${percentile(total, 0.95).toFixed(1)} | ${Math.max(...total).toFixed(1)} | ` +
    `${percentile(js, 0.5).toFixed(1)} | ${percentile(js, 0.95).toFixed(1)} | ` +
    `${elementsPerRow ? `${mounted} (${mounted * elementsPerRow})` : "—"} | ` +
    `${placeholderFrames} (max ${maxPlaceholders}) |`
  )
}

function report(line: string): void {
  // Straight to stderr: vitest swallows console output from passing tests.
  fs.writeSync(2, `${line}\n`)
}

const ITEMS = Array.from({ length: ROWS }, (_, index) => index)

describeBench("result grid on VirtualList", () => {
  beforeAll(() =>
    report(
      "| columns | run | frames | p50 ms | p95 ms | max ms | JS p50 | JS p95 | " +
        "mounted rows (elements) | placeholder frames |\n" +
        "|---|---|---|---|---|---|---|---|---|---|"
    )
  )

  for (const columns of COLUMNS) {
    it(`${columns} columns`, { timeout: 1_800_000 }, () => {
      const mounted = new Set<number>()
      let body!: ScrollController
      let container!: ScrollController

      const row = (index: number) => {
        mounted.add(index)
        onCleanup(() => mounted.delete(index))
        return (
          <View style={{ display: "flex", flexDirection: "row", height: ROW_HEIGHT }}>
            {Array.from({ length: columns }, (_, column) => (
              <Text style={{ width: CELL_WIDTH, flexShrink: 0 }}>{`R${index} C${column}`}</Text>
            ))}
          </View>
        )
      }

      const memoryBefore = process.memoryUsage()
      let started = performance.now()
      const t: SolidNativeTestRoot = createSolidNativeTestRoot()
      t.render(() => (
        <View
          ref={(c) => (container = c)}
          style={{ width: VIEW_WIDTH, height: VIEW_HEIGHT, overflowX: "scroll" }}
        >
          <VirtualList
            ref={(c) => (body = c)}
            items={ITEMS}
            itemHeight={ROW_HEIGHT}
            style={{ width: columns * CELL_WIDTH, height: VIEW_HEIGHT, flexShrink: 0 }}
            renderRow={row}
          />
        </View>
      ))
      const mount = performance.now() - started
      const memoryAfter = process.memoryUsage()

      /** Scroll, draw, then handle what the draw reported: one frame. */
      function frame(scroll: () => void, visible: [number, number]): Frame {
        const start = performance.now()
        scroll()
        let placeholders = 0
        for (let index = visible[0]; index <= visible[1]; index++) {
          if (!mounted.has(index)) placeholders++
        }
        const mountedRows = mounted.size
        t.renderer.flush()
        const drawn = performance.now()
        for (const event of t.renderer.drainEvents()) handleSoloEvent(event)
        flushSolid()
        flushMutations()
        const end = performance.now()
        return { total: end - start, js: end - drawn, placeholders, mountedRows }
      }

      /** Rows inside the viewport at offset `y`. */
      const rowsAt = (y: number): [number, number] => [
        Math.floor(y / ROW_HEIGHT),
        Math.floor((y + VIEW_HEIGHT - 1) / ROW_HEIGHT),
      ]

      const reset = () => {
        body.scrollTo({ y: 0 })
        container.scrollTo({ x: 0 })
        t.renderer.getPaintedText()
      }

      report(
        `| ${columns} | mount | ${(mount).toFixed(0)} ms | RSS +${((memoryAfter.rss - memoryBefore.rss) / 2 ** 20).toFixed(0)} MB | ` +
          `JS heap +${((memoryAfter.heapUsed - memoryBefore.heapUsed) / 2 ** 20).toFixed(0)} MB | | | | | |`
      )

      for (const speed of SPEEDS) {
        reset()
        const step = speed / HZ
        const frames: Frame[] = []
        for (let index = 1; index <= FRAMES; index++) {
          const y = index * step
          frames.push(frame(() => body.scrollTo({ x: 0, y }), rowsAt(y)))
        }
        report(summarize(`${speed} px/s`, columns, frames))
      }

      reset()
      const maxX = columns * CELL_WIDTH - VIEW_WIDTH
      const step = SWEEP_SPEED / HZ
      const sweep: Frame[] = []
      for (let x = step; x < maxX + step; x += step) {
        const target = Math.min(x, maxX)
        sweep.push(frame(() => container.scrollTo({ x: target, y: 0 }), rowsAt(0)))
      }
      report(summarize(`sweep ${SWEEP_SPEED} px/s`, columns, sweep))

      started = performance.now()
      t.unmount()
      report(`| ${columns} | unmount | ${(performance.now() - started).toFixed(0)} ms | | | | | | | |`)
    })
  }
})

describeBench("result grid on DataGrid", () => {
  beforeAll(() =>
    report(
      "| columns | run | frames | p50 ms | p95 ms | max ms | JS p50 | JS p95 | " +
        "mounted rows (elements) | placeholder frames |\n" +
        "|---|---|---|---|---|---|---|---|---|---|"
    )
  )

  for (const columns of COLUMNS) {
    it(`${columns} columns`, { timeout: 1_800_000 }, () => {
      const loaded = new Uint8Array(ROWS)
      let grid!: DataGridController
      const definitions = Array.from({ length: columns }, (_, column) => ({
        key: `c${column}`,
        width: CELL_WIDTH,
      }))
      const load = ({ start, end }: { start: number; end: number }) => {
        const rows: string[][] = []
        for (let index = start; index < end; index++) {
          rows.push(Array.from({ length: columns }, (_, column) => `R${index} C${column}`))
          loaded[index] = 1
        }
        grid.setRows(start, rows)
      }

      const memoryBefore = process.memoryUsage()
      let started = performance.now()
      const t: SolidNativeTestRoot = createSolidNativeTestRoot()
      t.render(() => (
        <DataGrid
          ref={(c) => (grid = c)}
          columns={definitions}
          rowCount={ROWS}
          rowHeight={ROW_HEIGHT}
          style={{ width: VIEW_WIDTH, height: VIEW_HEIGHT }}
          onNeedRows={load}
        />
      ))
      t.getPaintedText()
      const mount = performance.now() - started
      const memoryAfter = process.memoryUsage()

      // The header takes a row, so the body is one row shorter.
      const body = VIEW_HEIGHT - ROW_HEIGHT
      const rowsAt = (y: number): [number, number] => [
        Math.floor(y / ROW_HEIGHT),
        Math.floor((y + body - 1) / ROW_HEIGHT),
      ]

      function frame(scroll: () => void, visible: [number, number]): Frame {
        const start = performance.now()
        scroll()
        let placeholders = 0
        for (let index = visible[0]; index <= visible[1]; index++) {
          if (!loaded[index]) placeholders++
        }
        t.renderer.flush()
        const drawn = performance.now()
        for (const event of t.renderer.drainEvents()) handleSoloEvent(event)
        flushSolid()
        flushMutations()
        const end = performance.now()
        return { total: end - start, js: end - drawn, placeholders, mountedRows: 0 }
      }

      report(
        `| ${columns} | mount | ${mount.toFixed(0)} ms | RSS +${((memoryAfter.rss - memoryBefore.rss) / 2 ** 20).toFixed(0)} MB | ` +
          `JS heap +${((memoryAfter.heapUsed - memoryBefore.heapUsed) / 2 ** 20).toFixed(0)} MB | | | | | |`
      )

      for (const speed of SPEEDS) {
        grid.scrollTo({ x: 0, y: 0 })
        t.getPaintedText()
        const step = speed / HZ
        const frames: Frame[] = []
        for (let index = 1; index <= FRAMES; index++) {
          const y = index * step
          frames.push(frame(() => grid.scrollTo({ x: 0, y }), rowsAt(y)))
        }
        report(summarize(`${speed} px/s`, columns, frames, 0))
      }

      grid.scrollTo({ x: 0, y: 0 })
      t.getPaintedText()
      const maxX = columns * CELL_WIDTH - VIEW_WIDTH
      const step = SWEEP_SPEED / HZ
      const sweep: Frame[] = []
      for (let x = step; x < maxX + step; x += step) {
        const target = Math.min(x, maxX)
        sweep.push(frame(() => grid.scrollTo({ x: target, y: 0 }), rowsAt(0)))
      }
      report(summarize(`sweep ${SWEEP_SPEED} px/s`, columns, sweep, 0))

      started = performance.now()
      t.unmount()
      report(`| ${columns} | unmount | ${(performance.now() - started).toFixed(0)} ms | | | | | | | |`)
    })
  }
})
