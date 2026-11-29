/// Form controls (#182): each control driven with clicks and keystrokes on
/// the GPU test renderer, asserting `onChange`, plus Dialog's focus trap.

import fs from "fs"
import { createSignal } from "solid-js"
import { beforeEach, describe, expect, it, vi } from "vitest"
import { connectTest } from "../automation.js"
import type { App, TestAutomationRenderer } from "../automation.js"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { SolidNativeTestRoot } from "../testing.js"
import { Text, View } from "../components.js"
import { Checkbox, Dialog, Popover, RadioGroup, Select, Slider, Switch, Tooltip } from "../controls.js"
import { isCI, readPng } from "./test-utils.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

const FRUIT = [
  { value: "apple", label: "Apple" },
  { value: "banana", label: "Banana" },
  { value: "cherry", label: "Cherry" },
]

let testRoot: SolidNativeTestRoot
let app: App

async function mount(code: () => unknown) {
  testRoot.render(() => (
    <View style={{ display: "flex", flexDirection: "column", gap: 16, padding: 20, width: "100%", height: "100%" }}>
      {code()}
    </View>
  ))
  app = await connectTest(testRoot.renderer as unknown as TestAutomationRenderer)
}

const idOf = async (testId: string) => (await app.getByTestId(testId).element()).id
/// A full key press. `Locator.press` sends only the key down, and GPUI turns
/// Space and Enter on a focused element into a click on the key up.
async function activate(testId: string, key: string) {
  const id = await idOf(testId)
  testRoot.renderer.nativeSimulateKeyDown(id, key)
  testRoot.renderer.nativeSimulateKeyUp(id, key)
}
const exists = async (testId: string) => (await app.getByTestId(testId).count()) > 0

describeNative("form controls (#182)", () => {
  beforeEach(() => {
    testRoot = createSolidNativeTestRoot()
  })

  it("Checkbox toggles on click and on Space", async () => {
    const [checked, setChecked] = createSignal(false)
    const onChange = vi.fn((value: boolean) => setChecked(value))
    await mount(() => <Checkbox checked={checked()} onChange={onChange} label="Remember me" testId="box" />)
    expect(testRoot.renderer.getAllText()).toContain("Remember me")

    await app.getByTestId("box").click()
    expect(onChange).toHaveBeenLastCalledWith(true)
    expect(testRoot.renderer.getAllText()).toContain("✓")

    await activate("box", "space")
    expect(onChange).toHaveBeenLastCalledWith(false)
    expect(testRoot.renderer.getAllText()).not.toContain("✓")

    // On the filled box itself, not only the label.
    const box = await app.getByTestId("box").bounds()
    testRoot.renderer.nativeSimulateClick(box.x + 9, box.y + box.height / 2)
    expect(onChange).toHaveBeenLastCalledWith(true)
    expect(onChange).toHaveBeenCalledTimes(3)
  })

  it("Switch toggles on click and on Space", async () => {
    const [checked, setChecked] = createSignal(false)
    const onChange = vi.fn((value: boolean) => setChecked(value))
    await mount(() => <Switch checked={checked()} onChange={onChange} label="Wi-Fi" testId="switch" />)

    await activate("switch", "space")
    expect(onChange).toHaveBeenLastCalledWith(true)
    await app.getByTestId("switch").click()
    expect(onChange).toHaveBeenLastCalledWith(false)
    expect(onChange).toHaveBeenCalledTimes(2)
  })

  it("RadioGroup selects on click and moves with the arrow keys", async () => {
    const [value, setValue] = createSignal<string>("apple")
    const onChange = vi.fn((next: string) => setValue(next))
    await mount(() => <RadioGroup options={FRUIT} value={value()} onChange={onChange} testId="radio" />)

    await app.getByTestId("radio-option-2").click()
    expect(onChange).toHaveBeenLastCalledWith("cherry")

    await app.getByTestId("radio").press("down")
    expect(onChange).toHaveBeenLastCalledWith("apple")
    await app.getByTestId("radio").press("right")
    expect(onChange).toHaveBeenLastCalledWith("banana")
    await app.getByTestId("radio").press("up")
    expect(onChange).toHaveBeenLastCalledWith("apple")
  })

  it("Select opens and picks with the mouse", async () => {
    const [value, setValue] = createSignal<string | undefined>(undefined)
    const onChange = vi.fn((next: string) => setValue(next))
    await mount(() => (
      <Select options={FRUIT} value={value()} onChange={onChange} placeholder="Pick a fruit" testId="select" />
    ))
    expect(testRoot.renderer.getAllText()).toContain("Pick a fruit")
    expect(await exists("select-list")).toBe(false)

    await app.getByTestId("select").click()
    expect(await exists("select-list")).toBe(true)
    await app.getByTestId("select-option-1").click()
    expect(onChange).toHaveBeenLastCalledWith("banana")
    expect(await exists("select-list")).toBe(false)
    expect(await app.getByTestId("select").textContent()).toContain("Banana")

    // A click elsewhere closes it without a change.
    await app.getByTestId("select").click()
    expect(await exists("select-list")).toBe(true)
    testRoot.renderer.nativeSimulateClick(600, 500)
    expect(await exists("select-list")).toBe(false)
    expect(onChange).toHaveBeenCalledTimes(1)
  })

  it("Select opens with the keyboard; arrows move, Enter picks, Escape closes", async () => {
    const [value, setValue] = createSignal<string>("apple")
    const onChange = vi.fn((next: string) => setValue(next))
    await mount(() => <Select options={FRUIT} value={value()} onChange={onChange} testId="select" />)
    const select = app.getByTestId("select")

    await select.press("space")
    expect(await exists("select-list")).toBe(true)
    await select.press("escape")
    expect(await exists("select-list")).toBe(false)

    await select.press("enter")
    expect(await exists("select-list")).toBe(true)
    await select.press("down")
    await select.press("down")
    await select.press("down")
    await select.press("enter")
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(onChange).toHaveBeenLastCalledWith("cherry")
    expect(await exists("select-list")).toBe(false)

    await select.press("up")
    expect(await exists("select-list")).toBe(true)
    await select.press("up")
    await select.press("enter")
    expect(onChange).toHaveBeenLastCalledWith("banana")
  })

  it("Slider steps with the arrows, jumps with Home/End, and follows a click", async () => {
    const [value, setValue] = createSignal(50)
    const onChange = vi.fn((next: number) => setValue(next))
    await mount(() => (
      <Slider value={value()} onChange={onChange} min={0} max={100} step={5} testId="slider" style={{ width: 216 }} />
    ))
    const slider = app.getByTestId("slider")

    await slider.press("right")
    expect(onChange).toHaveBeenLastCalledWith(55)
    await slider.press("left")
    await slider.press("left")
    expect(onChange).toHaveBeenLastCalledWith(45)
    await slider.press("home")
    expect(onChange).toHaveBeenLastCalledWith(0)
    await slider.press("end")
    expect(onChange).toHaveBeenLastCalledWith(100)

    // The thumb's centre travels over the width less one thumb (16 px).
    const bounds = await slider.bounds()
    testRoot.renderer.nativeSimulateClick(bounds.x + 8 + 200 * 0.25, bounds.y + bounds.height / 2)
    expect(onChange).toHaveBeenLastCalledWith(25)

    // Dragging with the button held moves it; the thumb follows.
    const y = bounds.y + bounds.height / 2
    testRoot.renderer.nativeSimulateMouseDown(bounds.x + 8, y)
    expect(onChange).toHaveBeenLastCalledWith(0)
    testRoot.renderer.nativeSimulateMouseMove(bounds.x + 8 + 200 * 0.6, y, 0)
    expect(onChange).toHaveBeenLastCalledWith(60)
    testRoot.renderer.nativeSimulateMouseUp(bounds.x + 8 + 200 * 0.6, y)
    // The thumb's centre sits 60% along its travel.
    const thumb = await app.getByTestId("slider-thumb").bounds()
    expect(Math.round(thumb.x + thumb.width / 2 - bounds.x)).toBe(8 + 120)
    // Moves after the release do nothing.
    const calls = onChange.mock.calls.length
    testRoot.renderer.nativeSimulateMouseMove(bounds.x + 8 + 200 * 0.9, y)
    expect(onChange).toHaveBeenCalledTimes(calls)

    // The drag keeps going once the pointer leaves the slider, and the
    // release outside it still ends the drag.
    testRoot.renderer.nativeSimulateMouseDown(bounds.x + 8 + 200 * 0.5, y)
    expect(onChange).toHaveBeenLastCalledWith(50)
    testRoot.renderer.nativeSimulateMouseMove(bounds.x + bounds.width + 100, y + 80, 0)
    expect(onChange).toHaveBeenLastCalledWith(100)
    testRoot.renderer.nativeSimulateMouseMove(bounds.x + 8 + 200 * 0.2, y + 80, 0)
    expect(onChange).toHaveBeenLastCalledWith(20)
    testRoot.renderer.nativeSimulateMouseUp(bounds.x + 8 + 200 * 0.2, y + 80)
    const released = onChange.mock.calls.length
    testRoot.renderer.nativeSimulateMouseMove(bounds.x + 8 + 200 * 0.8, y, 0)
    testRoot.renderer.nativeSimulateMouseMove(bounds.x + 8 + 200 * 0.8, y + 80, 0)
    expect(onChange).toHaveBeenCalledTimes(released)
  })

  // GPUI reports focus only in an active window, and the offscreen test
  // window never is, so the keyboard-focus path is not observable here.
  it("Tooltip shows after its delay while the pointer is over a filled child", async () => {
    await mount(() => (
      <Tooltip content="Saves the file" delay={20} testId="tip">
        <div tabIndex={0} testId="target" style={{ width: 80, height: 30, backgroundColor: "#444444" }} />
      </Tooltip>
    ))
    const target = await app.getByTestId("target").bounds()
    const wait = () => new Promise((resolve) => setTimeout(resolve, 60))

    testRoot.renderer.nativeSimulateMouseMove(target.x + 10, target.y + 10)
    expect(await exists("tip")).toBe(false)
    await wait()
    expect(await exists("tip")).toBe(true)
    expect(testRoot.renderer.getAllText()).toContain("Saves the file")

    testRoot.renderer.nativeSimulateMouseMove(600, 500)
    expect(await exists("tip")).toBe(false)
    // Leaving before the delay cancels it.
    testRoot.renderer.nativeSimulateMouseMove(target.x + 10, target.y + 10)
    testRoot.renderer.nativeSimulateMouseMove(600, 500)
    await wait()
    expect(await exists("tip")).toBe(false)
  })

  it("Popover toggles from its trigger and closes on Escape and outside clicks", async () => {
    const [open, setOpen] = createSignal(false)
    const onOpenChange = vi.fn((next: boolean) => setOpen(next))
    await mount(() => (
      <Popover
        open={open()}
        onOpenChange={onOpenChange}
        trigger={<Text>Filters</Text>}
        testId="pop"
      >
        <div tabIndex={0} testId="inside" style={{ width: 100, height: 30, backgroundColor: "#335533" }} />
      </Popover>
    ))

    await app.getByTestId("pop-trigger").click()
    expect(onOpenChange).toHaveBeenLastCalledWith(true)
    expect(await exists("pop")).toBe(true)
    // Clicks inside keep it open.
    await app.getByTestId("inside").click()
    expect(await exists("pop")).toBe(true)

    await app.getByTestId("inside").press("escape")
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    expect(await exists("pop")).toBe(false)

    await activate("pop-trigger", "space")
    expect(await exists("pop")).toBe(true)
    testRoot.renderer.nativeSimulateClick(600, 500)
    expect(await exists("pop")).toBe(false)
    expect(onOpenChange).toHaveBeenCalledTimes(4)
  })

  // The test window never reports focus (see Tooltip), so these stops log
  // the key presses they receive: a key goes to the focused element.
  it("Dialog keeps Tab inside itself, closes on Escape and gives focus back", async () => {
    const [open, setOpen] = createSignal(false)
    const onOpenChange = vi.fn((next: boolean) => setOpen(next))
    const keys: string[] = []
    const stop = (testId: string, onClick?: () => void) => (
      <div
        tabIndex={0}
        testId={testId}
        onKeyDown={(event) => event.key === "f" && keys.push(testId)}
        onClick={onClick}
        style={{ height: 24, backgroundColor: "#335533" }}
      />
    )
    const focused = () => {
      testRoot.renderer.simulateKeystrokes("f")
      return keys.at(-1)
    }
    await mount(() => (
      <>
        {stop("opener", () => setOpen(true))}
        {stop("outside")}
        <Dialog open={open()} onOpenChange={onOpenChange} title="Rename" testId="dialog">
          {stop("first")}
          {stop("second")}
        </Dialog>
      </>
    ))

    await activate("opener", "enter")
    expect(await exists("dialog")).toBe(true)
    expect(testRoot.renderer.getAllText()).toContain("Rename")
    // Opening focused the first tab stop inside.
    expect(focused()).toBe("first")
    // A click on filled content inside keeps it open.
    await app.getByTestId("second").click()
    expect(await exists("dialog")).toBe(true)

    testRoot.renderer.focusElement(await idOf("first"))
    testRoot.renderer.simulateKeystrokes("tab")
    expect(focused()).toBe("second")
    testRoot.renderer.simulateKeystrokes("tab")
    expect(focused()).toBe("first")
    testRoot.renderer.simulateKeystrokes("shift-tab")
    expect(focused()).toBe("second")
    expect(keys).not.toContain("outside")

    testRoot.renderer.simulateKeystrokes("escape")
    expect(onOpenChange).toHaveBeenLastCalledWith(false)
    expect(await exists("dialog")).toBe(false)
    expect(focused()).toBe("opener")

    // With the dialog gone, Tab leaves the opener as usual.
    testRoot.renderer.simulateKeystrokes("tab")
    expect(focused()).toBe("outside")
  })

  it("Select inside a Dialog picks below the panel, and Escape closes only the list", async () => {
    const options = Array.from({ length: 10 }, (_, index) => ({ value: index, label: `Option ${index}` }))
    const [open, setOpen] = createSignal(true)
    const [value, setValue] = createSignal(0)
    const onChange = vi.fn((next: number) => setValue(next))
    await mount(() => (
      <Dialog open={open()} onOpenChange={setOpen} testId="dialog">
        <Select options={options} value={value()} onChange={onChange} testId="select" />
      </Dialog>
    ))
    const select = app.getByTestId("select")

    await select.click()
    const panel = await app.getByTestId("dialog").bounds()
    const last = await app.getByTestId("select-option-9").bounds()
    expect(last.y).toBeGreaterThan(panel.y + panel.height)
    await app.getByTestId("select-option-9").click()
    expect(onChange).toHaveBeenLastCalledWith(9)
    expect(await exists("select-list")).toBe(false)
    expect(open()).toBe(true)

    await select.press("space")
    expect(await exists("select-list")).toBe(true)
    await select.press("escape")
    expect(await exists("select-list")).toBe(false)
    expect(open()).toBe(true)
    await select.press("escape")
    expect(open()).toBe(false)
  })

  it("Dialog dims the whole window and closes on a click outside its panel", async () => {
    const [open, setOpen] = createSignal(true)
    await mount(() => (
      <View style={{ width: "100%", height: "100%", backgroundColor: "#ffffff" }}>
        <Dialog open={open()} onOpenChange={setOpen} theme={{ appearance: "dark" }} testId="dialog">
          <Text>Body</Text>
        </Dialog>
      </View>
    ))
    const size = testRoot.renderer.getWindowSize()
    if (!isCI) {
      const path = "/tmp/solo-dialog-scrim.png"
      if (fs.existsSync(path)) fs.unlinkSync(path)
      testRoot.renderer.captureScreenshot(path)
      const png = readPng(path)
      const scale = png.width / size.width
      // The far corner of a white window is dimmed by the scrim.
      const [r] = png.rgb((size.width - 4) * scale, (size.height - 4) * scale)
      expect(r).toBeLessThan(200)
    }
    testRoot.renderer.nativeSimulateClick(size.width - 10, size.height - 10)
    expect(open()).toBe(false)
    expect(await exists("dialog")).toBe(false)
  })
})
