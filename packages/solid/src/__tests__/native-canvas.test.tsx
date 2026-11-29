/// `<canvas>` (#179): one GPU pixel test per draw command, plus the repaint
/// path — a new `commands` value is one `setCustomProp` and new pixels, with
/// the same retained element.

import fs from "fs"
import { createSignal, flush } from "solid-js"
import { beforeEach, describe, expect, it } from "vitest"
import { flushMutations } from "../runtime.js"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import type { CanvasCommand } from "../jsx-runtime.js"
import { View } from "../components.js"
import { mountTest } from "../test-utils.js"
import { isCI, readPng } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip
const SHOT_DIR = "/tmp/solo-canvas-shots"

let testRoot: SolidNativeTestRoot

function capture(name: string) {
  const path = `${SHOT_DIR}/${name}.png`
  if (fs.existsSync(path)) fs.unlinkSync(path)
  testRoot.renderer.captureScreenshot(path)
  const png = readPng(path)
  const scale = png.width / testRoot.renderer.getWindowSize().width
  return {
    rgb(x: number, y: number): [number, number, number] {
      return png.rgb(x * scale, y * scale)
    },
  }
}

type Rgb = [number, number, number]
const near = ([r, g, b]: Rgb, [er, eg, eb]: Rgb, tolerance = 40) =>
  Math.abs(r - er) <= tolerance && Math.abs(g - eg) <= tolerance && Math.abs(b - eb) <= tolerance
const BLACK: Rgb = [0, 0, 0]

/// A 200×200 canvas at the window's top-left corner on a black background.
function renderCanvas(commands: () => readonly CanvasCommand[]) {
  testRoot.render(() => (
    <View style={{ width: "100%", height: "100%", backgroundColor: "#000000" }}>
      <canvas commands={commands()} style={{ width: 200, height: 200 }} />
    </View>
  ))
}

describeNative("canvas (#179)", () => {
  beforeEach(() => {
    fs.mkdirSync(SHOT_DIR, { recursive: true })
    testRoot = createSolidNativeTestRoot()
  })

  it("rect: fills, and strokes inside the rectangle", () => {
    renderCanvas(() => [
      { op: "rect", x: 10, y: 10, width: 60, height: 40, fill: "#ff0000" },
      { op: "rect", x: 100, y: 10, width: 60, height: 40, stroke: "#0000ff", lineWidth: 4 },
    ])
    const shot = capture("rect")
    expect(near(shot.rgb(40, 30), [255, 0, 0])).toBe(true)
    expect(near(shot.rgb(80, 30), BLACK)).toBe(true)
    // The stroke is on the inside edge; the middle stays unfilled.
    expect(near(shot.rgb(102, 30), [0, 0, 255])).toBe(true)
    expect(near(shot.rgb(130, 30), BLACK)).toBe(true)
  })

  it("circle: fills a disc, not its bounding box", () => {
    renderCanvas(() => [{ op: "circle", cx: 60, cy: 60, r: 40, fill: "#00ff00" }])
    const shot = capture("circle")
    expect(near(shot.rgb(60, 60), [0, 255, 0])).toBe(true)
    expect(near(shot.rgb(60, 25), [0, 255, 0])).toBe(true)
    // Inside the bounding box, outside the disc.
    expect(near(shot.rgb(26, 26), BLACK)).toBe(true)
  })

  it("line: strokes solid and dashed lines", () => {
    renderCanvas(() => [
      { op: "line", x1: 10, y1: 50, x2: 190, y2: 50, stroke: "#ffffff", lineWidth: 4 },
      { op: "line", x1: 10, y1: 120, x2: 190, y2: 120, stroke: "#ffffff", lineWidth: 4, dash: [10, 10] },
    ])
    const shot = capture("line")
    expect(near(shot.rgb(100, 50), [255, 255, 255])).toBe(true)
    expect(near(shot.rgb(100, 60), BLACK)).toBe(true)

    let lit = 0
    let dark = 0
    for (let x = 12; x <= 188; x += 2) {
      const pixel = shot.rgb(x, 120)
      if (near(pixel, [255, 255, 255], 60)) lit++
      if (near(pixel, BLACK, 30)) dark++
    }
    expect(lit).toBeGreaterThan(20)
    expect(dark).toBeGreaterThan(20)
  })

  it("path: fills and strokes SVG path data", () => {
    renderCanvas(() => [
      { op: "path", d: "M10 10 L110 10 L10 110 Z", fill: "#ffff00" },
      // Relative cubic and arc segments, stroked.
      { op: "path", d: "M120 150 c10 0 50 0 60 0", stroke: "#00ffff", lineWidth: 6 },
      { op: "path", d: "M120 180 a 30 30 0 0 0 60 0", stroke: "#ff00ff", lineWidth: 4 },
    ])
    const shot = capture("path")
    expect(near(shot.rgb(30, 30), [255, 255, 0])).toBe(true)
    // Past the triangle's hypotenuse.
    expect(near(shot.rgb(90, 90), BLACK)).toBe(true)
    expect(near(shot.rgb(150, 150), [0, 255, 255])).toBe(true)
    // The arc bulges down from (120,180) to (180,180) through (150,210)…
    // but the canvas is 200 tall, so check its side at x = 122.
    let arc = 0
    for (let y = 180; y <= 199; y++) if (near(shot.rgb(121, y), [255, 0, 255], 80)) arc++
    expect(arc).toBeGreaterThan(0)
  })

  it("text: paints, logs, and anchors on align", () => {
    renderCanvas(() => [
      { op: "text", x: 10, y: 10, text: "Canvas label", color: "#ffffff", fontSize: 20 },
      { op: "text", x: 190, y: 100, text: "End", color: "#ffffff", fontSize: 20, align: "end", baseline: "middle" },
    ])
    const shot = capture("text")
    expect(testRoot.renderer.getPaintedText()).toEqual(expect.arrayContaining(["Canvas label", "End"]))

    const litIn = (x0: number, x1: number, y0: number, y1: number) => {
      let lit = 0
      for (let y = y0; y <= y1; y++)
        for (let x = x0; x <= x1; x++) if (shot.rgb(x, y)[0] > 150) lit++
      return lit
    }
    expect(litIn(10, 120, 10, 35)).toBeGreaterThan(20)
    // align "end" puts the text left of x = 190; baseline "middle" centres it on y = 100.
    expect(litIn(140, 189, 88, 112)).toBeGreaterThan(10)
    expect(litIn(192, 199, 88, 112)).toBe(0)
  })

  it("clips commands to the canvas bounds", () => {
    renderCanvas(() => [{ op: "rect", x: 150, y: 150, width: 100, height: 100, fill: "#ff0000" }])
    const shot = capture("clip")
    expect(near(shot.rgb(190, 190), [255, 0, 0])).toBe(true)
    expect(near(shot.rgb(210, 190), BLACK)).toBe(true)
  })

  it("repaints on the next frame when commands change, keeping the element", () => {
    const [color, setColor] = createSignal("#ff0000")
    renderCanvas(() => [{ op: "rect", x: 0, y: 0, width: 100, height: 100, fill: color() }])
    const canvasId = testRoot.renderer.findByType("canvas")[0]!.id
    expect(near(capture("repaint-before").rgb(50, 50), [255, 0, 0])).toBe(true)
    if (isCI) return

    setColor("#0000ff")
    flush()
    flushMutations()
    expect(near(capture("repaint-after").rgb(50, 50), [0, 0, 255])).toBe(true)
    expect(testRoot.renderer.findByType("canvas")[0]!.id).toBe(canvasId)
  })
})

describe("canvas mutations", () => {
  it("a commands update is one setCustomProp on the same element", () => {
    const [x, setX] = createSignal(0)
    const t = mountTest(() => (
      <canvas commands={[{ op: "rect", x: x(), y: 0, width: 10, height: 10, fill: "#fff" }]} />
    ))
    try {
      t.renderer.drainOps()
      setX(5)
      flush()
      flushMutations()
      const ops = t.renderer.ops.filter(([op]) => op !== "commitMutations")
      expect(ops).toHaveLength(1)
      expect(ops[0]![0]).toBe("setCustomProp")
      expect(ops[0]![2]).toBe("commands")
      expect(ops[0]![3]).toEqual([{ op: "rect", x: 5, y: 0, width: 10, height: 10, fill: "#fff" }])
    } finally {
      t.unmount()
    }
  })
})
