import { describe, expect, it } from "vitest"
import { selectFiles, selectSavePath } from "@solo/solid"
import { createSolidNativeTestRoot, hasNativeTestRenderer } from "../testing.js"

describe.skipIf(!hasNativeTestRenderer)("native file dialogs", () => {
  // The headless test renderer on Linux and Windows uses GPUI's TestPlatform,
  // which has no portal or OS file-dialog responder, so a prompt queues
  // forever instead of resolving. Linux and Windows dialogs are exercised by
  // live-app automation suites (#91).
  it.skipIf(process.platform !== "darwin")("exposes asynchronous cancellation through the GPU-backed renderer", async () => {
    const root = createSolidNativeTestRoot()
    try {
      root.render(() => null)
      await expect(selectFiles({ multiple: true, prompt: "Import" })).resolves.toBeNull()
      await expect(selectFiles({ directories: true, prompt: "Scan" })).resolves.toBeNull()
      await expect(selectSavePath({ suggestedName: "Notes 世界.md", initialDirectory: "/tmp" })).resolves.toBeNull()
    } finally {
      root.unmount()
    }
  })
})
