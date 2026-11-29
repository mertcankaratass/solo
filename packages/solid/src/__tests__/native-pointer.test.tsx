/// Pointer input on the GPU test renderer: an element gets clicks, hover and
/// focus over its filled children, only the innermost listener gets each
/// mouse event, and an element painted over another still blocks it.

import fs from "fs"
import { beforeEach, describe, expect, it, vi } from "vitest"
import { flushMutations } from "../runtime.js"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { View } from "../components.js"
import { isCI, readPng } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip
const SHOT_DIR = "/tmp/solo-pointer-shots"

let testRoot: SolidNativeTestRoot

function frame() {
  flushMutations()
  testRoot.renderer.flush()
}

function pixel(name: string, x: number, y: number) {
  fs.mkdirSync(SHOT_DIR, { recursive: true })
  const path = `${SHOT_DIR}/${name}.png`
  if (fs.existsSync(path)) fs.unlinkSync(path)
  testRoot.renderer.captureScreenshot(path)
  const png = readPng(path)
  const scale = png.width / testRoot.renderer.getWindowSize().width
  return png.rgb(x * scale, y * scale)
}

const FILL = { width: 60, height: 60, backgroundColor: "#ff0000" }

describeNative("pointer", () => {
  beforeEach(() => {
    testRoot = createSolidNativeTestRoot()
  })

  it("clicks an element over its filled child", () => {
    const onClick = vi.fn()
    const onMouseDown = vi.fn()
    testRoot.render(() => (
      <View style={{ width: 200, height: 200 }}>
        <View onClick={onClick} onMouseDown={onMouseDown} style={{ width: 100, height: 100, padding: 20 }}>
          <View style={FILL} />
        </View>
      </View>
    ))
    frame()
    testRoot.renderer.nativeSimulateClick(50, 50)
    frame()
    expect(onMouseDown).toHaveBeenCalledTimes(1)
    expect(onClick).toHaveBeenCalledTimes(1)
    expect(onClick.mock.calls[0][0]).toMatchObject({ x: 50, y: 50 })
  })

  it("hovers an element over its filled child", () => {
    const onMouseEnter = vi.fn()
    const onMouseLeave = vi.fn()
    testRoot.render(() => (
      <View style={{ width: 200, height: 200, backgroundColor: "#000000" }}>
        <View
          onMouseEnter={onMouseEnter}
          onMouseLeave={onMouseLeave}
          style={{ width: 100, height: 100, padding: 20, backgroundColor: "#000000", hover: { backgroundColor: "#0000ff" } }}
        >
          <View style={FILL} />
        </View>
      </View>
    ))
    frame()
    testRoot.renderer.nativeSimulateMouseMove(50, 50)
    frame()
    expect(onMouseEnter).toHaveBeenCalledTimes(1)
    const hovered = pixel("hover-over-child", 10, 10)
    if (!isCI) expect(hovered).toEqual([0, 0, 255])

    testRoot.renderer.nativeSimulateMouseMove(150, 150)
    frame()
    expect(onMouseLeave).toHaveBeenCalledTimes(1)
    const left = pixel("hover-left", 10, 10)
    if (!isCI) expect(left).toEqual([0, 0, 0])
  })

  it("focuses a focusable element clicked on its filled child", () => {
    const onKeyDown = vi.fn()
    testRoot.render(() => (
      <View style={{ width: 200, height: 200 }}>
        <View tabIndex={0} onKeyDown={onKeyDown} style={{ width: 100, height: 100, padding: 20 }}>
          <View style={FILL} />
        </View>
      </View>
    ))
    frame()
    // Keys go to the focused element: none yet.
    testRoot.simulateKeystrokes("a")
    expect(onKeyDown).not.toHaveBeenCalled()

    testRoot.renderer.nativeSimulateClick(50, 50)
    frame()
    testRoot.simulateKeystrokes("a")
    expect(onKeyDown).toHaveBeenCalledTimes(1)
  })

  it("gives each mouse event only to the innermost listener", () => {
    const outer = vi.fn()
    const inner = vi.fn()
    const outerDown = vi.fn()
    testRoot.render(() => (
      <View onClick={outer} onMouseDown={outerDown} style={{ width: 100, height: 100, padding: 20 }}>
        <View onClick={inner} style={{ width: 60, height: 60 }} />
      </View>
    ))
    frame()
    testRoot.renderer.nativeSimulateClick(50, 50)
    frame()
    expect(inner).toHaveBeenCalledTimes(1)
    expect(outer).not.toHaveBeenCalled()
    // A different event type still reaches the outer element.
    expect(outerDown).toHaveBeenCalledTimes(1)

    testRoot.renderer.nativeSimulateClick(10, 10)
    frame()
    expect(outer).toHaveBeenCalledTimes(1)
    expect(inner).toHaveBeenCalledTimes(1)
  })

  it("lets a filled element painted over another block it", () => {
    const under = vi.fn()
    const underEnter = vi.fn()
    testRoot.render(() => (
      <View style={{ width: 200, height: 200, position: "relative" }}>
        <View onClick={under} onMouseEnter={underEnter} style={{ width: 100, height: 100 }} />
        <View style={{ position: "absolute", left: 0, top: 0, ...FILL }} />
      </View>
    ))
    frame()
    testRoot.renderer.nativeSimulateMouseMove(30, 30)
    testRoot.renderer.nativeSimulateClick(30, 30)
    frame()
    expect(under).not.toHaveBeenCalled()
    expect(underEnter).not.toHaveBeenCalled()

    testRoot.renderer.nativeSimulateClick(80, 80)
    frame()
    expect(under).toHaveBeenCalledTimes(1)
  })
})
