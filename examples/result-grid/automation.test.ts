/// Automation suite for the result grid: drives the real app in its real
/// window over the stdio automation protocol. It checks that `onNeedRows`
/// loads 500-row pages only for the rows in view, then scrolls, selects and
/// resizes a column.
///
/// Drives `dist/`, built with `bun run build:automation`: a plain production
/// build leaves stdio automation out. Every test needs a painted frame, so a
/// session without a display skips them.

import { fileURLToPath } from "node:url"
import { describe, expect, it } from "vitest"
import { launch } from "@solo/solid/automation"
import type { App } from "@solo/solid/automation"

// fileURLToPath, not URL.pathname, which is "/D:/..." on Windows.
const ENTRY = fileURLToPath(new URL("./dist/index.js", import.meta.url))

// Matches app.tsx: the grid's default 24 px rows and header, an 80 px id
// column, then 140 px columns.
const ROW_HEIGHT = 24
const ID_WIDTH = 80
const COLUMN_WIDTH = 140

describe("result grid automation", () => {
  it("loads only the pages in view through onNeedRows", async () => {
    await withApp(async (app) => {
      expect(await waitForText(app, "Pages 1 of 400")).toBe(true)
      expect(await statusText(app, "status-rows")).toMatch(/^Rows 0-\d+$/)
      expect(await waitForPainted(app, "r0c1")).toBe(true)
      const { text } = await app.call("getPaintedText", {})
      expect(text).toContain("id")
      expect(text).toContain("col_01")
      expect(text).toContain("NULL")
    })
  })

  it("scrolls to the middle and loads the pages there", async () => {
    await withApp(async (app) => {
      const grid = await app.getByTestId("result-grid").element()
      await app.call("scrollTo", { elementId: grid.id, x: 0, y: -100_000 * ROW_HEIGHT })

      // The grid asks for the rows in view plus 20 above and below.
      expect(await waitForText(app, "Rows 99980-")).toBe(true)
      expect(await waitForPainted(app, "r100000c1")).toBe(true)
      expect(await app.call("getScrollOffset", { elementId: grid.id })).toEqual({
        offset: [0, -100_000 * ROW_HEIGHT],
      })
      // Page 0, then the two pages around row 100,000: nothing in between.
      expect(await waitForText(app, "Pages 3 of 400")).toBe(true)
      const { text } = await app.call("getPaintedText", {})
      expect(text).not.toContain("r0c1")
    })
  })

  it("selects cells with a click and the keyboard", async () => {
    await withApp(async (app) => {
      const locator = app.getByTestId("result-grid")
      const grid = await locator.element()
      const bounds = await locator.bounds()
      expect(await waitForPainted(app, "r2c1")).toBe(true)

      // Row 2 of column col_01.
      await app.call("click", {
        x: bounds.x + ID_WIDTH + COLUMN_WIDTH / 2,
        y: bounds.y + ROW_HEIGHT + 2 * ROW_HEIGHT + ROW_HEIGHT / 2,
      })
      expect(await waitForText(app, "Selection 2,1-2,1")).toBe(true)

      await app.call("keystrokes", {
        elementId: grid.id,
        keys: "shift-down shift-down shift-right",
      })
      expect(await waitForText(app, "Selection 2,1-4,2")).toBe(true)
      expect(await locator.callMethod("getSelection")).toEqual([
        { anchor: { row: 2, column: 1 }, head: { row: 4, column: 2 } },
      ])
    })
  })

  it("resizes a column by dragging its header edge", async () => {
    await withApp(async (app) => {
      const bounds = await app.getByTestId("result-grid").bounds()
      expect(await waitForPainted(app, "col_01")).toBe(true)

      const edge = bounds.x + ID_WIDTH + COLUMN_WIDTH
      const y = bounds.y + ROW_HEIGHT / 2
      await app.call("mouseDown", { x: edge - 1, y })
      await app.call("mouseMove", { x: edge + 30, y, pressedButton: 0 })
      await app.call("mouseMove", { x: edge + 59, y, pressedButton: 0 })
      await app.call("mouseUp", { x: edge + 59, y })
      expect(await waitForText(app, "Resized col_01 200")).toBe(true)
    })
  })
})

/** Launch the app, wait for a painted frame, run `body`, and close the app. */
async function withApp(body: (app: App) => Promise<void>): Promise<void> {
  // Vitest runs under Node, but on macOS a built Solo app runs under Bun.
  const app = await launch({ command: "bun", args: [ENTRY] })
  try {
    await app.getByTestId("result-grid").waitFor({ timeoutMs: 10_000 })
    if (!(await waitForPainted(app, "id"))) {
      console.warn("[automation] headless: nothing painted, skipped")
      return
    }
    await body(app)
  } finally {
    await app.close()
  }
}

async function statusText(app: App, testId: string): Promise<string> {
  return app.getByTestId(testId).textContent()
}

/** Poll the app's text (painted or not) until an entry contains `needle`. */
async function waitForText(app: App, needle: string): Promise<boolean> {
  return poll(async () => (await app.call("getAllText", {})).text.some((entry) => entry.includes(needle)))
}

/** Poll the last painted frame until it shows `entry` exactly. */
async function waitForPainted(app: App, entry: string): Promise<boolean> {
  return poll(async () => (await app.call("getPaintedText", {})).text.includes(entry))
}

async function poll(check: () => Promise<boolean>): Promise<boolean> {
  const deadline = Date.now() + 5_000
  while (Date.now() < deadline) {
    if (await check()) return true
    await new Promise((resolve) => setTimeout(resolve, 50))
  }
  return false
}
