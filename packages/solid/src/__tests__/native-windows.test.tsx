/// openWindow() on the GPU-backed test renderer: offscreen secondary windows
/// that share the app's state, with input routed to the element's window.

import { createSignal } from "solid-js"
import { afterEach, beforeEach, describe, expect, it } from "vitest"
import { handleSoloEvent, registerEventHandler } from "../core/index.js"
import type { EventPayload, WindowPlacement } from "@solo/native"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { Text } from "../components.js"
import { getScreens } from "../screens.js"
import { getKeyboardLayout, getThermalState, shouldAutoHideScrollbars } from "@solo/native"
import { openWindow } from "../root.js"
import { flushMutations } from "../runtime.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

describeNative("openWindow on the test renderer", () => {
  let testRoot: SolidNativeTestRoot

  beforeEach(() => {
    testRoot = createSolidNativeTestRoot()
  })

  afterEach(() => {
    testRoot.unmount()
  })

  function mountApp() {
    const [count, setCount] = createSignal(0)
    const [lastKey, setLastKey] = createSignal("none")
    testRoot.render(() => (
      <div style={{ width: 200, height: 50 }} onClick={() => setCount((c) => c + 1)}>
        <Text>{`Main: ${count()}`}</Text>
      </div>
    ))
    const closed: string[] = []
    const inspector = openWindow(
      () => (
        <div
          style={{ width: 200, height: 50 }}
          tabIndex={0}
          onClick={() => setCount((c) => c + 10)}
          onKeyDown={(event: EventPayload) => setLastKey(event.key ?? "unknown")}
        >
          <Text>{`Inspector: ${count()} ${lastKey()}`}</Text>
        </div>
      ),
      { title: "Inspector", width: 320, height: 200, onClose: () => closed.push("inspector") }
    )
    const inspectorDiv = testRoot.findByType("div").find((div) => div.events.has("keyDown"))!
    return { inspector, inspectorDiv, closed }
  }

  it("reports each window's real content size", () => {
    const { inspector } = mountApp()
    expect(inspector.size()).toEqual({ width: 320, height: 200 })
    // The offscreen main window asks for 1280×800; AppKit may shrink it to
    // fit the screen (CI's display is 1024 wide) and below the menu bar.
    const main = testRoot.renderer.getWindowSize()
    expect(main.width).toBeGreaterThan(0)
    expect(main.width).toBeLessThanOrEqual(1280)
    expect(main.height).toBeGreaterThan(0)
    expect(main.height).toBeLessThanOrEqual(800)
    expect(() => testRoot.renderer.getWindowSize(999_999)).toThrow(/not open/)
  })

  it("resizes windows to the size getWindowSize reports", () => {
    const { inspector } = mountApp()
    inspector.resize({ width: 400, height: 260 })
    expect(inspector.size()).toEqual({ width: 400, height: 260 })
    testRoot.renderer.resizeWindow(500, 300)
    expect(testRoot.renderer.getWindowSize()).toEqual({ width: 500, height: 300 })
    expect(() => inspector.resize({ width: 0, height: 100 })).toThrow(/positive and finite/)
    expect(() => inspector.resize({ width: Number.NaN, height: 100 })).toThrow(/positive and finite/)
    // Layout follows the new size.
    expect(testRoot.getPaintedText()).toContain("Inspector: 0 none")
  })

  it("reports a window's placement after it resizes", () => {
    testRoot.render(() => <Text>main</Text>)
    const placements: WindowPlacement[] = []
    const window = openWindow(() => <Text>second</Text>, {
      width: 320,
      height: 200,
      onPlacementChange: (placement) => placements.push(placement),
    })
    expect(window.placement()).toMatchObject({
      width: 320,
      height: 200,
      maximized: false,
      fullscreen: false,
    })
    window.resize({ width: 400, height: 260 })
    for (const event of testRoot.renderer.drainEvents()) handleSoloEvent(event)
    expect(placements.at(-1)).toMatchObject({ width: 400, height: 260 })
    expect(placements.at(-1)).toEqual(window.placement())
    expect(() => openWindow(() => <Text>bad</Text>, { x: 10 })).toThrow(/given together/)
  })

  it("changes the background of an open window", () => {
    const { inspector } = mountApp()
    for (const background of ["blurred", "transparent", "opaque"] as const) inspector.setBackground(background)
    testRoot.renderer.setWindowBackground("transparent")
    expect(() => testRoot.renderer.setWindowBackground("frosted")).toThrow(/must be "opaque", "transparent" or "blurred"/)
    expect(inspector.isFullscreen()).toBe(false)
    expect(testRoot.renderer.isWindowFullscreen()).toBe(false)
  })

  it("sets and clears the tabbing identifier of open windows", () => {
    const { inspector } = mountApp()
    inspector.setTabbingIdentifier("documents")
    expect(testRoot.renderer.getWindowTabbingIdentifier(inspector.id)).toBe("documents")
    testRoot.renderer.setWindowTabbingIdentifier("documents")
    expect(testRoot.renderer.getWindowTabbingIdentifier()).toBe("documents")

    // Cleared, AppKit reports its own default identifier again.
    inspector.setTabbingIdentifier(undefined)
    expect(testRoot.renderer.getWindowTabbingIdentifier(inspector.id)).not.toBe("documents")
    expect(testRoot.renderer.getWindowTabbingIdentifier()).toBe("documents")
  })

  it("marks each window's document edited and shows its path", () => {
    const { inspector } = mountApp()
    const renderer = testRoot.renderer
    expect(renderer.isWindowDocumentEdited(inspector.id)).toBe(false)
    expect(renderer.getWindowDocumentPath(inspector.id)).toBeNull()

    const docPath = process.platform === "win32" ? "C:\\Users\\me\\notes.txt" : "/Users/me/notes.txt"
    inspector.setDocumentEdited(true)
    inspector.setDocumentPath(docPath)
    expect(renderer.isWindowDocumentEdited(inspector.id)).toBe(true)
    expect(renderer.getWindowDocumentPath(inspector.id)).toBe(docPath)
    // The main window keeps its own state.
    expect(renderer.isWindowDocumentEdited()).toBe(false)
    expect(renderer.getWindowDocumentPath()).toBeNull()

    expect(() => renderer.setWindowDocumentPath("notes.txt", inspector.id)).toThrow(/absolute/)
    inspector.setDocumentEdited(false)
    inspector.setDocumentPath(null)
    expect(renderer.isWindowDocumentEdited(inspector.id)).toBe(false)
    expect(renderer.getWindowDocumentPath(inspector.id)).toBeNull()
  })

  it("reads the application's thermal state, keyboard layout and scroll-bar preference", () => {
    testRoot.render(() => <Text>Main</Text>)
    if (process.platform === "darwin") {
      expect(["nominal", "fair", "serious", "critical"]).toContain(getThermalState())
    } else {
      // GPUI reports `Nominal` unconditionally on Linux, so the app says
      // there is no thermal feed instead of inventing a reading (#92).
      expect(() => getThermalState()).toThrow(/only on macOS/)
    }
    const layout = getKeyboardLayout()
    expect(layout.id).not.toBe("")
    expect(layout.name).not.toBe("")
    expect(typeof shouldAutoHideScrollbars()).toBe("boolean")
  })

  it("lists screens and opens a window only on a connected one", () => {
    testRoot.render(() => <Text>Main</Text>)
    const screens = getScreens()
    expect(screens.length).toBeGreaterThan(0)
    expect(screens.filter((screen) => screen.primary)).toHaveLength(1)
    for (const { id, bounds, visibleBounds } of screens) {
      expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/)
      expect(bounds).toMatchObject({ x: 0, y: 0 })
      expect(bounds.width).toBeGreaterThan(0)
      expect(bounds.height).toBeGreaterThan(0)
      expect(visibleBounds.width).toBeGreaterThan(0)
      expect(visibleBounds.x + visibleBounds.width).toBeLessThanOrEqual(bounds.width)
      expect(visibleBounds.y + visibleBounds.height).toBeLessThanOrEqual(bounds.height)
    }

    // Ids match without regard to case.
    const window = openWindow(() => <Text>On screen</Text>, {
      screen: screens[0].id.toUpperCase(),
      width: 300,
      height: 200,
    })
    expect(window.size()).toEqual({ width: 300, height: 200 })
    window.close()

    const missing = "00000000-0000-0000-0000-000000000000"
    expect(() => openWindow(() => <Text>Nowhere</Text>, { screen: missing })).toThrow(
      /No connected screen has id/,
    )
    expect(testRoot.getAllText()).toEqual(["Main"])
  })

  it("shares state with the main window and receives its own input", () => {
    const { inspectorDiv } = mountApp()
    expect(inspectorDiv).toBeDefined()
    expect(testRoot.getPaintedText()).toContain("Inspector: 0 none")

    // Same window-local point: the element picks the window.
    testRoot.renderer.nativeSimulateClick(10, 10, inspectorDiv.id)
    expect(testRoot.getAllText()).toEqual(["Main: 10"])
    testRoot.renderer.nativeSimulateClick(10, 10)
    expect(testRoot.getAllText()).toEqual(["Main: 11"])

    testRoot.renderer.nativeSimulateKeystrokes(inspectorDiv.id, "a")
    expect(testRoot.getPaintedText()).toContain("Inspector: 11 a")
    expect(testRoot.getElementBounds(inspectorDiv.id)?.[2]).toBe(200)
  })

  it("disposes the window tree when it closes", () => {
    const { inspector, inspectorDiv, closed } = mountApp()
    inspector.close()
    expect(inspector.closed).toBe(true)
    expect(closed).toEqual(["inspector"])
    expect(testRoot.getElement(inspectorDiv.id)).toBeUndefined()
    expect(testRoot.getPaintedText().some((text) => text.startsWith("Inspector"))).toBe(false)
    expect(() => testRoot.renderer.closeWindow(inspector.id)).toThrow(/is not open/)
  })

  it("reports a native close through windowClosed", () => {
    const { inspector, inspectorDiv, closed } = mountApp()
    testRoot.renderer.closeWindow(inspector.id)
    for (const event of testRoot.renderer.drainEvents()) handleSoloEvent(event)
    flushMutations()
    expect(inspector.closed).toBe(true)
    expect(closed).toEqual(["inspector"])
    expect(testRoot.getElement(inspectorDiv.id)).toBeUndefined()
  })

  it("keeps a guarded window open and reports its close request", () => {
    testRoot.render(() => <Text>Main</Text>)
    const requests: string[] = []
    const inspector = openWindow(() => <Text>Guarded</Text>, {
      width: 320,
      height: 200,
      onCloseRequest: () => void requests.push("inspector"),
    })

    // The close guard decides, as for the close button; native emits the request.
    inspector.requestClose()
    testRoot.getPaintedText()
    expect(requests).toEqual(["inspector"])
    expect(inspector.closed).toBe(false)
    expect(inspector.size()).toEqual({ width: 320, height: 200 })

    inspector.close()
    expect(inspector.closed).toBe(true)
  })

  it("closes an unguarded window on requestClose", () => {
    testRoot.render(() => <Text>Main</Text>)
    const inspector = openWindow(() => <Text>Plain</Text>)
    inspector.requestClose()
    for (const event of testRoot.renderer.drainEvents()) handleSoloEvent(event)
    expect(inspector.closed).toBe(true)
  })

  it("guards the main window, reporting on element 0", () => {
    testRoot.render(() => <Text>Main</Text>)
    const requests: number[] = []
    registerEventHandler(0, "windowCloseRequested", () => requests.push(0))
    testRoot.renderer.setWindowCloseGuard(true)
    testRoot.renderer.requestWindowClose()
    testRoot.getPaintedText()
    expect(requests).toEqual([0])
    expect(testRoot.getPaintedText()).toContain("Main")
    // Unguarded, the test renderer cannot close its main window.
    testRoot.renderer.setWindowCloseGuard(false)
    expect(() => testRoot.renderer.requestWindowClose()).toThrow()
  })

  it("closes its windows on remount and unmount", () => {
    const first = mountApp()
    const second = mountApp()
    expect(first.inspector.closed).toBe(true)
    testRoot.unmount()
    expect(second.inspector.closed).toBe(true)
    expect(() => openWindow(() => <Text>late</Text>)).toThrow(/Call render\(\) before openWindow/)
  })
})
