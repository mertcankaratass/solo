/// ScrollController on the GPU test renderer: offsets set from app code
/// round-trip, clamp to the content, and reveal distant virtual-list rows.

import { describe, expect, it } from "vitest"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import { Text, View, VirtualList } from "../components.js"
import type { ScrollController } from "../scroll.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

const ITEMS = Array.from({ length: 100_000 }, (_, index) => `item-${index}`)

describeNative("ScrollController", () => {
  /** A 200 × 100 scroll container over 600 × 1000 of content. */
  function mountContainer() {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <View ref={(c) => (controller = c)} style={{ width: 200, height: 100, overflow: "scroll" }}>
        <View style={{ width: 600, height: 1000, flexShrink: 0 }}>
          <Text>content</Text>
        </View>
      </View>
    ))
    return { t, controller }
  }

  /** A 400 × 160 VirtualList of 100,000 rows, 40 px each. */
  function mountList() {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <VirtualList
        ref={(c) => (controller = c)}
        items={ITEMS}
        itemHeight={40}
        overdraw={0}
        style={{ width: 400, height: 160 }}
        renderRow={(item) => <Text>{item}</Text>}
      />
    ))
    return { t, controller }
  }

  it("round-trips both axes of a scroll container", () => {
    const { t, controller } = mountContainer()
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 0 })

    controller.scrollTo({ x: 150, y: 300 })
    t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 150, y: 300 })

    controller.scrollTo({ y: 20 })
    t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 150, y: 20 })
  })

  it("clamps a scroll container's offset to its content", () => {
    const { t, controller } = mountContainer()

    controller.scrollTo({ x: 10_000, y: 10_000 })
    t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 400, y: 900 })
  })

  it("round-trips the offset of a 100,000-row VirtualList", () => {
    const { t, controller } = mountList()

    controller.scrollTo({ y: 240_000 })
    const painted = t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 240_000 })
    expect(painted).toContain("item-6000")
    expect(painted).not.toContain("item-0")
  })

  it("clamps a VirtualList's offset to its rows", () => {
    const { t, controller } = mountList()

    controller.scrollTo({ y: 1e9 })
    const painted = t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 0, y: ITEMS.length * 40 - 160 })
    expect(painted).toContain("item-99999")
  })

  it("scrolls a container from its ref, before its first frame", () => {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <View
        ref={(c) => {
          controller = c
          c.scrollTo({ y: 300 })
        }}
        style={{ width: 200, height: 100, overflow: "scroll" }}
      >
        <View style={{ height: 1000, flexShrink: 0 }}>
          <Text>content</Text>
        </View>
      </View>
    ))
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 300 })
  })

  it("scrolls a VirtualList from its ref, before its first layout", () => {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <VirtualList
        ref={(c) => {
          controller = c
          c.scrollTo({ y: 240_020 })
        }}
        items={ITEMS}
        itemHeight={40}
        overdraw={0}
        style={{ width: 400, height: 160 }}
        renderRow={(item) => <Text>{item}</Text>}
      />
    ))
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 240_020 })
    expect(t.renderer.getPaintedText()).toContain("item-6000")
  })

  it("clamps a VirtualList scrolled past its end before its first layout", () => {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <VirtualList
        ref={(c) => {
          controller = c
          c.scrollTo({ y: 1e9 })
        }}
        items={ITEMS}
        itemHeight={40}
        overdraw={0}
        style={{ width: 400, height: 160 }}
        renderRow={(item) => <Text>{item}</Text>}
      />
    ))
    expect(t.renderer.getPaintedText()).toContain("item-99999")
    expect(controller.scrollOffset()).toEqual({ x: 0, y: ITEMS.length * 40 - 160 })
  })

  it("scrolls a <virtual-list> with no row estimate once it is laid out", () => {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <virtual-list
        ref={(c) => {
          controller = c
          c.scrollTo({ y: 400 })
        }}
        // Without an estimate the list knows only the rows it measured, the
        // viewport plus the default 512 px of overdraw, and clamps to them.
        style={{ width: 400, height: 160 }}
      >
        {Array.from({ length: 100 }, (_, index) => (
          <div style={{ height: 40, flexShrink: 0 }}>
            <Text>{`row-${index}`}</Text>
          </div>
        ))}
      </virtual-list>
    ))
    const painted = t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 400 })
    expect(painted).toContain("row-10")
    expect(painted).not.toContain("row-0")
  })

  it("does nothing on a View that does not scroll", () => {
    const t = createSolidNativeTestRoot()
    let controller!: ScrollController
    t.render(() => (
      <View ref={(c) => (controller = c)} style={{ width: 200, height: 100 }}>
        <View style={{ height: 1000, flexShrink: 0 }} />
      </View>
    ))
    controller.scrollTo({ y: 300 })
    controller.scrollToItem(0)
    t.renderer.getPaintedText()
    expect(controller.scrollOffset()).toEqual({ x: 0, y: 0 })
  })

  it("mounts and reveals a distant VirtualList row", () => {
    const { t, controller } = mountList()

    controller.scrollToItem(99_000)
    const painted = t.renderer.getPaintedText()
    expect(painted).toContain("item-99000")
    expect(painted).not.toContain("item-0")
    expect(controller.scrollOffset().y).toBeGreaterThan(99_000 * 40 - 160)
  })
})
