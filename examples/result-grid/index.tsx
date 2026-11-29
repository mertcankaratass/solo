/**
 * Result grid — entry point. See app.tsx for the application itself.
 *
 * Run: bun run build && bun dist/index.js
 */

import { render } from "@solo/solid"
import { ResultGridApp } from "./app.js"

render(() => <ResultGridApp />, {
  appId: "dev.solo.result-grid",
  title: "Result Grid",
  width: 960,
  height: 640,
})
