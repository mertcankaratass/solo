/// ScrollController protocol traffic: what the `ref` of a View or a
/// VirtualList sends to the renderer, checked against MockNativeRenderer.

import { describe, expect, it } from "vitest"
import { createSignal } from "solid-js"
import { MockNativeRenderer } from "@solo/core"
import { Text, View, VirtualList } from "@solo/solid"
import type { ScrollController } from "@solo/solid"
import { mountTest } from "../test-utils.js"

/** The ops since the last call, without the commit each method's flush sends. */
function scrollOps(renderer: MockNativeRenderer) {
  return renderer.drainOps().filter((op) => op[0] !== "commitMutations")
}

/** Mount a scrolling View and return its controller. */
function mountScroller(renderer = new MockNativeRenderer()) {
  let controller!: ScrollController
  const [label, setLabel] = createSignal("a")
  mountTest(
    () => (
      <View ref={(c) => (controller = c)} style={{ height: 100, overflow: "scroll" }}>
        <Text>{label()}</Text>
      </View>
    ),
    renderer,
  )
  return { renderer, controller, setLabel }
}

describe("ScrollController", () => {
  it("is the ref of a View", () => {
    const { renderer, controller } = mountScroller()
    expect(renderer.getElement(controller.id)?.type).toBe("div")
    expect(typeof controller.scrollTo).toBe("function")
  })

  it("is the ref of a VirtualList", () => {
    const renderer = new MockNativeRenderer()
    let controller!: ScrollController
    mountTest(
      () => (
        <VirtualList
          ref={(c) => (controller = c)}
          items={["a", "b"]}
          renderRow={(item) => <Text>{item}</Text>}
        />
      ),
      renderer,
    )
    expect(renderer.getElement(controller.id)?.type).toBe("virtual-list")

    controller.scrollToItem(1)
    expect(renderer.ops.at(-1)).toEqual(["scrollToItem", controller.id, 1])
  })

  it("sends positive offsets as negative native ones", () => {
    const { renderer, controller } = mountScroller()
    renderer.drainOps()

    controller.scrollTo({ x: 12, y: 340 })
    expect(scrollOps(renderer)).toEqual([["scrollTo", controller.id, -12, -340]])
  })

  it("reads native offsets back as positive ones", () => {
    const { renderer, controller } = mountScroller()
    renderer.scrollOffsets.set(controller.id, [-12, -340])
    expect(controller.scrollOffset()).toEqual({ x: 12, y: 340 })
  })

  it("reads 0, 0 from an element that does not scroll", () => {
    const { controller } = mountScroller()
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 0 })
  })

  it("keeps the offset of an axis left out", () => {
    const { renderer, controller } = mountScroller()
    renderer.scrollOffsets.set(controller.id, [-30, -40])
    renderer.drainOps()

    controller.scrollTo({ y: 100 })
    expect(scrollOps(renderer)).toEqual([
      ["getScrollOffset", controller.id],
      ["scrollTo", controller.id, -30, -100],
    ])

    controller.scrollTo({})
    expect(scrollOps(renderer)).toEqual([])
  })

  it("clamps negative offsets to 0", () => {
    const { renderer, controller } = mountScroller()
    renderer.drainOps()

    controller.scrollTo({ x: -5, y: -1 })
    expect(scrollOps(renderer)).toEqual([["scrollTo", controller.id, 0, 0]])
  })

  it("rejects offsets and indices that are not numbers it can use", () => {
    const { controller } = mountScroller()
    expect(() => controller.scrollTo({ y: Number.NaN })).toThrow("offset.y must be a finite number")
    expect(() => controller.scrollTo({ x: Infinity })).toThrow("offset.x must be a finite number")
    expect(() => controller.scrollToItem(-1)).toThrow("index must be a non-negative integer")
    expect(() => controller.scrollToItem(1.5)).toThrow("index must be a non-negative integer")
  })

  it("commits pending mutations before scrolling", () => {
    const { renderer, controller, setLabel } = mountScroller()
    renderer.drainOps()

    setLabel("b")
    controller.scrollTo({ x: 0, y: 10 })
    const ops = renderer.drainOps().map((op) => op[0])
    expect(ops.indexOf("setText")).toBeGreaterThanOrEqual(0)
    expect(ops.indexOf("setText")).toBeLessThan(ops.indexOf("scrollTo"))
  })

  it("listens for scrollChange on a View and a VirtualList", () => {
    const renderer = new MockNativeRenderer()
    const onScrollChange = () => {}
    mountTest(
      () => (
        <View style={{ overflow: "scroll" }} onScrollChange={onScrollChange}>
          <VirtualList items={["a"]} onScrollChange={onScrollChange} renderRow={(item) => <Text>{item}</Text>} />
        </View>
      ),
      renderer,
    )
    const listening = renderer.ops
      .filter((op) => op[0] === "setEventListener" && op[2] === "scrollChange" && op[3] === true)
      .map((op) => renderer.getElement(op[1] as number)?.type)
    expect(listening.sort()).toEqual(["div", "virtual-list"])
  })

  it("throws when the renderer cannot scroll", () => {
    const renderer = new MockNativeRenderer()
    Object.assign(renderer, { scrollTo: undefined, getScrollOffset: undefined })
    const { controller } = mountScroller(renderer)
    expect(() => controller.scrollTo({ y: 1 })).toThrow("This renderer does not scroll from code")
    expect(() => controller.scrollOffset()).toThrow("This renderer does not scroll from code")
  })
})
