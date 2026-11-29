/**
 * Solo Canvas Chart
 *
 * A live line chart drawn with `<canvas>`. The chart is a list of draw
 * commands computed from a signal; each new sample replaces the list, which
 * reaches native code as one `setCustomProp` and repaints on the next frame.
 *
 * Run:
 *   bun run build && bun dist/index.js   (or: bun run start)
 */

import { createMemo, createSignal, onCleanup } from "solid-js"
import { render, Text, View } from "@solo/solid"
import type { CanvasCommand } from "@solo/solid"

const WIDTH = 640
const HEIGHT = 320
const PAD = { left: 48, right: 16, top: 16, bottom: 32 }
const SAMPLES = 40
const MAX = 100

function nextValue(previous: number): number {
  return Math.min(MAX, Math.max(0, previous + (Math.random() - 0.5) * 20))
}

function chartCommands(values: readonly number[]): CanvasCommand[] {
  const plotWidth = WIDTH - PAD.left - PAD.right
  const plotHeight = HEIGHT - PAD.top - PAD.bottom
  const x = (i: number) => PAD.left + (i / (SAMPLES - 1)) * plotWidth
  const y = (v: number) => PAD.top + (1 - v / MAX) * plotHeight

  const commands: CanvasCommand[] = [
    { op: "rect", x: 0, y: 0, width: WIDTH, height: HEIGHT, radius: 8, fill: "#181825" },
  ]

  // Horizontal grid lines with value labels.
  for (let v = 0; v <= MAX; v += 25) {
    commands.push(
      { op: "line", x1: PAD.left, y1: y(v), x2: WIDTH - PAD.right, y2: y(v), stroke: "#313244", dash: [4, 4] },
      { op: "text", x: PAD.left - 8, y: y(v), text: String(v), color: "#7f849c", fontSize: 11, align: "end", baseline: "middle" },
    )
  }

  if (values.length > 1) {
    const points = values.map((v, i) => `${x(i)} ${y(v)}`)
    const line = `M${points.join(" L")}`
    // Area under the line, then the line itself.
    commands.push(
      { op: "path", d: `${line} L${x(values.length - 1)} ${y(0)} L${x(0)} ${y(0)} Z`, fill: "#89b4fa33" },
      { op: "path", d: line, stroke: "#89b4fa", lineWidth: 2 },
    )
  }

  const last = values.length - 1
  if (last >= 0) {
    commands.push(
      { op: "circle", cx: x(last), cy: y(values[last]!), r: 4, fill: "#f5c2e7" },
      { op: "text", x: x(last) - 8, y: y(values[last]!) - 8, text: values[last]!.toFixed(1), color: "#f5c2e7", fontSize: 12, align: "end", baseline: "bottom" },
    )
  }

  commands.push({ op: "text", x: WIDTH / 2, y: HEIGHT - 8, text: "last 40 samples", color: "#7f849c", fontSize: 11, align: "center", baseline: "bottom" })
  return commands
}

function Chart() {
  const [values, setValues] = createSignal<number[]>([50])
  const timer = setInterval(() => {
    setValues((current) => [...current, nextValue(current[current.length - 1]!)].slice(-SAMPLES))
  }, 500)
  onCleanup(() => clearInterval(timer))

  const commands = createMemo(() => chartCommands(values()))
  return <canvas commands={commands()} style={{ width: WIDTH, height: HEIGHT }} testId="chart" />
}

render(
  () => (
    <View
      style={{
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        gap: 12,
        width: "100%",
        height: "100%",
        backgroundColor: "#11111b",
      }}
    >
      <Text style={{ fontSize: 18, fontWeight: "bold", color: "#cdd6f4" }}>Random walk</Text>
      <Chart />
    </View>
  ),
  { title: "Solo Canvas Chart", width: 720, height: 420 }
)
