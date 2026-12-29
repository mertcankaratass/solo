/// Automation regression: drive the REAL Solid tasks app in its real Solo
/// window over the stdio automation protocol — the same path application
/// controllers use for Solid apps.
///
/// Platform note: live input synthesis reaches the renderer on every platform
/// (macOS via update_window, elsewhere via the UiCommand channel), but only
/// lands in an element once a frame has painted, because an element exposes
/// its text input handler during paint. So this suite verifies launch/
/// handshake, tree lookup, scroll positioning and cleanup everywhere, and
/// pins down the paint-dependent behaviour per platform.
///
/// Drives `dist/`, built with `bun run build:automation`: a plain production
/// build leaves stdio automation out.

import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { deflateSync, inflateSync } from "node:zlib"
import { describe, expect, it } from "vitest"
import { launch } from "@solo/solid/automation"
import type { App } from "@solo/solid/automation"

// fileURLToPath, not URL.pathname, which is "/D:/..." on Windows.
const ENTRY = fileURLToPath(new URL("./dist/index.js", import.meta.url))

// Vitest runs under Node, but on macOS a built Solo app runs under Bun.
async function launchTasksApp(): Promise<App> {
  const app = await launch({ command: "bun", args: [ENTRY] })
  return app
}

describe("tasks app automation", () => {
  it("boots a real window, serves the protocol, and cleans up", async () => {
    const app = await launchTasksApp()
    try {
      const capabilities = await app.call("initialize", {
        protocolVersion: 1,
        client: "tasks-app-regression",
      })
      expect(capabilities.protocolVersion).toBe(1)
      expect(capabilities.capabilities).toContain("tree")
    } finally {
      await app.close()
    }
  })

  it("exposes the task list through the retained tree", async () => {
    const app = await launchTasksApp()
    try {
      const list = await app.getByTestId("task-list").waitFor({ timeoutMs: 10_000 })
      expect(list.type).toBe("div")

      const { text } = await app.call("getAllText", {})
      expect(text).toContain("Finish renderer cleanup")
      expect(text).toContain("Decouple GPUI from Zed")
    } finally {
      await app.close()
    }
  }, 30_000)

  it("programmatic scroll moves the list's scroll offset", async () => {
    const app = await launchTasksApp()
    try {
      const list = await app.getByTestId("task-list").element()

      // Scroll offsets are geometry-derived; wait for the first painted frame.
      const painted = await waitForPaint(app)
      if (!painted) {
        // Headless environment (no display server): frames never draw, scroll
        // handles have no geometry, and every offset clamps to [0, 0]. Assert
        // the commands are at least accepted end-to-end.
        await expect(
          app.call("scrollTo", { elementId: list.id, x: 0, y: -200 })
        ).resolves.toEqual({ ok: true })
        const offset = await app.call("getScrollOffset", { elementId: list.id })
        expect(offset).toBeDefined()
        console.warn("[automation] headless: skipped paint-dependent assertions")
        return
      }

      const before = await app.call("getScrollOffset", { elementId: list.id })
      // Scroll up by 200px (offsets are negative going down).
      await app.call("scrollTo", { elementId: list.id, x: 0, y: -200 })
      let after = await app.call("getScrollOffset", { elementId: list.id })
      for (let i = 0; i < 20 && sameOffset(before.offset, after.offset); i++) {
        await new Promise((resolve) => setTimeout(resolve, 50))
        after = await app.call("getScrollOffset", { elementId: list.id })
      }
      expect(sameOffset(before.offset, after.offset)).toBe(false)

      function sameOffset(a: readonly number[] | null, b: readonly number[] | null): boolean {
        const [ax = 0, ay = 0] = a ?? []
        const [bx = 0, by = 0] = b ?? []
        return ax === bx && ay === by
      }
    } finally {
      await app.close()
    }
  }, 30_000)

  /** Poll until paint bounds exist (a frame has drawn), max ~5s. */
  async function waitForPaint(app: App): Promise<boolean> {
    for (let i = 0; i < 50; i++) {
      const tree = await app.call("getTree", {})
      if (hasBounds(tree.tree)) return true
      await new Promise((resolve) => setTimeout(resolve, 100))
    }
    return false
  }

  function hasBounds(node: unknown): boolean {
    if (typeof node !== "object" || node === null) return false
    if ("bounds" in node && node.bounds != null) return true
    for (const child of (node as { children?: unknown[] }).children ?? []) {
      if (hasBounds(child)) return true
    }
    return false
  }

  it("injects wheel events through the GPUI event boundary", async () => {
    const app = await launchTasksApp()
    try {
      const list = await app.getByTestId("task-list").element()

      const before = await app.call("getScrollOffset", { elementId: list.id })
      await app.call("scrollWheel", { x: 240, y: 320, deltaX: 0, deltaY: -240 })

      let after = await app.call("getScrollOffset", { elementId: list.id })
      for (let i = 0; i < 20 && same(before.offset, after.offset); i++) {
        await new Promise((resolve) => setTimeout(resolve, 50))
        after = await app.call("getScrollOffset", { elementId: list.id })
      }

      // Scroll offsets are geometry-derived from the last painted frame.
      // Headless environments never paint, so offsets stay clamped at [0, 0]
      // there; on any session with a display the wheel must move the list.
      const { text } = await app.call("getPaintedText", {})
      if (text.length > 0) {
        expect(same(before.offset, after.offset), "wheel did not move the list").toBe(false)
      }
      expect(after.offset).toBeDefined()

      function same(a: readonly number[] | null, b: readonly number[] | null): boolean {
        const [ax = 0, ay = 0] = a ?? []
        const [bx = 0, by = 0] = b ?? []
        return ax === bx && ay === by
      }
    } finally {
      await app.close()
    }
  }, 30_000)

  it("clicks through painted bounds and captures a screenshot", async () => {
    const app = await launchTasksApp()
    try {
      const firstTask = app.getByTestId("task-1")
      await firstTask.getByTestId("checkbox-off").waitFor({ timeoutMs: 15_000 })

      // click() hit-tests the element's painted bounds, which are recorded
      // during paint on the UI thread.
      await firstTask.getByTestId("checkbox-off").click()
      await firstTask.getByTestId("checkbox-on").waitFor({ timeoutMs: 5_000 })

      // CI keeps screenshots for failed runs by pointing this at an artifact
      // directory; a local run uses and removes a temp directory.
      const retained = process.env.SOLO_SCREENSHOT_DIR
      const dir = retained ?? mkdtempSync(join(tmpdir(), "tasks-automation-"))
      if (retained) mkdirSync(retained, { recursive: true })
      try {
        const path = await app.screenshot({
          path: join(dir, `window-${process.pid}.png`),
        })
        const bytes = readFileSync(path)
        // A PNG starts with this 8-byte signature.
        expect(bytes.subarray(0, 8)).toEqual(
          Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
        )
        const png = parsePng(bytes)
        expect(png.width).toBeGreaterThan(0)
        expect(png.height).toBeGreaterThan(0)
        // Ensure the screenshot is not a uniform or uninitialized all-black frame
        const uniqueBytes = new Set(png.pixels)
        expect(uniqueBytes.size).toBeGreaterThan(1)
        // Verify pixels match known app colors (#1e1e2e -> 0x1e, 0x2e)
        expect(uniqueBytes.has(0x1e)).toBe(true)
        expect(uniqueBytes.has(0x2e)).toBe(true)
      } finally {
        if (!retained) rmSync(dir, { recursive: true, force: true })
      }
    } finally {
      await app.close()
    }
  }, 30_000)

  function parsePng(buffer: Buffer): { width: number; height: number; pixels: Buffer } {
    let offset = 8
    const idatParts: Buffer[] = []
    let width = 0
    let height = 0
    while (offset < buffer.length) {
      const length = buffer.readUInt32BE(offset)
      const type = buffer.subarray(offset + 4, offset + 8).toString("ascii")
      if (type === "IHDR") {
        width = buffer.readUInt32BE(offset + 8)
        height = buffer.readUInt32BE(offset + 12)
      } else if (type === "IDAT") {
        idatParts.push(buffer.subarray(offset + 8, offset + 8 + length))
      }
      offset += 12 + length
    }
    const decompressed = inflateSync(Buffer.concat(idatParts))
    return { width, height, pixels: decompressed }
  }

  it("reorders tasks by dragging one row onto another", async () => {
    const app = await launchTasksApp()
    try {
      await app.getByTestId("task-3").waitFor({ timeoutMs: 15_000 })
      if (!(await waitForPaint(app))) {
        console.warn("[automation] headless: skipped paint-dependent assertions")
        return
      }
      const order = async () => {
        const { text } = await app.call("getAllText", {})
        return ["Finish renderer cleanup", "Decouple GPUI from Zed", "Add lifecycle tests"].map(
          (title) => text.indexOf(title)
        )
      }
      const [first, second, third] = await order()
      expect(first).toBeLessThan(second!)
      expect(second).toBeLessThan(third!)

      // Task 1 moves to task 3's place: 2, 3, 1.
      await app.getByTestId("task-1").dragTo(app.getByTestId("task-3"))
      for (let i = 0; i < 50; i++) {
        const [a, , c] = await order()
        if (a! > c!) break
        await new Promise((resolve) => setTimeout(resolve, 100))
      }
      const [a, b, c] = await order()
      expect(b).toBeLessThan(c!)
      expect(c).toBeLessThan(a!)
    } finally {
      await app.close()
    }
  }, 30_000)

  it("filters the list with the Select control, by mouse and by keyboard", async () => {
    const app = await launchTasksApp()
    try {
      await app.getByTestId("filter-select").waitFor({ timeoutMs: 15_000 })
      if (!(await waitForPaint(app))) {
        console.warn("[automation] headless: skipped paint-dependent assertions")
        return
      }
      const titles = async () => (await app.call("getAllText", {})).text
      const waitUntil = async (check: (text: string[]) => boolean) => {
        for (let i = 0; i < 50; i++) {
          if (check(await titles())) return
          await new Promise((resolve) => setTimeout(resolve, 100))
        }
      }

      // Complete the first task with the Checkbox control.
      await app.getByTestId("task-1").getByTestId("checkbox-off").click()
      await app.getByTestId("task-1").getByTestId("checkbox-on").waitFor({ timeoutMs: 5_000 })

      // Mouse: open the list and pick "Done".
      await app.getByTestId("filter-select").click()
      await app.getByTestId("filter-select-option-2").waitFor({ timeoutMs: 5_000 })
      await app.getByTestId("filter-select-option-2").click()
      await waitUntil((text) => !text.includes("Decouple GPUI from Zed"))
      let text = await titles()
      expect(text).toContain("Finish renderer cleanup")
      expect(text).not.toContain("Decouple GPUI from Zed")

      // Keyboard: Down opens on "Done", Up moves to "Active", Enter picks it.
      const select = app.getByTestId("filter-select")
      await select.press("down")
      await select.press("up")
      await select.press("enter")
      await waitUntil((text) => !text.includes("Finish renderer cleanup"))
      text = await titles()
      expect(text).not.toContain("Finish renderer cleanup")
      expect(text).toContain("Decouple GPUI from Zed")
      expect(await app.getByTestId("filter-select-list").count()).toBe(0)
    } finally {
      await app.close()
    }
  }, 30_000)

  it("types into the composer with fill() and press()", async () => {
    const app = await launchTasksApp()
    try {
      const input = app.getByTestId("new-task-input")

      // The issue's regression snippet. Every call must resolve: before this
      // change the live adapter threw "not live yet" for all four keyboard
      // methods, so Locator.fill and Locator.press were unusable here.
      await expect(input.fill("news")).resolves.toBeUndefined()
      await expect(input.press("cmd-a")).resolves.toBeUndefined()
      await expect(input.press("backspace")).resolves.toBeUndefined()
      await expect(input.fill("İstanbul 世界")).resolves.toBeUndefined()
      await expect(input.press("enter")).resolves.toBeUndefined()

      const { text } = await app.call("getPaintedText", {})
      if (text.length === 0) {
        // Headless (no display server): nothing paints, so no input handler is
        // installed and no keystroke can land in the composer. The commands
        // still round-tripped through the live renderer and resolved, which
        // is all that can be proven without a window.
        console.warn("[automation] headless: skipped paint-dependent assertions")
        return
      }

      // A display is present, so the full chain is exercised: keystrokes reach
      // the focused composer, onChange updates the Solid signal, and Enter
      // submits into the store — observable as a new row in the tree.
      const final = await waitForText(app, "İstanbul 世界")
      expect(final.some((entry) => entry.includes("İstanbul 世界"))).toBe(true)
    } finally {
      await app.close()
    }
  }, 30_000)

  it("drives the SQL editor through its controller methods", async () => {
    const app = await launchTasksApp()
    try {
      const editor = app.getByTestId("query-editor")
      await editor.waitFor({ timeoutMs: 10_000 })
      expect(await editor.callMethod("getText")).toBe(
        "SELECT title FROM tasks WHERE completed = false"
      )
      const highlighted = await editor.callMethod("setHighlights", {
        revision: await editor.callMethod("revision"),
        highlights: [{ start: 0, end: 6, token: "keyword" }],
      })
      expect(highlighted).toMatchObject({ applied: true })

      if (!(await waitForPaint(app))) {
        // Headless: no keystroke can land, but the controller still answers.
        expect(typeof (await editor.callMethod("revision"))).toBe("number")
        console.warn("[automation] headless: skipped paint-dependent assertions")
        return
      }

      // Type, then edit from "JS" against the revision before the last key.
      await editor.fill("SELECT 1")
      const revision = (await editor.callMethod("revision")) as number
      await editor.press("2")
      expect(await editor.callMethod("getText")).toBe("SELECT 12")

      const result = await editor.callMethod("applyEdits", {
        revision,
        edits: [{ start: 0, end: 6, text: "select" }],
      })
      expect(result).toEqual({ applied: true, revision: revision + 2 })
      expect(await editor.callMethod("getText")).toBe("select 12")

      // An edit into a range changed since is refused.
      const stale = await editor.callMethod("applyEdits", {
        revision,
        edits: [{ start: 0, end: 3, text: "sel" }],
      })
      expect(stale).toEqual({ applied: false, reason: "conflict", revision: revision + 2 })

      // A selection set from code reaches onSelectionChange.
      await editor.callMethod("setSelections", { selections: [{ anchor: 0, head: 6 }] })
      expect(await editor.callMethod("getSelections")).toEqual([{ anchor: 0, head: 6 }])
      const text = await waitForText(app, "Selection 0-6")
      expect(text).toContain("Selection 0-6")
    } finally {
      await app.close()
    }
  }, 30_000)

  it("rejects a malformed keystroke before it reaches the renderer", async () => {
    const app = await launchTasksApp()
    try {
      // Parsing happens on the calling thread, before the platform split, so
      // the error reaches the controller with the offending token instead of
      // being swallowed by the fire-and-forget UiCommand channel.
      const error = await app
        .call("keystrokes", { keys: "cmd-totally-bogus" })
        .then(() => null)
        .catch((e: unknown) => e)

      expect(error).toBeInstanceOf(Error)
      expect((error as Error).message).toContain("cmd-totally-bogus")
      // The error CODE is deliberately not pinned: on macOS the native method
      // is compiled in, so its throw is a genuine failure and the adapter
      // passes it through (reported as Protocol); off macOS it is re-tagged as
      // Unsupported. The token in the message is what the controller needs.
    } finally {
      await app.close()
    }
  }, 30_000)

  it.skipIf(process.platform === "darwin")("delivers deep-link URLs from a second launch into the running instance", async () => {
    const app = await launchTasksApp()
    try {
      const { execFile } = await import("node:child_process")
      const { promisify } = await import("node:util")
      const exec = promisify(execFile)

      await exec("bun", [ENTRY, "tasks://open-deep-link-target"])

      const found = await waitForText(app, "Link: tasks://open-deep-link-target")
      expect(found.some((entry) => entry.includes("Link: tasks://open-deep-link-target"))).toBe(true)
    } finally {
      await app.close()
    }
  }, 30_000)

  it("opens a context menu on Windows, verifies items and layout, navigates with keyboard, and dismisses on Escape or outside click", async () => {
    const app = await launchTasksApp()
    try {
      const firstTask = app.getByTestId("task-1")
      const menuBtn = firstTask.getByTestId("task-menu-btn")
      await menuBtn.waitFor({ timeoutMs: 15_000 })

      // 1. Open context menu via right click on task row
      const firstTaskBounds = await firstTask.bounds()
      const firstTaskNode = await firstTask.element()
      await app.call("mouseDown", {
        x: firstTaskBounds.x + firstTaskBounds.width / 2,
        y: firstTaskBounds.y + firstTaskBounds.height / 2,
        button: 2,
        elementId: firstTaskNode.id,
      })
      await waitForStatus(app, "open")

      // 2. Context menu items are drawn via chrome_text in GPUI overlay on Linux and Windows
      if (process.platform !== "darwin") {
        const painted = await app.call("getPaintedText", {})
        expect(painted.text.length).toBeGreaterThan(0)
        expect(painted.text).toContain("Toggle complete")
        expect(painted.text).toContain("Inspect Task")
        expect(painted.text).toContain("Set Priority")
        expect(painted.text).toContain("Delete task")
      }

      // 3. Dismiss via Escape
      await app.call("keystrokes", { keys: "escape" })
      await waitForStatus(app, "cancelled")
      expect(await getStatus(app)).toBe("cancelled")

      // 4. Re-open menu via menu button, navigate with Down arrows (skipping separator and disabled item), select via Enter
      await menuBtn.click()
      await waitForStatus(app, "open")

      // First 'down' highlights item 0 ('toggle')
      // Second 'down' skips separator and disabled 'inspect' item, landing on item 4 ('priority')
      await app.call("keystrokes", { keys: "down down enter" })
      await waitForStatus(app, "priority")
      expect(await getStatus(app)).toBe("priority")

      // 5. Re-open menu, dismiss by clicking outside (backdrop takes click on Linux and Windows)
      if (process.platform !== "darwin") {
        await menuBtn.click()
        await waitForStatus(app, "open")

        await app.call("click", { x: 5, y: 5 })
        await waitForStatus(app, "cancelled")
        expect(await getStatus(app)).toBe("cancelled")
      }

      // 6. Test menu action store effect: toggle task completed
      await menuBtn.click()
      await waitForStatus(app, "open")
      await app.call("keystrokes", { keys: "down enter" })
      await waitForStatus(app, "toggle")
      await firstTask.getByTestId("checkbox-on").waitFor({ timeoutMs: 5_000 })
    } finally {
      await app.close()
    }
  }, 30_000)

  async function getStatus(app: App): Promise<string> {
    return await app.getByTestId("menu-status").textContent()
  }

  async function waitForStatus(app: App, expected: string): Promise<void> {
    const deadline = Date.now() + 10_000
    while (Date.now() < deadline) {
      try {
        const text = await app.getByTestId("menu-status").textContent()
        if (text === expected) return
      } catch {}
      await new Promise((resolve) => setTimeout(resolve, 50))
    }
    const current = await app.getByTestId("menu-status").textContent()
    expect(current).toBe(expected)
  }

  it("plays the system alert sound via beep() with a window open", async () => {
    const app = await launchTasksApp()
    try {
      const beepBtn = app.getByTestId("beep-btn")
      await beepBtn.waitFor({ timeoutMs: 15_000 })
      const status = app.getByTestId("beep-status")
      expect(await status.textContent()).toBe("idle")

      await beepBtn.click()

      const deadline = Date.now() + 10_000
      let text = await status.textContent()
      while (Date.now() < deadline && text === "idle") {
        await new Promise((r) => setTimeout(r, 50))
        text = await status.textContent()
      }
      expect(text).toBe("ok")
    } finally {
      await app.close()
    }
  }, 30_000)

  it("reports system appearance matching the host OS and survives observer remount", async () => {
    const app = await launchTasksApp()
    try {
      const readout = app.getByTestId("system-appearance")
      await readout.waitFor({ timeoutMs: 15_000 })
      const initial = await readout.textContent()
      expect(initial).toMatch(/^appearance:(light|dark)$/)

      if (process.platform === "win32") {
        const reg = spawnSync(
          "reg",
          [
            "query",
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "/v",
            "AppsUseLightTheme",
          ],
          { encoding: "utf8" },
        )
        const match = reg.status === 0 ? reg.stdout.match(/AppsUseLightTheme\s+REG_DWORD\s+0x([0-9a-f]+)/i) : null
        if (match) {
          const expected = parseInt(match[1]!, 16) === 0 ? "appearance:dark" : "appearance:light"
          expect(initial).toBe(expected)
        }
      }

      // Unmount and remount the consumer to exercise native observer disposal
      // and re-subscription on the live window.
      const toggle = app.getByTestId("toggle-appearance-mounted")
      await toggle.click()
      const unmountDeadline = Date.now() + 5_000
      while (Date.now() < unmountDeadline && (await readout.count()) > 0) {
        await new Promise((r) => setTimeout(r, 50))
      }
      expect(await readout.count()).toBe(0)

      await toggle.click()
      await readout.waitFor({ timeoutMs: 5_000 })
      expect(await readout.textContent()).toBe(initial)
    } finally {
      await app.close()
    }
  }, 30_000)

  it.skipIf(process.platform === "darwin")(
    "shows an in-window alert, rejects a concurrent alert, and answers via Escape and Enter",
    async () => {
      const app = await launchTasksApp()
      try {
        const alertBtn = app.getByTestId("show-alert-btn")
        const status = app.getByTestId("alert-status")
        await alertBtn.waitFor({ timeoutMs: 15_000 })
        expect(await status.textContent()).toBe("idle")

        const waitForAlertStatus = async (expected: string) => {
          const deadline = Date.now() + 10_000
          let current = await status.textContent()
          while (Date.now() < deadline && current !== expected) {
            await new Promise((r) => setTimeout(r, 50))
            current = await status.textContent()
          }
          expect(current).toBe(expected)
        }

        const waitForPaintedAlert = async () => {
          const deadline = Date.now() + 10_000
          let painted: string[] = []
          while (Date.now() < deadline) {
            painted = (await app.call("getPaintedText", {})).text
            if (painted.includes("Delete 3 files?")) return painted
            await new Promise((r) => setTimeout(r, 50))
          }
          return painted
        }

        // 1. Open alert, verify painted text & concurrent rejection, answer Cancel via Escape.
        await alertBtn.click()
        const painted = await waitForPaintedAlert()
        expect(painted).toContain("Delete 3 files?")
        expect(painted).toContain("They move to the Trash.")
        expect(painted).toContain("Delete")
        expect(painted).toContain("Keep")
        expect(painted).toContain("Cancel")

        await app.call("keystrokes", { keys: "escape" })
        await waitForAlertStatus("answer:2;concurrent:rejected")

        // 2. Re-open alert and answer default button (index 0) via Enter.
        await alertBtn.click()
        await waitForPaintedAlert()
        await app.call("keystrokes", { keys: "enter" })
        await waitForAlertStatus("answer:0;concurrent:rejected")
      } finally {
        await app.close()
      }
    },
    30_000,
  )

  it.runIf(process.platform === "win32")(
    "opens and cancels native Windows file open, directory, multiple, and save dialogs",
    () => {
      const nativeIndex = fileURLToPath(new URL("../../packages/native/index.js", import.meta.url))
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-dialogs-"))
      const probePath = join(workDir, "probe.ts")
      writeFileSync(
        probePath,
        `
import { dlopen, FFIType, ptr } from "bun:ffi"
import { tmpdir } from "node:os"
import { SoloRenderer } from ${JSON.stringify(nativeIndex)}

const user32 = dlopen("user32.dll", {
  FindWindowExW: { args: [FFIType.ptr, FFIType.ptr, FFIType.ptr, FFIType.ptr], returns: FFIType.ptr },
  GetWindowThreadProcessId: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.u32 },
  IsWindowVisible: { args: [FFIType.ptr], returns: FFIType.i32 },
  PostMessageW: { args: [FFIType.ptr, FFIType.u32, FFIType.u64, FFIType.i64], returns: FFIType.i32 },
})
const wide = (s: string) => Buffer.from(s + "\\0", "utf16le")
const WM_CLOSE = 0x0010

function findDialog(): number {
  const cls = wide("#32770")
  const pidBuf = new Uint32Array(1)
  let hwnd = 0
  while (true) {
    hwnd = Number(user32.symbols.FindWindowExW(0, hwnd, cls, 0))
    if (!hwnd) return 0
    user32.symbols.GetWindowThreadProcessId(hwnd, ptr(pidBuf))
    if (pidBuf[0] === process.pid && user32.symbols.IsWindowVisible(hwnd) !== 0) {
      return hwnd
    }
  }
}

async function waitForDialog(timeoutMs = 10_000): Promise<number> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const hwnd = findDialog()
    if (hwnd) return hwnd
    await new Promise((r) => setTimeout(r, 50))
  }
  throw new Error("Timed out waiting for native #32770 dialog")
}

const renderer = new SoloRenderer()
renderer.init({ title: \`SoloWinDialogs_\${process.pid}\`, width: 360, height: 260 })

try {
  const pOpen = renderer.selectFiles(JSON.stringify({}))
  const dlgOpen = await waitForDialog()
  let concurrentRejected = false
  try {
    await renderer.selectFiles(JSON.stringify({}))
  } catch (err) {
    concurrentRejected = String(err).includes("already open")
  }
  user32.symbols.PostMessageW(dlgOpen, WM_CLOSE, 0, 0)
  const openResult = await pOpen

  const pDir = renderer.selectFiles(JSON.stringify({ directories: true }))
  const dlgDir = await waitForDialog()
  user32.symbols.PostMessageW(dlgDir, WM_CLOSE, 0, 0)
  const dirResult = await pDir

  const pMulti = renderer.selectFiles(JSON.stringify({ multiple: true, prompt: "Import" }))
  const dlgMulti = await waitForDialog()
  user32.symbols.PostMessageW(dlgMulti, WM_CLOSE, 0, 0)
  const multiResult = await pMulti

  const pSave = renderer.selectSavePath(JSON.stringify({
    suggestedName: "Notes 世界.md",
    initialDirectory: tmpdir(),
  }))
  const dlgSave = await waitForDialog()
  user32.symbols.PostMessageW(dlgSave, WM_CLOSE, 0, 0)
  const saveResult = await pSave

  console.log(JSON.stringify({
    openShown: dlgOpen !== 0,
    concurrentRejected,
    openResult,
    dirShown: dlgDir !== 0,
    dirResult,
    multiShown: dlgMulti !== 0,
    multiResult,
    saveShown: dlgSave !== 0,
    saveResult,
  }))
} finally {
  renderer.quitApplication()
  process.exit(0)
}
`,
      )
      try {
        const res = spawnSync("bun", [probePath], { encoding: "utf8", timeout: 25_000 })
        if (res.status !== 0) {
          throw new Error(`Windows file dialog probe failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        expect(JSON.parse(line)).toEqual({
          openShown: true,
          concurrentRejected: true,
          openResult: null,
          dirShown: true,
          dirResult: null,
          multiShown: true,
          multiResult: null,
          saveShown: true,
          saveResult: null,
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    30_000,
  )

  it("dispatches application command shortcuts across focus, enabled state, and disposal", async () => {
    const app = await launchTasksApp()
    const shortcut = process.platform === "darwin" ? "cmd-r" : "ctrl-r"
    try {
      const status = app.getByTestId("cmd-status")
      await status.waitFor({ timeoutMs: 15_000 })
      expect(await status.textContent()).toBe("count:0 enabled:true mounted:true")

      const waitForCmdStatus = async (expected: string) => {
        const deadline = Date.now() + 10_000
        let current = await status.textContent()
        while (Date.now() < deadline && current !== expected) {
          await new Promise((r) => setTimeout(r, 50))
          current = await status.textContent()
        }
        expect(current).toBe(expected)
      }

      // 1. Registered shortcut fires its callback in a live window.
      await app.call("keystrokes", { keys: shortcut })
      await waitForCmdStatus("count:1 enabled:true mounted:true")

      // 2. Unscoped primary-command shortcut reaches the command while a native
      //    <input> has focus.
      const input = app.getByTestId("new-task-input")
      await input.click()
      await app.call("keystrokes", { keys: shortcut })
      await waitForCmdStatus("count:2 enabled:true mounted:true")

      // 3. Same while a native <textarea> has focus.
      const textarea = app.getByTestId("query-editor")
      await textarea.click()
      await app.call("keystrokes", { keys: shortcut })
      await waitForCmdStatus("count:3 enabled:true mounted:true")

      // 4. Disabling the command suppresses dispatch; re-enabling restores it.
      const toggleEnabled = app.getByTestId("toggle-cmd-enabled")
      await toggleEnabled.click()
      await waitForCmdStatus("count:3 enabled:false mounted:true")

      await app.call("keystrokes", { keys: shortcut })
      await new Promise((r) => setTimeout(r, 200))
      expect(await status.textContent()).toBe("count:3 enabled:false mounted:true")

      await toggleEnabled.click()
      await waitForCmdStatus("count:3 enabled:true mounted:true")

      await app.call("keystrokes", { keys: shortcut })
      await waitForCmdStatus("count:4 enabled:true mounted:true")

      // 5. Disposing the owner unregisters the command.
      const toggleMounted = app.getByTestId("toggle-cmd-mounted")
      await toggleMounted.click()
      await waitForCmdStatus("count:4 enabled:true mounted:false")

      await app.call("keystrokes", { keys: shortcut })
      await new Promise((r) => setTimeout(r, 200))
      expect(await status.textContent()).toBe("count:4 enabled:true mounted:false")
    } finally {
      await app.close()
    }
  }, 30_000)

  it("opens a secondary window, clicks into it, toggles window state, and handles guarded close", async () => {
    const app = await launchTasksApp()
    try {
      // 1. Initial tree only has main window
      const initialTree = await app.call("getTree", {})
      expect(initialTree.windows ?? []).toHaveLength(0)

      // 2. Click the open-secondary-window button in the main window
      const openBtn = app.getByTestId("open-secondary-window")
      await openBtn.waitFor({ timeoutMs: 15_000 })
      await openBtn.click()

      // 3. Wait for the secondary window to appear in the tree
      const secondaryRoot = app.getByTestId("secondary-window-root")
      await secondaryRoot.waitFor({ timeoutMs: 10_000 })

      // 4. Verify getTree() now includes the secondary window
      const treeWithSecondary = await app.call("getTree", {})
      expect(treeWithSecondary.windows ?? []).toHaveLength(1)

      // 5. Verify the secondary window sees the shared state (total tasks)
      const tasksElem = app.getByTestId("secondary-total-tasks")
      await tasksElem.waitFor({ timeoutMs: 10_000 })
      expect(await tasksElem.textContent()).toContain("Total tasks: 25")

      // 6. Click an element inside the secondary window (verifies automation routing across windows)
      const counterElem = app.getByTestId("secondary-counter")
      await counterElem.waitFor({ timeoutMs: 10_000 })
      expect(await counterElem.textContent()).toContain("Counter: 0")

      const incBtn = app.getByTestId("secondary-increment-btn")
      await incBtn.click()

      let counterText = await counterElem.textContent()
      for (let i = 0; i < 20 && !counterText.includes("Counter: 1"); i++) {
        await new Promise((r) => setTimeout(r, 100))
        counterText = await counterElem.textContent()
      }
      expect(counterText).toContain("Counter: 1")

      // 7. Test window state manipulation from the secondary window
      const testStateBtn = app.getByTestId("secondary-test-state-btn")
      await testStateBtn.click()

      const stateLogElem = app.getByTestId("secondary-state-log")
      let stateLogText = await stateLogElem.textContent()
      for (let i = 0; i < 20 && !stateLogText.includes("resized:420x320"); i++) {
        await new Promise((r) => setTimeout(r, 100))
        stateLogText = await stateLogElem.textContent()
      }
      expect(stateLogText).toMatch(/initial:360x30\d/)
      expect(stateLogText).toContain("resized:420x320")
      expect(stateLogText).toContain("wasMax:false")
      if (process.platform === "linux") {
        // Headless X11 (xvfb without a window manager) does not process EWMH maximize/fullscreen messages
        expect(stateLogText).toContain("isMax:false")
        expect(stateLogText).toContain("fs:false")
      } else {
        expect(stateLogText).toContain("isMax:true")
        expect(stateLogText).toContain("fs:true")
      }
      expect(stateLogText).toContain("restored:true")

      // 8. Test guarded close request: requestClose leaves window open
      const requestCloseBtn = app.getByTestId("secondary-request-close-btn")
      await requestCloseBtn.click()

      // The guarded close request fired, revealing the confirm close button
      const confirmCloseBtn = app.getByTestId("secondary-confirm-close-btn")
      await confirmCloseBtn.waitFor({ timeoutMs: 5_000 })

      // Window is still open!
      const treeStillOpen = await app.call("getTree", {})
      expect(treeStillOpen.windows ?? []).toHaveLength(1)

      // 9. Confirm and close the window
      await confirmCloseBtn.click()

      // 10. Wait for the secondary window to disappear from getTree
      let finalTree = await app.call("getTree", {})
      for (let i = 0; i < 20 && (finalTree.windows ?? []).length > 0; i++) {
        await new Promise((r) => setTimeout(r, 100))
        finalTree = await app.call("getTree", {})
      }
      expect(finalTree.windows ?? []).toHaveLength(0)
    } finally {
      await app.close()
    }
  }, 45_000)

  it.runIf(process.platform === "win32")(
    "shows windows on Windows even when launched with STARTF_USESHOWWINDOW = SW_HIDE",
    () => {
      // `bun run` and `Bun.$` spawn children on Windows with
      // STARTUPINFO.wShowWindow = SW_HIDE. Launch each scenario in a fresh
      // `Bun.$` child so every case starts with an unconsumed SW_HIDE.
      const nativeIndex = fileURLToPath(new URL("../../packages/native/index.js", import.meta.url))
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-show-"))
      const probePath = join(workDir, "probe.ts")
      const wrapperPath = join(workDir, "wrapper.ts")
      writeFileSync(
        probePath,
        `
import { dlopen, FFIType } from "bun:ffi"
import { SoloRenderer } from ${JSON.stringify(nativeIndex)}

const user32 = dlopen("user32.dll", {
  FindWindowW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.ptr },
  IsWindowVisible: { args: [FFIType.ptr], returns: FFIType.i32 },
  ShowWindow: { args: [FFIType.ptr, FFIType.i32], returns: FFIType.i32 },
})
const wide = (text: string) => Buffer.from(text + "\\0", "utf16le")
const find = (title: string) => user32.symbols.FindWindowW(wide("Zed::Window"), wide(title))
const visible = (hwnd: number) => user32.symbols.IsWindowVisible(hwnd) !== 0

const scenario = process.argv[2]
const title = \`SoloWinShow_\${scenario}_\${process.pid}\`
const renderer = new SoloRenderer()
let result: Record<string, unknown> = {}

if (scenario === "default") {
  renderer.init({ title, width: 420, height: 320 })
  const hwnd = find(title)
  result = { found: hwnd !== 0, visible: hwnd !== 0 && visible(hwnd), size: renderer.getWindowSize() }
} else if (scenario === "hidden-then-show") {
  renderer.init({ title, width: 420, height: 320, show: false })
  const hwnd = find(title)
  const before = hwnd !== 0 && visible(hwnd)
  renderer.showWindow()
  const after = hwnd !== 0 && visible(hwnd)
  result = { found: hwnd !== 0, before, after, size: renderer.getWindowSize() }
} else if (scenario === "reshow-hidden") {
  renderer.init({ title, width: 420, height: 320 })
  const hwnd = find(title)
  user32.symbols.ShowWindow(hwnd, 0) // SW_HIDE
  const whileHidden = hwnd !== 0 && visible(hwnd)
  renderer.showWindow()
  const after = hwnd !== 0 && visible(hwnd)
  result = { found: hwnd !== 0, whileHidden, after }
} else if (scenario === "fullscreen") {
  renderer.init({ title, width: 420, height: 320, fullscreen: true })
  const hwnd = find(title)
  result = {
    found: hwnd !== 0,
    visible: hwnd !== 0 && visible(hwnd),
    fullscreen: renderer.isWindowFullscreen(),
  }
} else if (scenario === "hidden-fullscreen-then-show") {
  renderer.init({ title, width: 420, height: 320, show: false, fullscreen: true })
  const hwnd = find(title)
  const before = hwnd !== 0 && visible(hwnd)
  renderer.showWindow()
  const after = hwnd !== 0 && visible(hwnd)
  result = {
    found: hwnd !== 0,
    before,
    after,
    fullscreen: renderer.isWindowFullscreen(),
  }
} else if (scenario === "secondary-after-hidden-main") {
  const secondaryTitle = \`\${title}_secondary\`
  renderer.init({ title, width: 420, height: 320, show: false })
  renderer.applyBatch(JSON.stringify([["createElement", 1, "div"]]))
  renderer.openWindow(1, { title: secondaryTitle, width: 360, height: 300 })
  const mainHwnd = find(title)
  const secHwnd = find(secondaryTitle)
  result = {
    mainVisible: mainHwnd !== 0 && visible(mainHwnd),
    secondaryFound: secHwnd !== 0,
    secondaryVisible: secHwnd !== 0 && visible(secHwnd),
  }
}

console.log(JSON.stringify(result))
renderer.quitApplication()
process.exit(0)
`,
      )
      writeFileSync(
        wrapperPath,
        `import { $ } from "bun"\nawait $\`bun \${process.argv[2]} \${process.argv[3]}\`\n`,
      )

      const runScenario = (scenario: string): Record<string, unknown> => {
        const res = spawnSync("bun", [wrapperPath, probePath, scenario], {
          encoding: "utf8",
          timeout: 15_000,
        })
        if (res.status !== 0) {
          throw new Error(`Scenario ${scenario} failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        return JSON.parse(line)
      }

      try {
        expect(runScenario("default")).toEqual({
          found: true,
          visible: true,
          size: { width: 420, height: 320 },
        })
        expect(runScenario("hidden-then-show")).toEqual({
          found: true,
          before: false,
          after: true,
          size: { width: 420, height: 320 },
        })
        expect(runScenario("reshow-hidden")).toEqual({
          found: true,
          whileHidden: false,
          after: true,
        })
        expect(runScenario("fullscreen")).toEqual({
          found: true,
          visible: true,
          fullscreen: true,
        })
        expect(runScenario("hidden-fullscreen-then-show")).toEqual({
          found: true,
          before: false,
          after: true,
          fullscreen: true,
        })
        expect(runScenario("secondary-after-hidden-main")).toEqual({
          mainVisible: false,
          secondaryFound: true,
          secondaryVisible: true,
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    30_000,
  )

  it.runIf(process.platform === "win32")(
    "verifies minimize/restore, document markers, Solo-drawn window tabs, and screens on Windows",
    () => {
      const nativeIndex = fileURLToPath(new URL("../../packages/native/index.js", import.meta.url))
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-state-"))
      const probePath = join(workDir, "probe.ts")
      writeFileSync(
        probePath,
        `
import { dlopen, FFIType, ptr } from "bun:ffi"
import { SoloRenderer, getScreens } from ${JSON.stringify(nativeIndex)}

const user32 = dlopen("user32.dll", {
  FindWindowW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.ptr },
  GetWindowTextW: { args: [FFIType.ptr, FFIType.ptr, FFIType.i32], returns: FFIType.i32 },
  IsIconic: { args: [FFIType.ptr], returns: FFIType.i32 },
  IsWindowVisible: { args: [FFIType.ptr], returns: FFIType.i32 },
})
const wide = (text: string) => Buffer.from(text + "\\0", "utf16le")
const find = (title: string) => Number(user32.symbols.FindWindowW(wide("Zed::Window"), wide(title)))
const isIconic = (hwnd: number) => user32.symbols.IsIconic(hwnd) !== 0
const isVisible = (hwnd: number) => user32.symbols.IsWindowVisible(hwnd) !== 0
const windowTitle = (hwnd: number): string => {
  const buf = Buffer.alloc(512)
  const len = Number(user32.symbols.GetWindowTextW(hwnd, ptr(buf), 256))
  return buf.subarray(0, len * 2).toString("utf16le")
}

async function waitUntil(check: () => boolean, timeoutMs = 5_000): Promise<boolean> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (check()) return true
    await new Promise((r) => setTimeout(r, 30))
  }
  return check()
}

const renderer = new SoloRenderer()
const mainTitle = \`SoloWin201Main_\${process.pid}\`
renderer.init({ title: mainTitle, width: 400, height: 300 })

try {
  // 1. Screens & the screen window option
  const screens = getScreens()
  const primary = screens.find((s: any) => s.primary)
  const screensValid =
    screens.length >= 1 &&
    primary != null &&
    typeof primary.id === "string" &&
    primary.id.length > 0 &&
    !primary.id.startsWith("x11-") &&
    primary.bounds.width > 0 &&
    primary.bounds.height > 0 &&
    primary.visibleBounds.width > 0 &&
    primary.visibleBounds.height > 0 &&
    primary.visibleBounds.width <= primary.bounds.width &&
    primary.visibleBounds.height <= primary.bounds.height

  renderer.applyBatch(JSON.stringify([
    ["createElement", 1, "div"],
    ["createElement", 2, "div"],
    ["createElement", 3, "div"],
    ["createElement", 4, "div"],
  ]))

  let unknownScreenRejected = false
  try {
    renderer.openWindow(4, {
      title: "BadScreen",
      width: 240,
      height: 180,
      screen: "00000000-0000-0000-0000-000000000000",
    })
  } catch (err) {
    unknownScreenRejected = String(err).includes("No connected screen")
  }

  // 2. Minimize/restore & document markers on a secondary window opened on primary.id
  const docTitle = \`SoloWin201Doc_\${process.pid}\`
  renderer.openWindow(1, {
    title: docTitle,
    width: 360,
    height: 260,
    screen: primary.id,
  })
  const docHwnd = find(docTitle)

  // Minimize and restore
  const iconicBefore = isIconic(docHwnd)
  renderer.minimizeWindow(1)
  const iconicAfterMinimize = await waitUntil(() => isIconic(docHwnd))
  renderer.showWindow(1)
  const restoredAfterShow = await waitUntil(() => !isIconic(docHwnd) && isVisible(docHwnd))

  // Document markers: edited '*' title prefix + readbacks + path validation
  const editedBefore = renderer.isWindowDocumentEdited(1)
  const pathBefore = renderer.getWindowDocumentPath(1)
  const titleBefore = windowTitle(docHwnd)

  renderer.setWindowDocumentEdited(true, 1)
  renderer.setWindowDocumentPath("C:\\\\solo-notes.txt", 1)
  renderer.flush()
  const editedAfterSet = renderer.isWindowDocumentEdited(1)
  const pathAfterSet = renderer.getWindowDocumentPath(1)
  await waitUntil(() => windowTitle(docHwnd) === \`*\${docTitle}\`)
  const titleAfterEdited = windowTitle(docHwnd)

  let relativePathRejected = false
  try {
    renderer.setWindowDocumentPath("relative.txt", 1)
  } catch (err) {
    relativePathRejected = String(err).includes("absolute")
  }

  renderer.setWindowDocumentEdited(false, 1)
  renderer.setWindowDocumentPath(null, 1)
  renderer.flush()
  const editedAfterClear = renderer.isWindowDocumentEdited(1)
  const pathAfterClear = renderer.getWindowDocumentPath(1)
  await waitUntil(() => windowTitle(docHwnd) === docTitle)
  const titleAfterClear = windowTitle(docHwnd)

  renderer.closeWindow(1)

  // 3. Window tabs: two windows with the same tabbingIdentifier join one native HWND
  //    and Solo paints the tab strip (renderer/tabs.rs).
  let mainTabbingRejected = false
  try {
    renderer.setWindowTabbingIdentifier("main-group")
  } catch (err) {
    mainTabbingRejected = String(err).includes("main window cannot host window tabs")
  }

  const tabOneTitle = \`SoloTabOne_\${process.pid}\`
  const tabTwoTitle = \`SoloTabTwo_\${process.pid}\`
  renderer.openWindow(2, {
    title: tabOneTitle,
    width: 420,
    height: 280,
    tabbingIdentifier: "docs-group",
  })
  const tabHostHwnd = find(tabOneTitle)

  renderer.openWindow(3, {
    title: tabTwoTitle,
    width: 420,
    height: 280,
    tabbingIdentifier: "docs-group",
  })
  renderer.flush()

  const idTabOne = renderer.getWindowTabbingIdentifier(2)
  const idTabTwo = renderer.getWindowTabbingIdentifier(3)
  const joinedSameHwnd = await waitUntil(() => windowTitle(tabHostHwnd) === tabTwoTitle)
  const noSeparateTabOneHwnd = find(tabOneTitle) === 0

  // Mark the active tab edited and verify both the native title and painted tab strip.
  renderer.setWindowDocumentEdited(true, 3)
  renderer.flush()
  const editedTabTitleMatches = await waitUntil(() => windowTitle(tabHostHwnd) === \`*\${tabTwoTitle}\`)

  let painted: string[] = []
  await waitUntil(() => {
    renderer.flush()
    painted = renderer.getPaintedText()
    return painted.includes(tabOneTitle) && painted.includes(\`*\${tabTwoTitle}\`)
  })
  const tabStripPainted =
    painted.includes(tabOneTitle) && painted.includes(\`*\${tabTwoTitle}\`)

  // Focusing an inactive tab switches the active tab and window title.
  renderer.showWindow(2)
  renderer.flush()
  const switchedToTabOne = await waitUntil(() => windowTitle(tabHostHwnd) === tabOneTitle)
  renderer.showWindow(3)
  renderer.flush()
  const switchedBackToTabTwo = await waitUntil(() => windowTitle(tabHostHwnd) === \`*\${tabTwoTitle}\`)

  // Closing tab 3 leaves tab 2 alive in the same host HWND.
  renderer.closeWindow(3)
  renderer.flush()
  const revertedToTabOne = await waitUntil(() => windowTitle(tabHostHwnd) === tabOneTitle)
  renderer.closeWindow(2)

  console.log(JSON.stringify({
    screensValid,
    unknownScreenRejected,
    docFound: docHwnd !== 0,
    iconicBefore,
    iconicAfterMinimize,
    restoredAfterShow,
    editedBefore,
    pathBefore,
    titleBeforeMatches: titleBefore === docTitle,
    editedAfterSet,
    pathAfterSet,
    titleAfterEditedMatches: titleAfterEdited === \`*\${docTitle}\`,
    relativePathRejected,
    editedAfterClear,
    pathAfterClear,
    titleAfterClearMatches: titleAfterClear === docTitle,
    mainTabbingRejected,
    tabHostFound: tabHostHwnd !== 0,
    idTabOne,
    idTabTwo,
    joinedSameHwnd,
    noSeparateTabOneHwnd,
    editedTabTitleMatches,
    tabStripPainted,
    switchedToTabOne,
    switchedBackToTabTwo,
    revertedToTabOne,
  }))
} finally {
  renderer.quitApplication()
  process.exit(0)
}
`,
      )
      try {
        const res = spawnSync("bun", [probePath], { encoding: "utf8", timeout: 25_000 })
        if (res.status !== 0) {
          throw new Error(`Windows window-state probe failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        expect(JSON.parse(line)).toEqual({
          screensValid: true,
          unknownScreenRejected: true,
          docFound: true,
          iconicBefore: false,
          iconicAfterMinimize: true,
          restoredAfterShow: true,
          editedBefore: false,
          pathBefore: null,
          titleBeforeMatches: true,
          editedAfterSet: true,
          pathAfterSet: "C:\\solo-notes.txt",
          titleAfterEditedMatches: true,
          relativePathRejected: true,
          editedAfterClear: false,
          pathAfterClear: null,
          titleAfterClearMatches: true,
          mainTabbingRejected: true,
          tabHostFound: true,
          idTabOne: "docs-group",
          idTabTwo: "docs-group",
          joinedSameHwnd: true,
          noSeparateTabOneHwnd: true,
          editedTabTitleMatches: true,
          tabStripPainted: true,
          switchedToTabOne: true,
          switchedBackToTabTwo: true,
          revertedToTabOne: true,
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    30_000,
  )

  it.runIf(process.platform === "win32")(
    "verifies file drop paths, innermost target routing, OLE registration, and fileDragOver hover/leave on Windows",
    () => {
      const nativeIndex = fileURLToPath(new URL("../../packages/native/index.js", import.meta.url))
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-207-"))
      const probePath = join(workDir, "probe.ts")
      writeFileSync(
        probePath,
        `
import { dlopen, FFIType } from "bun:ffi"
import { existsSync, readFileSync, rmSync } from "node:fs"
import { join } from "node:path"
import { inflateSync } from "node:zlib"
import { SoloRenderer } from ${JSON.stringify(nativeIndex)}

const user32 = dlopen("user32.dll", {
  FindWindowW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.ptr },
  GetPropW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.ptr },
})
const wide = (s: string) => Buffer.from(s + "\\0", "utf16le")

function readPngPixel(path: string, x: number, y: number): { width: number; height: number; rgb: [number, number, number] } {
  const buf = readFileSync(path)
  const width = buf.readUInt32BE(16)
  const height = buf.readUInt32BE(20)
  const colorType = buf[25]
  const bpp = colorType === 6 ? 4 : colorType === 2 ? 3 : 4
  const chunks: Buffer[] = []
  let offset = 8
  while (offset < buf.length) {
    const len = buf.readUInt32BE(offset)
    const type = buf.subarray(offset + 4, offset + 8).toString("ascii")
    if (type === "IDAT") chunks.push(buf.subarray(offset + 8, offset + 8 + len))
    offset += 12 + len
  }
  const raw = inflateSync(Buffer.concat(chunks))
  const stride = width * bpp
  const decoded = Buffer.alloc(height * stride)
  const paeth = (a: number, b: number, c: number) => {
    const p = a + b - c
    const pa = Math.abs(p - a)
    const pb = Math.abs(p - b)
    const pc = Math.abs(p - c)
    return pa <= pb && pa <= pc ? a : pb <= pc ? b : c
  }
  for (let row = 0; row < height; row++) {
    const filter = raw[row * (stride + 1)]
    for (let col = 0; col < stride; col++) {
      const val = raw[row * (stride + 1) + 1 + col]
      const a = col >= bpp ? decoded[row * stride + col - bpp] : 0
      const b = row > 0 ? decoded[(row - 1) * stride + col] : 0
      const c = row > 0 && col >= bpp ? decoded[(row - 1) * stride + col - bpp] : 0
      let out = val
      if (filter === 1) out = (val + a) & 0xff
      else if (filter === 2) out = (val + b) & 0xff
      else if (filter === 3) out = (val + ((a + b) >> 1)) & 0xff
      else if (filter === 4) out = (val + paeth(a, b, c)) & 0xff
      decoded[row * stride + col] = out
    }
  }
  const px = Math.max(0, Math.min(width - 1, Math.round(x)))
  const py = Math.max(0, Math.min(height - 1, Math.round(y)))
  const idx = py * stride + px * bpp
  return { width, height, rgb: [decoded[idx], decoded[idx + 1], decoded[idx + 2]] }
}

const workDir = ${JSON.stringify(workDir)}
const drops: Array<{ id: number; x?: number; y?: number; paths?: string[] }> = []

const renderer = new SoloRenderer((err, event) => {
  if (err || !event) return
  if (event.eventType === "fileDrop") {
    drops.push({ id: event.elementId, x: event.x, y: event.y, paths: event.paths })
  }
})

const title = \`SoloWin207_\${process.pid}\`
renderer.init({ title, width: 420, height: 320 })

try {
  const hwnd = Number(user32.symbols.FindWindowW(wide("Zed::Window"), wide(title)))
  const oleDropTargetRegistered =
    hwnd !== 0 && Number(user32.symbols.GetPropW(hwnd, wide("OleDropTargetInterface"))) !== 0

  renderer.applyBatch(JSON.stringify([
    ["createElement", 1, "div"],
    ["setStyle", 1, { width: "100%", height: "100%", backgroundColor: "#000000" }],
    ["createElement", 2, "div"],
    ["setStyle", 2, {
      width: 300,
      height: 200,
      backgroundColor: "#000040",
      fileDragOver: { backgroundColor: "#00aa00" },
    }],
    ["setEventListener", 2, "fileDrop", true],
    ["createElement", 3, "div"],
    ["setStyle", 3, {
      width: 120,
      height: 80,
      backgroundColor: "#000080",
      fileDragOver: { backgroundColor: "#ff0000" },
    }],
    ["setEventListener", 3, "fileDrop", true],
    ["appendChild", 2, 3],
    ["appendChild", 1, 2],
  ]))
  renderer.setRoot(1)
  renderer.flush()

  const winSize = renderer.getWindowSize()
  let shot = 0
  async function waitForRgb(
    lx: number,
    ly: number,
    predicate: (rgb: [number, number, number]) => boolean,
  ): Promise<boolean> {
    const deadline = Date.now() + 3_000
    while (Date.now() < deadline) {
      const pngPath = join(workDir, \`shot-\${shot++}.png\`)
      if (existsSync(pngPath)) rmSync(pngPath)
      renderer.flush()
      renderer.captureScreenshot(pngPath)
      const head = readPngPixel(pngPath, 0, 0)
      const px = lx * (head.width / winSize.width)
      const py = ly * (head.height / winSize.height)
      const { rgb } = readPngPixel(pngPath, px, py)
      rmSync(pngPath, { force: true })
      if (predicate(rgb)) return true
      await new Promise((r) => setTimeout(r, 40))
    }
    return false
  }

  async function waitForDrops(count: number): Promise<boolean> {
    const deadline = Date.now() + 3_000
    while (Date.now() < deadline && drops.length < count) {
      await new Promise((r) => setTimeout(r, 25))
    }
    return drops.length === count
  }

  const isInnerIdle = ([r, g, b]: [number, number, number]) => r < 30 && g < 30 && b > 100
  const isInnerHover = ([r, g, b]: [number, number, number]) => r > 200 && g < 30 && b < 30
  const isOuterIdle = ([r, g, b]: [number, number, number]) => r < 30 && g < 30 && b > 40 && b < 90
  const isOuterHover = ([r, g, b]: [number, number, number]) => r < 30 && g > 140 && b < 30

  const singleFile = ["C:\\\\Users\\\\demo\\\\notes.txt"]
  const multiFiles = [
    "C:\\\\Users\\\\demo\\\\My Report (2026).pdf",
    "C:\\\\Users\\\\demo\\\\Ünlü Klasör\\\\dosya 世界.md",
  ]

  const idleInnerOk = await waitForRgb(60, 40, isInnerIdle)

  // Hover inner -> fileDragOver highlights inner red.
  renderer.simulateFileDragOver(singleFile, 60, 40)
  const hoverInnerOk = await waitForRgb(60, 40, isInnerHover)

  // Move to outer -> inner unhighlights (leave) and outer highlights green (enter).
  renderer.simulateFileDragOver(singleFile, 200, 150)
  const leaveInnerOk = await waitForRgb(60, 40, isInnerIdle)
  const hoverOuterOk = await waitForRgb(200, 150, isOuterHover)

  // Move outside both targets -> outer unhighlights (leave).
  renderer.simulateFileDragOver(singleFile, 360, 260)
  const leaveOuterOk = await waitForRgb(200, 150, isOuterIdle)

  // Drop single file on inner -> innermost target receives it and highlight clears.
  renderer.simulateFileDrop(singleFile, 60, 40)
  const gotSingleDrop = await waitForDrops(1)
  const clearedAfterDropOk = await waitForRgb(60, 40, isInnerIdle)

  // Drop multiple files (with spaces & Unicode) on outer -> outer receives them in order.
  renderer.simulateFileDrop(multiFiles, 200, 150)
  const gotMultiDrop = await waitForDrops(2)

  // Drop outside any drop target -> ignored.
  renderer.simulateFileDrop(singleFile, 360, 260)
  await new Promise((r) => setTimeout(r, 150))

  console.log(JSON.stringify({
    oleDropTargetRegistered,
    idleInnerOk,
    hoverInnerOk,
    leaveInnerOk,
    hoverOuterOk,
    leaveOuterOk,
    gotSingleDrop,
    clearedAfterDropOk,
    gotMultiDrop,
    drops,
  }))
} finally {
  renderer.quitApplication()
  process.exit(0)
}
`,
      )

      try {
        const res = spawnSync("bun", [probePath], { encoding: "utf8", timeout: 25_000 })
        if (res.status !== 0) {
          throw new Error(`Windows file-drop probe failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        expect(JSON.parse(line)).toEqual({
          oleDropTargetRegistered: true,
          idleInnerOk: true,
          hoverInnerOk: true,
          leaveInnerOk: true,
          hoverOuterOk: true,
          leaveOuterOk: true,
          gotSingleDrop: true,
          clearedAfterDropOk: true,
          gotMultiDrop: true,
          drops: [
            {
              id: 3,
              x: 60,
              y: 40,
              paths: ["C:\\Users\\demo\\notes.txt"],
            },
            {
              id: 2,
              x: 200,
              y: 150,
              paths: [
                "C:\\Users\\demo\\My Report (2026).pdf",
                "C:\\Users\\demo\\Ünlü Klasör\\dosya 世界.md",
              ],
            },
          ],
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    30_000,
  )

  it.runIf(process.platform === "win32")(
    "verifies background menuBar window lifecycle, tray Open/Quit, and explicit quit on Windows",
    () => {
      const nativeIndex = fileURLToPath(new URL("../../packages/native/index.js", import.meta.url))
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-202-"))
      const iconPath = join(workDir, "tray.png")
      const probePath = join(workDir, "probe.ts")

      // Minimal valid 1x1 RGBA PNG for the Windows notification-area icon.
      const crcTable = (buf: Buffer): number => {
        let c = 0xffffffff
        for (let i = 0; i < buf.length; i++) {
          c ^= buf[i]
          for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1))
        }
        return (c ^ 0xffffffff) >>> 0
      }
      const pngChunk = (type: string, data: Buffer): Buffer => {
        const len = Buffer.alloc(4)
        len.writeUInt32BE(data.length, 0)
        const tag = Buffer.from(type, "ascii")
        const crc = Buffer.alloc(4)
        crc.writeUInt32BE(crcTable(Buffer.concat([tag, data])), 0)
        return Buffer.concat([len, tag, data, crc])
      }
      const ihdr = Buffer.alloc(13)
      ihdr.writeUInt32BE(1, 0)
      ihdr.writeUInt32BE(1, 4)
      ihdr[8] = 8
      ihdr[9] = 6
      writeFileSync(
        iconPath,
        Buffer.concat([
          Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
          pngChunk("IHDR", ihdr),
          pngChunk("IDAT", deflateSync(Buffer.from([0, 64, 160, 255, 255]))),
          pngChunk("IEND", Buffer.alloc(0)),
        ]),
      )

      writeFileSync(
        probePath,
        `
import { dlopen, FFIType, ptr } from "bun:ffi"
import { SoloRenderer } from ${JSON.stringify(nativeIndex)}

const user32 = dlopen("user32.dll", {
  FindWindowW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.ptr },
  IsWindowVisible: { args: [FFIType.ptr], returns: FFIType.i32 },
  IsWindow: { args: [FFIType.ptr], returns: FFIType.i32 },
  PostMessageW: { args: [FFIType.ptr, FFIType.u32, FFIType.u64, FFIType.i64], returns: FFIType.i32 },
  SendMessageW: { args: [FFIType.ptr, FFIType.u32, FFIType.u64, FFIType.i64], returns: FFIType.i64 },
  GetMenuItemCount: { args: [FFIType.ptr], returns: FFIType.i32 },
  GetMenuStringW: { args: [FFIType.ptr, FFIType.u32, FFIType.ptr, FFIType.i32, FFIType.u32], returns: FFIType.i32 },
})
const wide = (text: string) => Buffer.from(text + "\\0", "utf16le")
const findMain = (title: string) => Number(user32.symbols.FindWindowW(wide("Zed::Window"), wide(title)))
const findPopupMenu = () => Number(user32.symbols.FindWindowW(wide("#32768"), null))
const findTray = (pid: number) => {
  for (let i = 0; i < 4; i++) {
    const cls = \`SoloMenuBarMessageWindow_\${pid}_\${i}\`
    const h = Number(user32.symbols.FindWindowW(wide(cls), wide(cls)))
    if (h !== 0) return h
  }
  return 0
}
const isVisible = (hwnd: number) => user32.symbols.IsWindowVisible(hwnd) !== 0
const isWindow = (hwnd: number) => user32.symbols.IsWindow(hwnd) !== 0

const WM_CLOSE = 0x0010
const WM_KEYDOWN = 0x0100
const VK_DOWN = 0x28
const VK_RETURN = 0x0d
const WM_TRAY_CALLBACK = 0x8000 + 1
const WM_LBUTTONUP = 0x0202
const WM_RBUTTONUP = 0x0205
const MN_GETHMENU = 0x01e1
const MF_BYPOSITION = 0x0400

async function waitUntil(check: () => boolean, timeoutMs = 5_000): Promise<boolean> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (check()) return true
    await new Promise((r) => setTimeout(r, 25))
  }
  return check()
}

function readMenuLabels(menuHwnd: number): string[] {
  const hmenu = Number(user32.symbols.SendMessageW(menuHwnd, MN_GETHMENU, 0, 0))
  if (!hmenu) return []
  const count = user32.symbols.GetMenuItemCount(hmenu)
  const labels: string[] = []
  for (let i = 0; i < count; i++) {
    const buf = Buffer.alloc(256)
    const len = user32.symbols.GetMenuStringW(hmenu, i, ptr(buf), 128, MF_BYPOSITION)
    labels.push(buf.subarray(0, len * 2).toString("utf16le"))
  }
  return labels
}

async function selectTrayMenu(trayHwnd: number, downPresses: number, expectedTitle: string): Promise<string[]> {
  user32.symbols.PostMessageW(trayHwnd, WM_TRAY_CALLBACK, 0, WM_RBUTTONUP)
  let menuHwnd = 0
  let labels: string[] = []
  const opened = await waitUntil(() => {
    const h = findPopupMenu()
    if (h === 0 || !isVisible(h)) return false
    const current = readMenuLabels(h)
    if (!current.includes(\`Open \${expectedTitle}\`)) return false
    menuHwnd = h
    labels = current
    return true
  })
  if (!opened) throw new Error("Tray popup menu did not open")
  for (let i = 0; i < downPresses; i++) {
    user32.symbols.PostMessageW(menuHwnd, WM_KEYDOWN, VK_DOWN, 0)
    await new Promise((r) => setTimeout(r, 20))
  }
  user32.symbols.PostMessageW(menuHwnd, WM_KEYDOWN, VK_RETURN, 0)
  await waitUntil(() => !isVisible(menuHwnd))
  return labels
}

const scenario = process.argv[2]
const iconPath = process.argv[3]
const title = \`SoloWin202_\${scenario}_\${process.pid}\`
const events: Array<{ elementId: number; eventType: string; value?: string }> = []
let trayHwnd = 0
let summary: Record<string, unknown> = {}

const renderer = new SoloRenderer((err, event) => {
  if (err || !event) return
  events.push({ elementId: event.elementId, eventType: event.eventType, value: event.value })
  if (event.elementId === 0 && event.eventType === "applicationQuitRequested") {
    summary.trayDestroyedBeforeQuit = trayHwnd === 0 || !isWindow(trayHwnd)
    summary.exitedViaQuitEvent = true
    console.log(JSON.stringify(summary))
    process.exit(0)
  }
})

if (scenario === "ordinary-last-window-closes") {
  renderer.init({ title, width: 320, height: 240 })
  renderer.closeWindow()
  await new Promise((r) => setTimeout(r, 4_000))
  console.error("Ordinary app did not quit after closing its last window")
  process.exit(1)
}

if (scenario === "menubar-explicit-quit") {
  renderer.init({ title, width: 360, height: 260, menuBar: { iconPath, tooltip: "Solo 202" } })
  const hwnd = findMain(title)
  trayHwnd = findTray(process.pid)
  renderer.closeWindow()
  const closed = await waitUntil(() => !isWindow(hwnd))
  await new Promise((r) => setTimeout(r, 250))
  summary = {
    closed,
    trayAliveWhileClosed: trayHwnd !== 0 && isWindow(trayHwnd),
  }
  renderer.quitApplication()
  await new Promise((r) => setTimeout(r, 4_000))
  console.error("menuBar app did not quit after explicit quitApplication()")
  process.exit(1)
}

if (scenario === "menubar-lifecycle-and-tray") {
  renderer.init({ title, width: 380, height: 260, menuBar: { iconPath, tooltip: "Solo 202" } })
  renderer.applyBatch(JSON.stringify([
    ["createElement", 1, "div"],
    ["createElement", 2, "text"],
    ["setText", 2, "Initial State"],
    ["appendChild", 1, 2],
  ]))
  renderer.setRoot(1)

  const appearanceInitial = renderer.setSystemAppearanceSubscription("sub-1")
  let paintedInitial: string[] = []
  await waitUntil(() => {
    renderer.flush()
    paintedInitial = renderer.getPaintedText()
    return paintedInitial.includes("Initial State")
  })

  const hwnd1 = findMain(title)
  trayHwnd = findTray(process.pid)

  // 1. Close main window via native WM_CLOSE: process & tray must stay alive.
  user32.symbols.PostMessageW(hwnd1, WM_CLOSE, 0, 0)
  const closedByWmClose = await waitUntil(() => !isWindow(hwnd1))
  await new Promise((r) => setTimeout(r, 250))
  const trayAliveAfterClose = trayHwnd !== 0 && isWindow(trayHwnd)

  // 2. While closed: mutate retained tree, update appearance subscription, update tray menu,
  //    click tray icon (applicationReopen), and invoke a custom tray menu item.
  renderer.applyBatch(JSON.stringify([["setText", 2, "Updated While Closed"]]))
  const appearanceWhileClosed = renderer.setSystemAppearanceSubscription("sub-2")
  renderer.setMenuBar(JSON.stringify({
    tooltip: "Updated 202",
    items: [
      { type: "action", token: "ping", label: "Ping Now", enabled: true, checked: true },
      { type: "status", label: "Background" },
    ],
  }))

  user32.symbols.PostMessageW(trayHwnd, WM_TRAY_CALLBACK, 0, WM_LBUTTONUP)
  const gotReopenEvent = await waitUntil(() =>
    events.some((e) => e.elementId === 0 && e.eventType === "applicationReopen"),
  )

  const menuLabels = await selectTrayMenu(trayHwnd, 1, title)
  const gotCustomAction = await waitUntil(() =>
    events.some((e) => e.elementId === 0 && e.eventType === "menuBarAction" && e.value === "ping"),
  )

  // 3. Reopen via tray's built-in "Open <title>" item (3 VK_DOWN: Ping Now -> Background -> Open).
  await selectTrayMenu(trayHwnd, 3, title)
  const reopenedViaTray = await waitUntil(() => {
    const h = findMain(title)
    return h !== 0 && isVisible(h)
  })
  const hwnd2 = findMain(title)
  let paintedAfterTrayReopen: string[] = []
  await waitUntil(() => {
    renderer.flush()
    paintedAfterTrayReopen = renderer.getPaintedText()
    return paintedAfterTrayReopen.includes("Updated While Closed")
  })

  // 4. Close via closeWindow(), mutate again, reopen via showWindow(), and verify
  //    showWindow() while already open keeps the same window instead of creating another.
  renderer.closeWindow()
  const closedSecondTime = await waitUntil(() => !isWindow(hwnd2))
  renderer.applyBatch(JSON.stringify([["setText", 2, "Reopened Via showWindow"]]))
  renderer.showWindow()
  const reopenedViaShowWindow = await waitUntil(() => {
    const h = findMain(title)
    return h !== 0 && isVisible(h)
  })
  const hwnd3 = findMain(title)
  renderer.showWindow()
  const sameHwndWhenAlreadyOpen = findMain(title) === hwnd3
  let paintedAfterShowWindow: string[] = []
  await waitUntil(() => {
    renderer.flush()
    paintedAfterShowWindow = renderer.getPaintedText()
    return paintedAfterShowWindow.includes("Reopened Via showWindow")
  })

  // 5. Close again, guard quit, click tray Quit -> emits quitRequested and stays alive.
  renderer.closeWindow()
  await waitUntil(() => !isWindow(hwnd3))
  renderer.setQuitGuard(true)
  await selectTrayMenu(trayHwnd, 4, title)
  const gotQuitRequest = await waitUntil(() =>
    events.some((e) => e.elementId === 0 && e.eventType === "quitRequested"),
  )
  await new Promise((r) => setTimeout(r, 250))
  const stayedAliveWhenGuarded = isWindow(trayHwnd)

  summary = {
    paintedInitial: paintedInitial.includes("Initial State"),
    closedByWmClose,
    trayAliveAfterClose,
    appearanceMatchedWhileClosed: appearanceWhileClosed === appearanceInitial,
    gotReopenEvent,
    menuHasCustomAndBuiltins:
      menuLabels.includes("Ping Now") &&
      menuLabels.includes("Background") &&
      menuLabels.includes(\`Open \${title}\`) &&
      menuLabels.includes(\`Quit \${title}\`),
    gotCustomAction,
    reopenedViaTray,
    reopenedNewHwnd: hwnd2 !== 0 && hwnd2 !== hwnd1,
    paintedAfterTrayReopen: paintedAfterTrayReopen.includes("Updated While Closed"),
    closedSecondTime,
    reopenedViaShowWindow,
    sameHwndWhenAlreadyOpen,
    paintedAfterShowWindow: paintedAfterShowWindow.includes("Reopened Via showWindow"),
    gotQuitRequest,
    stayedAliveWhenGuarded,
  }

  // 6. Unguard quit and click tray Quit -> exits cleanly via applicationQuitRequested.
  renderer.setQuitGuard(false)
  await selectTrayMenu(trayHwnd, 4, title)
  await new Promise((r) => setTimeout(r, 4_000))
  console.error("Tray Quit did not terminate the menuBar app")
  process.exit(1)
}
`,
      )

      const runScenario = (scenario: string): Record<string, unknown> => {
        const res = spawnSync("bun", [probePath, scenario, iconPath], {
          encoding: "utf8",
          timeout: 25_000,
        })
        if (res.status !== 0) {
          throw new Error(`Scenario ${scenario} failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        return JSON.parse(line)
      }

      try {
        expect(runScenario("ordinary-last-window-closes")).toEqual({
          trayDestroyedBeforeQuit: true,
          exitedViaQuitEvent: true,
        })
        expect(runScenario("menubar-explicit-quit")).toEqual({
          closed: true,
          trayAliveWhileClosed: true,
          trayDestroyedBeforeQuit: true,
          exitedViaQuitEvent: true,
        })
        expect(runScenario("menubar-lifecycle-and-tray")).toEqual({
          paintedInitial: true,
          closedByWmClose: true,
          trayAliveAfterClose: true,
          appearanceMatchedWhileClosed: true,
          gotReopenEvent: true,
          menuHasCustomAndBuiltins: true,
          gotCustomAction: true,
          reopenedViaTray: true,
          reopenedNewHwnd: true,
          paintedAfterTrayReopen: true,
          closedSecondTime: true,
          reopenedViaShowWindow: true,
          sameHwndWhenAlreadyOpen: true,
          paintedAfterShowWindow: true,
          gotQuitRequest: true,
          stayedAliveWhenGuarded: true,
          trayDestroyedBeforeQuit: true,
          exitedViaQuitEvent: true,
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    45_000,
  )

  it.runIf(process.platform === "win32")(
    "hides and restores Windows application windows via hideApplication and rejects other-app calls",
    async () => {
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-hide-"))
      const probePath = join(workDir, "probe.mjs")
      const nativePath = fileURLToPath(
        new URL("../../packages/native/index.js", import.meta.url),
      )

      writeFileSync(
        probePath,
        `import { dlopen, FFIType } from "bun:ffi"
import { createRequire } from "node:module"

const require = createRequire(import.meta.url)
const native = require(${JSON.stringify(nativePath)})
const { SoloRenderer, hideApplication, hideOtherApplications, showAllApplications } = native

const user32 = dlopen("user32.dll", {
  FindWindowW: { args: [FFIType.ptr, FFIType.ptr], returns: FFIType.u64 },
  IsWindow: { args: [FFIType.u64], returns: FFIType.i32 },
  IsWindowVisible: { args: [FFIType.u64], returns: FFIType.i32 },
  IsZoomed: { args: [FFIType.u64], returns: FFIType.i32 },
  ShowWindow: { args: [FFIType.u64, FFIType.i32], returns: FFIType.i32 },
})

const SW_MAXIMIZE = 3
const toWide = (s) => Buffer.from(s + "\\0", "utf16le")
const findByTitle = (title) => Number(user32.symbols.FindWindowW(null, toWide(title)))
const isWindow = (hwnd) => hwnd !== 0 && user32.symbols.IsWindow(hwnd) !== 0
const isVisible = (hwnd) => hwnd !== 0 && user32.symbols.IsWindowVisible(hwnd) !== 0
const isZoomed = (hwnd) => hwnd !== 0 && user32.symbols.IsZoomed(hwnd) !== 0

const waitUntil = async (fn, ms = 5000) => {
  const deadline = Date.now() + ms
  while (Date.now() < deadline) {
    if (fn()) return true
    await new Promise((r) => setTimeout(r, 25))
  }
  return false
}

const suffix = String(process.pid)
const mainTitle = \`Solo Hide Main \${suffix}\`
const secTitle = \`Solo Hide Secondary \${suffix}\`

const renderer = new SoloRenderer()
renderer.init({ title: mainTitle, width: 320, height: 220 })

const mainHwnd = await (async () => {
  await waitUntil(() => {
    const h = findByTitle(mainTitle)
    return h !== 0 && isVisible(h)
  })
  return findByTitle(mainTitle)
})()

renderer.applyBatch(JSON.stringify([["createElement", 10, "div"]]))
renderer.openWindow(10, { title: secTitle, width: 260, height: 180 })
const secHwnd = await (async () => {
  await waitUntil(() => {
    const h = findByTitle(secTitle)
    return h !== 0 && isVisible(h)
  })
  return findByTitle(secTitle)
})()

const visibleBeforeHide = isVisible(mainHwnd) && isVisible(secHwnd)

user32.symbols.ShowWindow(secHwnd, SW_MAXIMIZE)
const maximizedBeforeHide = await waitUntil(() => isZoomed(secHwnd))

hideApplication()
const hiddenBoth = await waitUntil(() => !isVisible(mainHwnd) && !isVisible(secHwnd))
const stillExistWhileHidden = isWindow(mainHwnd) && isWindow(secHwnd)

let hideOthersError = ""
try {
  hideOtherApplications()
} catch (err) {
  hideOthersError = String(err?.message ?? err)
}

let showAllError = ""
try {
  showAllApplications()
} catch (err) {
  showAllError = String(err?.message ?? err)
}

renderer.showWindow()
const restoredBoth = await waitUntil(() => isVisible(mainHwnd) && isVisible(secHwnd))
const stillMaximizedAfterRestore = isZoomed(secHwnd)

console.log(JSON.stringify({
  visibleBeforeHide,
  maximizedBeforeHide,
  hiddenBoth,
  stillExistWhileHidden,
  hideOthersRejected: hideOthersError.includes("only on macOS"),
  showAllRejected: showAllError.includes("only on macOS"),
  restoredBoth,
  stillMaximizedAfterRestore,
}))
process.exit(0)
`,
      )

      try {
        const res = spawnSync("bun", [probePath], {
          encoding: "utf8",
          timeout: 25_000,
        })
        if (res.status !== 0) {
          throw new Error(`hideApplication probe failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        expect(JSON.parse(line)).toEqual({
          visibleBeforeHide: true,
          maximizedBeforeHide: true,
          hiddenBoth: true,
          stillExistWhileHidden: true,
          hideOthersRejected: true,
          showAllRejected: true,
          restoredBoth: true,
          stillMaximizedAfterRestore: true,
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    30_000,
  )

  it.runIf(process.platform === "win32")(
    "publishes Windows Jump List via setDockMenu and routes --solo-dock-action to the running instance",
    async () => {
      const workDir = mkdtempSync(join(tmpdir(), "solo-win-dock-"))
      const probePath = join(workDir, "probe.mjs")
      const nativePath = fileURLToPath(
        new URL("../../packages/native/index.js", import.meta.url),
      )

      writeFileSync(
        probePath,
        `import { spawnSync } from "node:child_process"
import { createRequire } from "node:module"

const require = createRequire(import.meta.url)
const native = require(${JSON.stringify(nativePath)})
const { SoloRenderer, setDockMenu } = native

const events = []
const renderer = new SoloRenderer((err, event) => {
  if (err || !event) return
  events.push(event)
})
renderer.init({
  title: \`Solo Dock Probe \${process.pid}\`,
  appId: \`dev.solo.dock-probe.\${process.pid}\`,
  width: 320,
  height: 220,
})

const waitUntil = async (fn, ms = 5000) => {
  const deadline = Date.now() + ms
  while (Date.now() < deadline) {
    if (fn()) return true
    await new Promise((r) => setTimeout(r, 25))
  }
  return false
}

setDockMenu(JSON.stringify([
  { type: "action", token: "ping", label: "Ping Running App", enabled: true, checked: false },
  { type: "separator" },
  { type: "action", token: "disabled", label: "Disabled Item", enabled: false, checked: false },
  { type: "status", label: "Status Label" },
]))

const enabledLaunch = spawnSync(process.execPath, [process.argv[1], "--solo-dock-action", "ping"], {
  encoding: "utf8",
  timeout: 10_000,
})
const gotPingAction = await waitUntil(() =>
  events.some((e) => e.elementId === 0 && e.eventType === "dockMenuAction" && e.value === "ping"),
)

const disabledLaunch = spawnSync(process.execPath, [process.argv[1], "--solo-dock-action", "disabled"], {
  encoding: "utf8",
  timeout: 10_000,
})
await new Promise((r) => setTimeout(r, 200))
const ignoredDisabledAction = !events.some(
  (e) => e.elementId === 0 && e.eventType === "dockMenuAction" && e.value === "disabled",
)

setDockMenu("[]")

console.log(JSON.stringify({
  enabledExitZero: enabledLaunch.status === 0,
  gotPingAction,
  disabledExitZero: disabledLaunch.status === 0,
  ignoredDisabledAction,
}))
process.exit(0)
`,
      )

      try {
        const res = spawnSync("bun", [probePath], {
          encoding: "utf8",
          timeout: 30_000,
        })
        if (res.status !== 0) {
          throw new Error(`setDockMenu probe failed (${res.status}): ${res.stderr}`)
        }
        const line = res.stdout.trim().split(/\r?\n/).at(-1) ?? ""
        expect(JSON.parse(line)).toEqual({
          enabledExitZero: true,
          gotPingAction: true,
          disabledExitZero: true,
          ignoredDisabledAction: true,
        })
      } finally {
        rmSync(workDir, { recursive: true, force: true })
      }
    },
    35_000,
  )

  /** Poll `getAllText` until some entry contains `needle`. */
  async function waitForText(app: App, needle: string): Promise<string[]> {
    const deadline = Date.now() + 10_000
    let latest: string[] = []
    while (Date.now() < deadline) {
      const { text } = await app.call("getAllText", {})
      latest = text
      if (text.some((entry) => entry.includes(needle))) return text
      await new Promise((resolve) => setTimeout(resolve, 100))
    }
    return latest
  }
})
