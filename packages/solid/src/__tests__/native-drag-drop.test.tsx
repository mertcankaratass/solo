/// In-app drag and drop (#181): `draggable` sources, drop targets, the event
/// order, the `dragOver` style, and the automation `drag` method.

import fs from "fs"
import { createSignal, For } from "solid-js"
import { beforeEach, describe, expect, it, vi } from "vitest"
import type { EventPayload } from "@solo/native"
import { connectTest } from "../automation.js"
import type { TestAutomationRenderer } from "../automation.js"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { Text, View } from "../components.js"
import { isCI, readPng } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

/// Rows 40 px tall from the window's top; row `i`'s centre is (100, 20 + 40i).
const ROW = 40
const rowCentre = (i: number) => 20 + ROW * i

function List(props: { initial: string[] }) {
  const [items, setItems] = createSignal(props.initial)
  const move = (from: number, to: number) =>
    setItems((list) => {
      const next = [...list]
      const [item] = next.splice(from, 1)
      next.splice(to, 0, item!)
      return next
    })
  return (
    <View style={{ display: "flex", flexDirection: "column", width: 200 }}>
      <For each={items()}>
        {(item, index) => (
          <View
            testId={`row-${item}`}
            draggable
            dragData={index()}
            onDrop={(event) => move(event.data as number, index())}
            style={{ height: ROW, backgroundColor: "#202020" }}
          >
            <Text>{item}</Text>
          </View>
        )}
      </For>
    </View>
  )
}

describeNative("drag and drop (#181)", () => {
  let testRoot: SolidNativeTestRoot

  beforeEach(() => {
    testRoot = createSolidNativeTestRoot()
  })

  it("reorders a list: drop carries the source's dragData", () => {
    testRoot.render(() => <List initial={["A", "B", "C"]} />)
    expect(testRoot.renderer.getAllText()).toEqual(["A", "B", "C"])

    testRoot.renderer.nativeSimulateDrag(100, rowCentre(0), 100, rowCentre(2))
    expect(testRoot.renderer.getAllText()).toEqual(["B", "C", "A"])

    testRoot.renderer.nativeSimulateDrag(100, rowCentre(2), 100, rowCentre(0))
    expect(testRoot.renderer.getAllText()).toEqual(["A", "B", "C"])
  })

  it("fires dragStart, dragOver, drop, dragLeave, dragEnd in order", () => {
    const log: string[] = []
    const events: EventPayload[] = []
    const record = (name: string) => (event: EventPayload) => {
      log.push(`${name}:${event.eventType}`)
      events.push(event)
    }
    testRoot.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: 200 }}>
        <View
          draggable
          dragData={{ id: 7, kind: "card" }}
          onDragStart={record("source")}
          onDragEnd={record("source")}
          style={{ height: 50 }}
        />
        <View
          onDragOver={record("target")}
          onDragLeave={record("target")}
          onDrop={record("target")}
          style={{ height: 50 }}
        />
      </View>
    ))

    testRoot.renderer.nativeSimulateDrag(100, 25, 100, 75)
    const sequence = log.filter((entry, i) => entry !== log[i - 1])
    expect(sequence).toEqual([
      "source:dragStart",
      "target:dragOver",
      "target:drop",
      "target:dragLeave",
      "source:dragEnd",
    ])

    const data = { id: 7, kind: "card" }
    const start = events.find((e) => e.eventType === "dragStart")!
    expect(start.data).toEqual(data)
    const over = events.filter((e) => e.eventType === "dragOver")
    expect(over.every((e) => e.y! >= 50 && e.y! <= 100)).toBe(true)
    expect(over.at(-1)!.data).toEqual(data)
    const drop = events.find((e) => e.eventType === "drop")!
    expect(drop.data).toEqual(data)
    expect([drop.x, drop.y]).toEqual([100, 75])
  })

  it("dragLeave fires once when the pointer moves off a target", () => {
    const over = vi.fn()
    const leave = vi.fn()
    testRoot.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: 200 }}>
        <View draggable style={{ height: 50 }} />
        <View onDragOver={over} onDragLeave={leave} style={{ height: 50 }} />
        <View style={{ height: 50 }} />
      </View>
    ))
    // From the source, across the target, onto the empty row below.
    testRoot.renderer.nativeSimulateDrag(100, 25, 100, 140)
    expect(over).toHaveBeenCalled()
    expect(leave).toHaveBeenCalledTimes(1)
  })

  it("delivers drop to the innermost target only", () => {
    const outer = vi.fn()
    const inner = vi.fn()
    testRoot.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: 200 }}>
        <View draggable dragData="x" style={{ height: 50 }} />
        <View onDrop={outer} style={{ height: 150 }}>
          <View onDrop={inner} style={{ height: 50 }} />
        </View>
      </View>
    ))
    testRoot.renderer.nativeSimulateDrag(100, 25, 100, 75)
    expect(inner).toHaveBeenCalledTimes(1)
    expect(outer).not.toHaveBeenCalled()

    testRoot.renderer.nativeSimulateDrag(100, 25, 100, 175)
    expect(inner).toHaveBeenCalledTimes(1)
    expect(outer).toHaveBeenCalledTimes(1)
    expect((outer.mock.calls[0]![0] as EventPayload).data).toBe("x")
  })

  it("a drag that ends off every target still ends", () => {
    const end = vi.fn()
    const drop = vi.fn()
    testRoot.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: 200 }}>
        <View draggable onDragEnd={end} style={{ height: 50 }} />
        <View onDrop={drop} style={{ height: 50 }} />
      </View>
    ))
    testRoot.renderer.nativeSimulateDrag(100, 25, 100, 300)
    expect(drop).not.toHaveBeenCalled()
    expect(end).toHaveBeenCalledTimes(1)
  })

  it("a click on a draggable element is still a click, not a drag", () => {
    const click = vi.fn()
    const start = vi.fn()
    testRoot.render(() => (
      <View draggable onClick={click} onDragStart={start} style={{ width: 200, height: 50 }} />
    ))
    testRoot.renderer.nativeSimulateClick(100, 25)
    expect(click).toHaveBeenCalledTimes(1)
    expect(start).not.toHaveBeenCalled()
  })

  // GPUI applies drag-over styles at paint time, so the test samples a
  // colour: a black target that paints red while the drag hovers it.
  it("applies dragOver only while an in-app drag hovers the element", () => {
    testRoot.render(() => (
      <View style={{ display: "flex", flexDirection: "column", width: "100%", height: "100%", backgroundColor: "#000000" }}>
        <View draggable style={{ width: 100, height: 40, backgroundColor: "#0000ff" }} />
        <View
          onDrop={() => {}}
          style={{ width: 100, height: 40, backgroundColor: "#000000", dragOver: { backgroundColor: "#ff0000" } }}
        />
      </View>
    ))
    const highlighted = (name: string) => {
      const path = `/tmp/solo-drag-over-${name}.png`
      if (fs.existsSync(path)) fs.unlinkSync(path)
      testRoot.renderer.captureScreenshot(path)
      const png = readPng(path)
      const scale = png.width / testRoot.renderer.getWindowSize().width
      // Left of the pointer, so the drag preview does not cover the sample.
      const [r, g, b] = png.rgb(10 * scale, 70 * scale)
      return r > 200 && g < 60 && b < 60
    }

    expect(highlighted("idle")).toBe(false)
    if (isCI) return
    testRoot.renderer.nativeSimulateDrag(50, 20, 90, 70, false)
    expect(highlighted("over")).toBe(true)
    testRoot.renderer.nativeSimulateMouseUp(90, 70)
    expect(highlighted("dropped")).toBe(false)
  })

  it("automation: Locator.dragTo drags one element onto another", async () => {
    testRoot.render(() => <List initial={["A", "B", "C"]} />)
    const app = await connectTest(testRoot.renderer as unknown as TestAutomationRenderer)
    await app.getByTestId("row-C").dragTo(app.getByTestId("row-A"))
    expect(testRoot.renderer.getAllText()).toEqual(["C", "A", "B"])
  })
})
