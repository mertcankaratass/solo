import { execFile, spawn } from "node:child_process"
import { fileURLToPath } from "node:url"
import { promisify } from "node:util"
import { describe, expect, it } from "vitest"
import { connectStdio } from "../automation.js"

// A packaged app runs in a Worker on macOS. A Worker it starts with
// `?worker&inline` must be in the binary and must run.
describe.skipIf(process.platform !== "darwin")("packaged nested Worker", () => {
  it("starts a Worker from the app Worker and gets its reply", async () => {
    const packager = fileURLToPath(new URL("./fixtures/package-commands.ts", import.meta.url))
    const { stdout } = await promisify(execFile)("bun", [packager, "nested-worker"], { timeout: 30_000 })
    const executable = stdout.match(/^commands-executable:(.+)$/m)?.[1]
    expect(executable).toBeTruthy()
    const child = spawn(executable!, [], { stdio: ["pipe", "pipe", "pipe"] })
    let stderr = ""
    child.stderr.on("data", (chunk) => { stderr += chunk })
    const watchdog = setTimeout(() => child.kill("SIGKILL"), 20_000)
    try {
      const app = await connectStdio({
        write: (chunk) => { child.stdin.write(chunk) },
        feed: (listener) => { child.stdout.on("data", (chunk) => listener(String(chunk))) },
        close: async () => { child.kill() },
      })
      await expect.poll(() => app.getByTestId("reply").textContent(), { timeout: 5_000 }).toBe("reply:42")
    } catch (error) {
      throw new Error(`Nested Worker fixture failed. Native stderr:\n${stderr}`, { cause: error })
    } finally {
      clearTimeout(watchdog)
      child.kill("SIGKILL")
    }
  }, 60_000)
})
