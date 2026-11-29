/// onScrollChange on the GPU test renderer: one event per frame that moved
/// or resized a scroll container or virtual list, whatever moved it.

import { describe, expect, it } from "vitest"
import { createSignal } from "solid-js"
import type { EventPayload } from "@solo/native"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import { Text, View, VirtualList } from "../components.js"
import type { ScrollController } from "../scroll.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

interface ScrollChange {
  scrollX: number
  scrollY: number
  maxScrollX: number
  maxScrollY: number
}

function scrollChange(event: EventPayload): ScrollChange {
  return {
    scrollX: event.scrollX!,
    scrollY: event.scrollY!,
    maxScrollX: event.maxScrollX!,
    maxScrollY: event.maxScrollY!,
  }
}

describeNative("onScrollChange", () => {
  /** A 200 × 100 scroll container over 600 × `height` of content. */
  function mountContainer(initialHeight = 1000) {
    const t = createSolidNativeTestRoot()
    const events: ScrollChange[] = []
    const [height, setHeight] = createSignal(initialHeight)
    const [label, setLabel] = createSignal("content")
    let controller!: ScrollController
    t.render(() => (
      <View
        ref={(c) => (controller = c)}
        onScrollChange={(event) => events.push(scrollChange(event))}
        style={{ width: 200, height: 100, overflow: "scroll" }}
      >
        <View style={{ width: 600, height: height(), flexShrink: 0 }}>
          <Text>{label()}</Text>
        </View>
      </View>
    ))
    return { t, events, controller, setHeight, setLabel }
  }

  it("reports the extent on the first frame", () => {
    const { events } = mountContainer()
    expect(events).toEqual([{ scrollX: 0, scrollY: 0, maxScrollX: 400, maxScrollY: 900 }])
  })

  it("reports once per frame during a scroll over several frames", () => {
    const { t, events } = mountContainer()
    events.length = 0

    for (let frame = 1; frame <= 4; frame++) {
      t.renderer.nativeSimulateScrollWheel(50, 50, 0, -40)
      t.renderer.getPaintedText()
      expect(events).toHaveLength(frame)
      expect(events.at(-1)).toEqual({ scrollX: 0, scrollY: 40 * frame, maxScrollX: 400, maxScrollY: 900 })
    }
  })

  it("reports several scrolls in one frame as one event", () => {
    const { t, events, controller } = mountContainer()
    events.length = 0

    // A simulated wheel draws a frame of its own; scrollTo waits for one.
    controller.scrollTo({ x: 10, y: 500 })
    controller.scrollTo({ x: 30, y: 80 })
    t.renderer.getPaintedText()
    expect(events).toEqual([{ scrollX: 30, scrollY: 80, maxScrollX: 400, maxScrollY: 900 }])
  })

  it("reports a scroll from code", () => {
    const { t, events, controller } = mountContainer()
    events.length = 0

    controller.scrollTo({ x: 10, y: 300 })
    t.renderer.getPaintedText()
    expect(events).toEqual([{ scrollX: 10, scrollY: 300, maxScrollX: 400, maxScrollY: 900 }])
  })

  it("reports the offset clamped when the content shrinks under it", () => {
    const { t, events, controller, setHeight } = mountContainer()
    controller.scrollTo({ y: 900 })
    t.renderer.getPaintedText()
    events.length = 0

    setHeight(300)
    t.renderer.getPaintedText()
    expect(events).toEqual([{ scrollX: 0, scrollY: 200, maxScrollX: 400, maxScrollY: 200 }])
  })

  it("reports nothing for a frame that moves nothing", () => {
    const { t, events, setLabel } = mountContainer()
    events.length = 0

    t.renderer.flush()
    t.renderer.flush()
    setLabel("changed")
    t.renderer.getPaintedText()
    expect(events).toEqual([])
  })

  it("reports 0 as the extent of an axis that does not scroll", () => {
    const t = createSolidNativeTestRoot()
    const events: ScrollChange[] = []
    t.render(() => (
      <View
        onScrollChange={(event) => events.push(scrollChange(event))}
        style={{ width: 200, height: 100, overflowY: "scroll" }}
      >
        <View style={{ width: 600, height: 1000, flexShrink: 0 }} />
      </View>
    ))
    expect(events).toEqual([{ scrollX: 0, scrollY: 0, maxScrollX: 0, maxScrollY: 900 }])
  })

  it("reports where a VirtualList is scrolled to", () => {
    const t = createSolidNativeTestRoot()
    const events: ScrollChange[] = []
    const items = Array.from({ length: 100_000 }, (_, index) => `item-${index}`)
    let controller!: ScrollController
    t.render(() => (
      <VirtualList
        ref={(c) => (controller = c)}
        onScrollChange={(event) => events.push(scrollChange(event))}
        items={items}
        itemHeight={40}
        overdraw={0}
        style={{ width: 400, height: 160 }}
        renderRow={(item) => <Text>{item}</Text>}
      />
    ))
    const max = items.length * 40 - 160
    expect(events.at(-1)).toEqual({ scrollX: 0, scrollY: 0, maxScrollX: 0, maxScrollY: max })
    events.length = 0

    controller.scrollTo({ y: 240_000 })
    t.renderer.getPaintedText()
    expect(events).toEqual([{ scrollX: 0, scrollY: 240_000, maxScrollX: 0, maxScrollY: max }])

    events.length = 0
    t.renderer.nativeSimulateScrollWheel(50, 50, 0, -40)
    t.renderer.getPaintedText()
    expect(events).toEqual([{ scrollX: 0, scrollY: 240_040, maxScrollX: 0, maxScrollY: max }])
  })
})
