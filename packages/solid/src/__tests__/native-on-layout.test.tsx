/// onLayout on the GPU test renderer: one event on mount, one when bounds
/// change (e.g. window resize), none for unchanged frames, none after unmount.

import { describe, expect, it } from "vitest"
import { createSignal } from "solid-js"
import type { EventPayload } from "@solo/native"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import { Text, View } from "../components.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

interface LayoutRect {
  x: number
  y: number
  width: number
  height: number
}

function layoutRect(event: EventPayload): LayoutRect {
  return {
    x: event.x!,
    y: event.y!,
    width: event.width!,
    height: event.height!,
  }
}

describeNative("onLayout", () => {
  it("reports once on mount, once after resize, never on unchanged frames, and stops on unmount", () => {
    const t = createSolidNativeTestRoot()
    const events: LayoutRect[] = []
    const [visible, setVisible] = createSignal(true)
    const [label, setLabel] = createSignal("hello")

    t.render(() => (
      <View style={{ width: "100%", height: "100%" }}>
        {visible() && (
          <View
            onLayout={(event) => events.push(layoutRect(event))}
            style={{ width: "50%", height: 80, marginLeft: 20, marginTop: 10 }}
          >
            <Text>{label()}</Text>
          </View>
        )}
      </View>
    ))

    const { width: initialWidth } = t.renderer.getWindowSize()
    expect(events).toEqual([
      { x: 20, y: 10, width: initialWidth * 0.5, height: 80 },
    ])
    events.length = 0

    // Unchanged frames emit nothing.
    t.renderer.flush()
    t.renderer.flush()
    setLabel("still same box")
    t.renderer.getPaintedText()
    expect(events).toEqual([])

    // Window resize changes the 50%-wide element: exactly one event.
    const nextWidth = initialWidth + 200
    t.renderer.resizeWindow(nextWidth, 500)
    t.renderer.getPaintedText()
    expect(events).toEqual([
      { x: 20, y: 10, width: nextWidth * 0.5, height: 80 },
    ])
    events.length = 0

    // Unmount emits nothing.
    setVisible(false)
    t.renderer.getPaintedText()
    t.renderer.flush()
    expect(events).toEqual([])
  })
})
