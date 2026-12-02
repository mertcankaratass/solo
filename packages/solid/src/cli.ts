#!/usr/bin/env bun
/// `solo dev [root]`: rebuild the app on every change. On macOS only the app
/// Worker is replaced, keeping GPUI and the window alive; on Linux and Windows
/// a child process runs the app and is replaced under the same supervisor.
/// `solo package [root]`: build and package the app for macOS or Linux.

import { resolve } from "node:path"

const [command, root = "."] = process.argv.slice(2)
if (command === "package") {
  const { packageApp } = await import("./package.js")
  packageApp(root)
} else if (command === "dev") {
  if (process.platform === "darwin") {
    const { enableAppReload, enableWorkerMainThread, runMainLoop } = await import("@solo/native")
    const { appWorkerOptions, usesWorkerMode } = await import("./worker.js")
    if (!usesWorkerMode()) {
      console.error("solo dev supports macOS only for now")
      process.exit(1)
    }
    enableWorkerMainThread()
    enableAppReload()
    new Worker(new URL("./dev.js", import.meta.url).href, {
      ...appWorkerOptions(),
      // Bun extension: readable through node:worker_threads in the Worker.
      workerData: { soloDevRoot: resolve(root) },
    } as WorkerOptions)
    runMainLoop()
  } else if (process.platform === "linux" || process.platform === "win32") {
    const { runLinuxDev } = await import("./dev-linux.js")
    await runLinuxDev(root)
  } else {
    console.error("solo dev supports macOS, Linux and Windows only for now")
    process.exit(1)
  }
} else {
  console.error("Usage: solo <dev|package> [root]")
  process.exit(1)
}
