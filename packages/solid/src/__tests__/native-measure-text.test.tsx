/// measureText on the GPU test renderer: widths match painted `<text>`.

import { describe, expect, it } from "vitest"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import { Text, View } from "../components.js"
import { measureText } from "../measure-text.js"

const describeNative = hasNativeTestRenderer ? describe : describe.skip

describeNative("measureText", () => {
  it("measures what a <text> in the same font paints", () => {
    const t = createSolidNativeTestRoot()
    const labels = ["i", "Revenue", "A much longer column header"]
    const font = { fontSize: 13, fontWeight: 600 }
    t.render(() => (
      <View style={{ display: "flex", flexDirection: "column", alignItems: "flex-start" }}>
        {labels.map((label) => (
          <Text style={font}>
            {label}
          </Text>
        ))}
      </View>
    ))
    t.getPaintedText()
    const measured = measureText(labels, font)
    for (const [index, label] of labels.entries()) {
      const node = t.findByType("text").find((text) => text.text === label)!
      // Layout rounds the text's box up to whole pixels.
      const [, , width] = t.renderer.getElementBounds(node.id)!
      expect(width).toBe(Math.ceil(measured[index]!))
    }
    expect(measured[0]).toBeLessThan(measured[1]!)
    expect(measured[1]).toBeLessThan(measured[2]!)
  })

  it("follows the font size, and measures the widest line", () => {
    createSolidNativeTestRoot()
    // Weight is covered by the painted comparison above: a font with no bold
    // face, such as the Linux CI default, paints bold at the regular width.
    const [regular, large] = [
      measureText(["Revenue"], { fontSize: 13 })[0]!,
      measureText(["Revenue"], { fontSize: 26 })[0]!,
    ]
    // Not exactly twice: the system font changes its shapes with size.
    expect(large).toBeGreaterThan(regular * 1.8)

    const [short, long] = measureText(["ab", "abcdef"])
    expect(measureText(["ab\nabcdef\r\nabc", "", "\n"])).toEqual([long, 0, 0])
    expect(short).toBeGreaterThan(0)
  })

  it("rejects bad arguments", () => {
    createSolidNativeTestRoot()
    expect(() => measureText("text" as unknown as string[])).toThrow("measureText expects an array of strings")
    expect(() => measureText(["x"], { fontSize: 0 })).toThrow("fontSize must be positive")
  })
})
