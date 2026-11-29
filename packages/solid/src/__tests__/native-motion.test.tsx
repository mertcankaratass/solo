/// Motion (#184) on the GPU test renderer with a paused clock: a colour
/// midpoint frame, translate offsets, and `exit` keeping a removed row on
/// screen for its transition before the native tree destroys it.

import fs from "fs"
import { createSignal, For } from "solid-js"
import { beforeEach, describe, expect, it, vi } from "vitest"
import { flushMutations } from "../runtime.js"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { View } from "../components.js"
import type { MotionProps } from "../index.js"
import { isCI, readPng } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip
const SHOT_DIR = "/tmp/solo-motion-shots"

let testRoot: SolidNativeTestRoot

/// Commit pending Solid work and draw a frame at the paused clock.
function frame() {
  flushMutations()
  testRoot.renderer.flush()
}

function advance(ms: number) {
  testRoot.renderer.clockFastForward(ms)
  frame()
}

function capture(name: string) {
  fs.mkdirSync(SHOT_DIR, { recursive: true })
  const path = `${SHOT_DIR}/${name}.png`
  if (fs.existsSync(path)) fs.unlinkSync(path)
  testRoot.renderer.captureScreenshot(path)
  const png = readPng(path)
  const scale = png.width / testRoot.renderer.getWindowSize().width
  return (x: number, y: number) => png.rgb(x * scale, y * scale)
}

type Node = { id: number; testId?: string; bounds?: { x: number; y: number; width: number; height: number }; children?: Node[] }

/// Every element in the native tree whose testId starts with `prefix`, in
/// tree order.
function nodes(prefix: string): Node[] {
  const found: Node[] = []
  const walk = (node: Node | null) => {
    if (!node) return
    if (node.testId?.startsWith(prefix)) found.push(node)
    node.children?.forEach(walk)
  }
  walk(JSON.parse(testRoot.renderer.getAutomationTree()))
  return found
}

const testIds = (prefix: string) => nodes(prefix).map((node) => node.testId)

describeNative("motion (#184)", () => {
  beforeEach(() => {
    testRoot = createSolidNativeTestRoot()
    testRoot.renderer.clockPause()
  })

  it("draws the OKLab midpoint of a colour transition", () => {
    testRoot.render(() => (
      <View style={{ width: "100%", height: "100%", backgroundColor: "#000000" }}>
        <View
          style={{ width: 100, height: 100 }}
          motion={{
            initial: { backgroundColor: "#000000" },
            animate: { backgroundColor: "#ffffff" },
            transition: { duration: 1, ease: "linear" },
          }}
        />
      </View>
    ))
    frame()
    advance(500)
    const middle = capture("colour-middle")(50, 50)
    advance(500)
    const end = capture("colour-end")(50, 50)
    if (isCI) return

    // OKLab lightness 0.5 is about 99 in sRGB; an sRGB mix would be 128.
    for (const channel of middle) expect(Math.abs(channel - 99)).toBeLessThanOrEqual(3)
    expect(end).toEqual([255, 255, 255])
  })

  it("translates an element without moving its siblings", () => {
    testRoot.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: "100%", height: "100%" }}>
        <View
          testId="moved"
          style={{ width: 50, height: 40 }}
          motion={{
            initial: { translateX: 0, translateY: 0 },
            animate: { translateX: 30, translateY: 20 },
            transition: { duration: 1, ease: "linear" },
          }}
        />
        <View testId="sibling" style={{ width: 50, height: 40 }} />
      </View>
    ))
    frame()
    const sibling = nodes("sibling")[0].bounds
    expect(nodes("moved")[0].bounds).toMatchObject({ x: 0, y: 0 })

    advance(500)
    expect(nodes("moved")[0].bounds).toMatchObject({ x: 15, y: 10 })
    advance(500)
    expect(nodes("moved")[0].bounds).toMatchObject({ x: 30, y: 20, width: 50, height: 40 })
    expect(nodes("sibling")[0].bounds).toEqual(sibling)
  })

  describe("exit", () => {
    const motion: MotionProps = {
      animate: { opacity: 1 },
      exit: { opacity: 0 },
      transition: { duration: 1, ease: "linear" },
    }

    function renderList(initial: string[], onClick?: () => void) {
      const [items, setItems] = createSignal(initial)
      testRoot.render(() => (
        <View
          onClick={onClick}
          style={{ display: "flex", flexDirection: "column", width: "100%", height: "100%", backgroundColor: "#000000" }}
        >
          <For each={items()}>
            {(item) => (
              <View testId={`row-${item}`} motion={motion} style={{ height: 40, backgroundColor: "#ff0000" }} />
            )}
          </For>
        </View>
      ))
      frame()
      return setItems
    }

    it("keeps a removed row painted for its transition, then destroys it", () => {
      const containerClick = vi.fn()
      const setItems = renderList(["a", "b", "c"], containerClick)
      const removed = nodes("row-b")[0].id

      setItems(["a", "c"])
      frame()
      // Still in place between its old siblings, fading.
      expect(testIds("row-")).toEqual(["row-a", "row-b", "row-c"])
      advance(500)
      const red = capture("exit-middle")(100, 60)[0]
      if (!isCI) expect(red).toBeGreaterThan(40)
      if (!isCI) expect(red).toBeLessThan(215)
      // The fading row takes no pointer input: a click on it reaches the
      // container behind it.
      testRoot.renderer.nativeSimulateClick(100, 60)
      expect(containerClick).toHaveBeenCalledTimes(1)

      advance(500)
      frame()
      expect(testIds("row-")).toEqual(["row-a", "row-c"])
      expect(nodes("").some((node) => node.id === removed)).toBe(false)
      expect(nodes("row-c")[0].bounds).toMatchObject({ y: 40 })
    })

    it("does not leak a row moved by key, during or after another row's exit", () => {
      const setItems = renderList(["a", "b", "c"])
      const ids = () => nodes("row-").map((node) => node.id)
      const [a, , c] = ids()

      // b exits while c and a swap: a keyed move re-inserts the same
      // elements, which must not start their own exits.
      setItems(["c", "a"])
      frame()
      expect(testIds("row-").filter((id) => id !== "row-b")).toEqual(["row-c", "row-a"])
      expect(testIds("row-")).toHaveLength(3)

      // A row added back with b's key is a new element beside the ghost.
      setItems(["c", "a", "b"])
      frame()
      expect(testIds("row-")).toHaveLength(4)

      advance(1000)
      frame()
      expect(testIds("row-")).toEqual(["row-c", "row-a", "row-b"])
      const after = ids()
      expect(after.slice(0, 2)).toEqual([c, a])
      expect(new Set(after).size).toBe(3)
    })
  })
})
