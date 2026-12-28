// Package the tasks app via `solo package`.
// Kept as a thin wrapper so `bun package.mts` continues to work alongside `bun run package`.
import { execFileSync } from "node:child_process"
import { dirname } from "node:path"
import { fileURLToPath } from "node:url"

const root = dirname(fileURLToPath(import.meta.url))
execFileSync("bunx", ["solo", "package", root], { cwd: root, stdio: "inherit" })
