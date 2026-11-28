/// Opt-in timing of the native textarea on large documents. Not a pass/fail
/// test: run with SOLO_EDITOR_BENCH=1 and read the printed numbers.

import fs from "fs"
import { describe, it } from "vitest"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"
import type { TextareaController, TextHighlight } from "../textarea.js"
import { View } from "../components.js"

const run = hasNativeTestRenderer && process.env.SOLO_EDITOR_BENCH === "1"
const describeBench = run ? describe : describe.skip

const REPS = Number(process.env.SOLO_EDITOR_BENCH_REPS ?? 15)

// SOLO_EDITOR_BENCH_DOC=minified: one line with no breaks, like minified JSON.
const MINIFIED = process.env.SOLO_EDITOR_BENCH_DOC === "minified"
const LINE = MINIFIED
  ? '{"id":12345,"name":"click","payload":{"x":1}},'
  : "INSERT INTO events (id, name, payload) VALUES (12345, 'click', '{\"x\":1}');\n"
// A move that stays on the line in either document.
const MOVE = MINIFIED ? "left" : "up"
// SOLO_EDITOR_BENCH_HIGHLIGHT=1: highlight every token, then re-highlight
// the edited line after each keystroke, as an app's highlighter would.
const HIGHLIGHT = process.env.SOLO_EDITOR_BENCH_HIGHLIGHT === "1"
const TOKENS = /\b(INSERT|INTO|VALUES)\b|\d+|'[^']*'|"[^"]*"/g

function highlights(text: string): TextHighlight[] {
  return Array.from(text.matchAll(TOKENS), (match) => ({
    start: match.index,
    end: match.index + match[0].length,
    token: match[1] ? "keyword" : /^\d/.test(match[0]) ? "number" : "string",
  }))
}

function document(bytes: number): string {
  return LINE.repeat(Math.ceil(bytes / LINE.length))
}

function median(values: number[]): number {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.floor(sorted.length / 2)]!
}

describeBench("textarea on large documents", () => {
  const sizes = (process.env.SOLO_EDITOR_BENCH_SIZES ?? "100000,1000000,10000000")
    .split(",")
    .map(Number)

  for (const bytes of sizes) {
    it(`${bytes} bytes`, { timeout: 600_000 }, () => {
      const testRoot = createSolidNativeTestRoot()
      const text = document(bytes)
      let controller!: TextareaController
      let started = performance.now()
      testRoot.render(() => (
        <View style={{ width: 800, height: 600 }}>
          <textarea
            value={text}
            minRows={30}
            maxRows={30}
            style={{ width: 700 }}
            ref={(c: TextareaController) => (controller = c)}
            onChange={() => {}}
          />
        </View>
      ))
      testRoot.renderer.flush()
      const mount = performance.now() - started
      const id = testRoot.findByType("textarea")[0]!.id

      let highlighting = ""
      if (HIGHLIGHT) {
        const spans = highlights(text)
        started = performance.now()
        controller.setHighlights(controller.revision(), spans)
        testRoot.renderer.flush()
        highlighting = `, highlight ${spans.length} spans ${(performance.now() - started).toFixed(0)} ms`
      }

      // Caret to the end, then type: each keystroke is an edit plus a frame.
      const end = controller.getText().length
      controller.setSelections([{ anchor: end, head: end }], { reveal: true })
      testRoot.renderer.flush()
      const typing: number[] = []
      for (let i = 0; i < REPS; i++) {
        started = performance.now()
        testRoot.nativeSimulateKeystrokes(id, "x")
        if (HIGHLIGHT) {
          // The typed text, on the line after the document's last newline.
          const line = { start: end, end: end + i + 1 }
          controller.setHighlights(controller.revision(), [{ ...line, token: "variable" }], { range: line })
          testRoot.renderer.flush()
        }
        typing.push(performance.now() - started)
      }

      // Caret moves without edits: a frame each.
      const moving: number[] = []
      for (let i = 0; i < REPS; i++) {
        started = performance.now()
        testRoot.nativeSimulateKeystrokes(id, MOVE)
        moving.push(performance.now() - started)
      }

      // Jump to the middle of the document.
      const middle = Math.floor(end / 2)
      started = performance.now()
      controller.setSelections([{ anchor: middle, head: middle }], { reveal: true })
      testRoot.renderer.flush()
      const jump = performance.now() - started

      // Straight to stderr: vitest swallows console output from passing tests.
      fs.writeSync(
        2,
        `[bench] ${bytes} bytes (${text.split("\n").length} lines): mount ${mount.toFixed(0)} ms, ` +
          `keystroke median ${median(typing).toFixed(1)} ms (max ${Math.max(...typing).toFixed(1)}), ` +
          `caret move median ${median(moving).toFixed(1)} ms, jump to middle ${jump.toFixed(1)} ms${highlighting}\n`
      )
      testRoot.unmount()
    })
  }
})
