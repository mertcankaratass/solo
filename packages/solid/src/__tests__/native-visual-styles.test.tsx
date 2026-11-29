/// Visual styles (boxShadow, linear-gradient, dashed borders, text decoration,
/// font style, focus / focusVisible) on the GPU test renderer.

import fs from "fs"
import { createSignal, flush } from "solid-js"
import { beforeEach, describe, expect, it } from "vitest"
import { flushMutations } from "../runtime.js"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { Text, View } from "../components.js"
import { isCI, readPng } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip
const SHOT_DIR = "/tmp/solo-visual-style-shots"

let testRoot: SolidNativeTestRoot

function capture(name: string) {
  const path = `${SHOT_DIR}/${name}.png`
  if (fs.existsSync(path)) fs.unlinkSync(path)
  testRoot.renderer.captureScreenshot(path)
  const png = readPng(path)
  const scale = png.width / testRoot.renderer.getWindowSize().width
  return {
    png,
    rgb(x: number, y: number): [number, number, number] {
      return png.rgb(x * scale, y * scale)
    },
  }
}

describeNative("visual styles (#178)", () => {
  beforeEach(() => {
    fs.mkdirSync(SHOT_DIR, { recursive: true })
    testRoot = createSolidNativeTestRoot()
  })

  it("paints boxShadow outside the element and clears it when removed", () => {
    const [withShadow, setWithShadow] = createSignal(true)
    testRoot.render(() => (
      <View style={{ width: "100%", height: "100%", backgroundColor: "#ffffff" }}>
        <View
          style={{
            marginLeft: 60,
            marginTop: 60,
            width: 80,
            height: 80,
            backgroundColor: "#ffffff",
            boxShadow: withShadow()
              ? [{ offsetX: 10, offsetY: 10, blur: 0, spread: 0, color: "#ff0000" }]
              : "none",
          }}
        />
      </View>
    ))

    const first = capture("shadow-on")
    // (145, 100) is 5px right of the box (60..140), inside the 10px red shadow.
    const [r, g, b] = first.rgb(145, 100)
    expect(r).toBeGreaterThan(200)
    expect(g).toBeLessThan(60)
    expect(b).toBeLessThan(60)

    if (isCI) return
    setWithShadow(false)
    flush()
    flushMutations()
    const second = capture("shadow-off")
    const [r2, g2, b2] = second.rgb(145, 100)
    expect(r2).toBeGreaterThan(230)
    expect(g2).toBeGreaterThan(230)
    expect(b2).toBeGreaterThan(230)
  })

  it("paints linear-gradient backgrounds across stops", () => {
    testRoot.render(() => (
      <View
        style={{
          width: 200,
          height: 80,
          background: "linear-gradient(90deg, #ff0000, #0000ff)",
        }}
      />
    ))

    const shot = capture("linear-gradient")
    const left = shot.rgb(10, 40)
    const right = shot.rgb(190, 40)
    // Left edge is predominantly red; right edge is predominantly blue.
    expect(left[0]).toBeGreaterThan(180)
    expect(left[2]).toBeLessThan(80)
    expect(right[2]).toBeGreaterThan(180)
    expect(right[0]).toBeLessThan(80)
  })

  it("paints dashed borders with alternating gaps along the edge", () => {
    testRoot.render(() => (
      <View style={{ width: "100%", height: "100%", backgroundColor: "#000000" }}>
        <View
          style={{
            marginLeft: 20,
            marginTop: 20,
            width: 160,
            height: 80,
            backgroundColor: "#000000",
            borderWidth: 4,
            borderColor: "#ffffff",
            borderStyle: "dashed",
          }}
        />
      </View>
    ))

    const shot = capture("dashed-border")
    // Scan along the top border (y = 22, x = 24..176): a dashed border has both
    // lit (white) pixels and unlit (black) gap pixels.
    let lit = 0
    let dark = 0
    for (let x = 24; x <= 176; x += 2) {
      const [r, g, b] = shot.rgb(x, 22)
      if (r > 180 && g > 180 && b > 180) lit++
      if (r < 40 && g < 40 && b < 40) dark++
    }
    expect(lit).toBeGreaterThan(5)
    expect(dark).toBeGreaterThan(5)
  })

  it("paints underline textDecoration and italic fontStyle", () => {
    const [decorated, setDecorated] = createSignal(true)
    testRoot.render(() => (
      <View style={{ width: "100%", height: "100%", backgroundColor: "#000000", padding: 20 }}>
        <Text
          style={{
            color: "#ffffff",
            fontSize: 24,
            textDecoration: decorated() ? "underline" : "none",
            fontStyle: decorated() ? "italic" : "normal",
          }}
        >
          Hello world
        </Text>
      </View>
    ))

    const withDeco = capture("text-underline-on")
    if (isCI) return
    setDecorated(false)
    flush()
    flushMutations()
    const withoutDeco = capture("text-underline-off")

    // The decorated and undecorated renders must differ in painted pixels.
    let diff = 0
    for (let y = 18; y <= 55; y += 2) {
      for (let x = 20; x <= 150; x += 2) {
        const a = withDeco.rgb(x, y)
        const b = withoutDeco.rgb(x, y)
        if (Math.abs(a[0] - b[0]) > 20) diff++
      }
    }
    expect(diff).toBeGreaterThan(10)
  })

  it("applies focus pseudo-style only while the element has focus", () => {
    testRoot.render(() => (
      <View style={{ width: "100%", height: "100%", backgroundColor: "#000000" }}>
        <div
          tabIndex={0}
          style={{
            width: 100,
            height: 40,
            backgroundColor: "#000000",
            focus: { backgroundColor: "#00ff00" },
          }}
        />
        <div tabIndex={1} style={{ width: 100, height: 40, backgroundColor: "#000000" }} />
      </View>
    ))
    // The native tree carries tabIndex as a custom prop; testId is not.
    const byTabIndex = (index: number) =>
      testRoot.renderer.findByType("div").find((el) => el.customProps?.tabIndex === index)!

    const isFocusedGreen = (name: string) => {
      const [r, g, b] = capture(name).rgb(50, 20)
      return g > 200 && r < 60 && b < 60
    }

    expect(isFocusedGreen("focus-idle")).toBe(false)
    if (isCI) return

    testRoot.renderer.focusElement(byTabIndex(0).id)
    testRoot.renderer.flush()
    expect(isFocusedGreen("focus-active")).toBe(true)

    // Clicking empty space does not blur in GPUI, so move focus instead.
    testRoot.renderer.focusElement(byTabIndex(1).id)
    testRoot.renderer.flush()
    expect(isFocusedGreen("focus-moved")).toBe(false)
  })
})
