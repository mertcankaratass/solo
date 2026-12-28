/// `solo package [root]`: package a Solo app for distribution from its
/// `package.json` metadata.
///
/// - macOS: builds `<Name>.app` and a ULMO-compressed `<Name>.dmg`. Signs
///   with Developer ID + hardened runtime when `SOLO_SIGN_IDENTITY` (or
///   `APPLE_SIGN_IDENTITY`) is set, and notarizes + staples the `.dmg` when
///   notarytool credentials are present; otherwise signs ad hoc.
/// - Linux: compiles the single-file executable with a freedesktop `.desktop`
///   entry and optional icon into `<slug>-<version>-linux-<arch>.tar.gz`.

import { execFileSync } from "node:child_process"
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs"
import { createRequire } from "node:module"
import { basename, dirname, extname, join, resolve } from "node:path"

// Reverse-DNS identifier, matching `vite.ts` and `app.ts`.
const IDENTIFIER = /^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/
// RFC 3986 scheme name (no `://`), matching `docs/deep-links.md`.
const URL_SCHEME = /^[A-Za-z][A-Za-z0-9+.-]*$/

export interface PackageIcons {
  macos: string | null
  linux: string | null
}

export interface PackageConfig {
  root: string
  name: string
  slug: string
  identifier: string
  version: string
  description: string | null
  icon: PackageIcons
  urlSchemes: string[]
  categories: string[]
}

/**
 * Default entitlements for Developer ID + hardened runtime macOS builds.
 * Bun's JavaScriptCore falls back to interpreter-only execution (~9x slower)
 * under `--options runtime` unless JIT memory is allowed. The compiled app
 * also unpacks and loads the ad-hoc signed `@solo/native` addon, which library
 * validation refuses because it isn't signed by the app's team.
 */
export const DEFAULT_MACOS_ENTITLEMENTS = [
  '<?xml version="1.0" encoding="UTF-8"?>',
  '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
  '<plist version="1.0">',
  "<dict>",
  "  <key>com.apple.security.cs.allow-jit</key>",
  "  <true/>",
  "  <key>com.apple.security.cs.allow-unsigned-executable-memory</key>",
  "  <true/>",
  "  <key>com.apple.security.cs.disable-library-validation</key>",
  "  <true/>",
  "</dict>",
  "</plist>",
  "",
].join("\n")

export interface PackageCommand {
  command: string
  args: string[]
  cwd: string
}

export interface PackageAppOptions {
  platform?: NodeJS.Platform
  arch?: string
  env?: NodeJS.ProcessEnv
  exec?: (command: string, args: string[], cwd: string) => void
  symlink?: (target: string, path: string) => void
  log?: (message: string) => void
  /** Override locating the macOS context-menu helper binary (for tests). */
  contextMenuHelper?: string | null
}

export interface PackageResult {
  platform: "darwin" | "linux"
  artifacts: string[]
}

interface PackageManifest {
  name?: unknown
  version?: unknown
  description?: unknown
  solo?: {
    name?: unknown
    identifier?: unknown
    version?: unknown
    icon?: unknown
    urlSchemes?: unknown
    categories?: unknown
  }
}

function escapeXml(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;")
}

function unscopedName(raw: string): string {
  const slash = raw.indexOf("/")
  return raw.startsWith("@") && slash !== -1 ? raw.slice(slash + 1) : raw
}

function slugify(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "") || "app"
}

/** Read and validate packaging metadata from `<root>/package.json`. */
export function readPackageConfig(rootDir: string): PackageConfig {
  const root = resolve(rootDir)
  const manifestPath = join(root, "package.json")
  if (!existsSync(manifestPath)) {
    throw new Error(`No package.json found in ${root}`)
  }
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as PackageManifest
  const solo = manifest.solo ?? {}

  const identifier = solo.identifier
  if (typeof identifier !== "string" || !IDENTIFIER.test(identifier)) {
    throw new Error(
      `${manifestPath}: solo.identifier must be a reverse-DNS name such as "com.example.app", got ${JSON.stringify(identifier)}`,
    )
  }

  const rawName =
    typeof solo.name === "string" && solo.name.trim().length > 0
      ? solo.name.trim()
      : typeof manifest.name === "string" && manifest.name.trim().length > 0
        ? unscopedName(manifest.name.trim())
        : ""
  if (!rawName || rawName.includes("/") || rawName.includes("\\") || rawName.includes("..")) {
    throw new Error(
      `${manifestPath}: app name must be a non-empty filename without path separators, got ${JSON.stringify(rawName)}`,
    )
  }

  const version =
    typeof solo.version === "string" && solo.version.trim().length > 0
      ? solo.version.trim()
      : typeof manifest.version === "string" && manifest.version.trim().length > 0
        ? manifest.version.trim()
        : "0.0.0"

  const description =
    typeof manifest.description === "string" && manifest.description.trim().length > 0
      ? manifest.description.trim()
      : null

  const resolveIconPath = (raw: unknown, field: string): string => {
    if (typeof raw !== "string" || raw.trim().length === 0) {
      throw new Error(`${manifestPath}: ${field} must be a non-empty path`)
    }
    const resolvedIcon = resolve(root, raw)
    if (!existsSync(resolvedIcon)) {
      throw new Error(`${manifestPath}: ${field} file not found: ${resolvedIcon}`)
    }
    return resolvedIcon
  }

  let icon: PackageIcons = { macos: null, linux: null }
  if (solo.icon !== undefined && solo.icon !== null) {
    if (typeof solo.icon === "string") {
      const resolvedIcon = resolveIconPath(solo.icon, "solo.icon")
      icon = { macos: resolvedIcon, linux: resolvedIcon }
    } else if (typeof solo.icon === "object" && !Array.isArray(solo.icon)) {
      const rawIcons = solo.icon as Record<string, unknown>
      for (const key of Object.keys(rawIcons)) {
        if (key !== "macos" && key !== "linux") {
          throw new Error(
            `${manifestPath}: solo.icon object only supports "macos" and "linux" keys, got ${JSON.stringify(key)}`,
          )
        }
      }
      icon = {
        macos:
          rawIcons.macos !== undefined && rawIcons.macos !== null
            ? resolveIconPath(rawIcons.macos, "solo.icon.macos")
            : null,
        linux:
          rawIcons.linux !== undefined && rawIcons.linux !== null
            ? resolveIconPath(rawIcons.linux, "solo.icon.linux")
            : null,
      }
    } else {
      throw new Error(`${manifestPath}: solo.icon must be a path or { macos?, linux? } object`)
    }
  }

  const urlSchemes: string[] = []
  if (solo.urlSchemes !== undefined) {
    if (!Array.isArray(solo.urlSchemes)) {
      throw new Error(`${manifestPath}: solo.urlSchemes must be an array of scheme names`)
    }
    for (const scheme of solo.urlSchemes) {
      if (typeof scheme !== "string" || !URL_SCHEME.test(scheme)) {
        throw new Error(
          `${manifestPath}: solo.urlSchemes entry must be a valid scheme without "://", got ${JSON.stringify(scheme)}`,
        )
      }
      urlSchemes.push(scheme)
    }
  }

  let categories = ["Utility"]
  if (solo.categories !== undefined) {
    if (
      !Array.isArray(solo.categories) ||
      solo.categories.length === 0 ||
      solo.categories.some((c) => typeof c !== "string" || c.trim().length === 0)
    ) {
      throw new Error(`${manifestPath}: solo.categories must be a non-empty array of strings`)
    }
    categories = solo.categories.map((c) => c.trim())
  }

  return {
    root,
    name: rawName,
    slug: slugify(rawName),
    identifier,
    version,
    description,
    icon,
    urlSchemes,
    categories,
  }
}

export interface InfoPlistOptions {
  name: string
  executable: string
  identifier: string
  version: string
  iconFile?: string | null
  urlSchemes?: string[]
}

/** Generate a macOS `Contents/Info.plist` XML document. */
export function formatInfoPlist(opts: InfoPlistOptions): string {
  const lines = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "https://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0"><dict>',
    `<key>CFBundleExecutable</key><string>${escapeXml(opts.executable)}</string>`,
    `<key>CFBundleIdentifier</key><string>${escapeXml(opts.identifier)}</string>`,
    `<key>CFBundleName</key><string>${escapeXml(opts.name)}</string>`,
    "<key>CFBundlePackageType</key><string>APPL</string>",
    `<key>CFBundleShortVersionString</key><string>${escapeXml(opts.version)}</string>`,
    `<key>CFBundleVersion</key><string>${escapeXml(opts.version)}</string>`,
    "<key>NSHighResolutionCapable</key><true/>",
  ]
  if (opts.iconFile) {
    lines.push(`<key>CFBundleIconFile</key><string>${escapeXml(opts.iconFile)}</string>`)
  }
  if (opts.urlSchemes && opts.urlSchemes.length > 0) {
    const schemesXml = opts.urlSchemes.map((s) => `<string>${escapeXml(s)}</string>`).join("")
    lines.push(
      "<key>CFBundleURLTypes</key><array><dict>",
      `<key>CFBundleURLName</key><string>${escapeXml(opts.identifier)}</string>`,
      `<key>CFBundleURLSchemes</key><array>${schemesXml}</array>`,
      "</dict></array>",
    )
  }
  lines.push("</dict></plist>")
  return `${lines.join("\n")}\n`
}

export interface DesktopEntryOptions {
  name: string
  executable: string
  identifier: string
  description?: string | null
  hasIcon?: boolean
  categories?: string[]
  urlSchemes?: string[]
}

/** Generate a freedesktop `.desktop` entry for Linux installations. */
export function formatDesktopEntry(opts: DesktopEntryOptions): string {
  const execLine =
    opts.urlSchemes && opts.urlSchemes.length > 0 ? `${opts.executable} %u` : opts.executable
  const categories = opts.categories && opts.categories.length > 0 ? opts.categories : ["Utility"]
  const lines = [
    "[Desktop Entry]",
    "Type=Application",
    `Name=${opts.name}`,
  ]
  if (opts.description) {
    lines.push(`Comment=${opts.description}`)
  }
  lines.push(`Exec=${execLine}`)
  if (opts.hasIcon) {
    lines.push(`Icon=${opts.identifier}`)
  }
  lines.push("Terminal=false")
  lines.push(`Categories=${categories.join(";")};`)
  lines.push(`StartupWMClass=${opts.identifier}`)
  if (opts.urlSchemes && opts.urlSchemes.length > 0) {
    const mimes = opts.urlSchemes.map((s) => `x-scheme-handler/${s}`).join(";")
    lines.push(`MimeType=${mimes};`)
  }
  return `${lines.join("\n")}\n`
}

/** Resolve `xcrun notarytool submit` credential flags from the environment, or null. */
export function resolveNotarizationArgs(env: NodeJS.ProcessEnv): string[] | null {
  const profile = env.SOLO_NOTARY_PROFILE?.trim()
  if (profile) {
    return ["--keychain-profile", profile]
  }
  const appleId = env.APPLE_ID?.trim()
  const teamId = env.APPLE_TEAM_ID?.trim()
  const password = env.APPLE_APP_SPECIFIC_PASSWORD?.trim()
  if (appleId && teamId && password) {
    return ["--apple-id", appleId, "--team-id", teamId, "--password", password]
  }
  const apiKey = env.APPLE_API_KEY?.trim()
  const apiKeyId = env.APPLE_API_KEY_ID?.trim()
  const apiIssuer = env.APPLE_API_ISSUER?.trim()
  if (apiKey && apiKeyId && apiIssuer) {
    return ["--key", apiKey, "--key-id", apiKeyId, "--issuer", apiIssuer]
  }
  return null
}

function findContextMenuHelper(arch: string): string | null {
  try {
    const req = createRequire(import.meta.url)
    const nativeEntry = req.resolve("@solo/native")
    const helper = join(dirname(nativeEntry), `solo-context-menu.darwin-${arch}`)
    return existsSync(helper) ? helper : null
  } catch {
    return null
  }
}

function formatSizeMb(path: string): string {
  if (!existsSync(path)) return "0.0 MB"
  return `${(statSync(path).size / 1024 / 1024).toFixed(1)} MB`
}

function packageMacos(
  config: PackageConfig,
  arch: string,
  env: NodeJS.ProcessEnv,
  exec: (command: string, args: string[], cwd: string) => void,
  symlink: (target: string, path: string) => void,
  log: (message: string) => void,
  helperOverride: string | null | undefined,
): PackageResult {
  const dist = join(config.root, "dist")
  const bundle = join(dist, `${config.name}.app`)
  const executable = join(bundle, "Contents", "MacOS", config.name)
  const resources = join(bundle, "Contents", "Resources")
  const dmg = join(dist, `${config.name}.dmg`)

  log("[package] vite build")
  exec("bun", ["run", "build"], config.root)

  log("[package] bun build --compile")
  rmSync(bundle, { recursive: true, force: true })
  mkdirSync(dirname(executable), { recursive: true })
  // index.js is the bootstrap; the app runs in a Worker from index.app.js, and
  // Bun embeds a Worker only when it is listed as an entrypoint.
  exec(
    "bun",
    ["build", "dist/index.js", "dist/index.app.js", "--compile", "--trim", "--minify", "--outfile", executable],
    config.root,
  )

  let iconFile: string | null = null
  if (config.icon.macos) {
    mkdirSync(resources, { recursive: true })
    iconFile = basename(config.icon.macos)
    copyFileSync(config.icon.macos, join(resources, iconFile))
  }

  let bundledHelper: string | null = null
  const helperPath = helperOverride !== undefined ? helperOverride : findContextMenuHelper(arch)
  if (helperPath && existsSync(helperPath)) {
    mkdirSync(resources, { recursive: true })
    bundledHelper = join(resources, basename(helperPath))
    copyFileSync(helperPath, bundledHelper)
    chmodSync(bundledHelper, 0o755)
  }

  writeFileSync(
    join(bundle, "Contents", "Info.plist"),
    formatInfoPlist({
      name: config.name,
      executable: config.name,
      identifier: config.identifier,
      version: config.version,
      iconFile,
      urlSchemes: config.urlSchemes,
    }),
  )

  const identity = env.SOLO_SIGN_IDENTITY?.trim() || env.APPLE_SIGN_IDENTITY?.trim() || ""
  const customEntitlements = env.SOLO_ENTITLEMENTS?.trim() || ""
  if (identity) {
    log(`[package] codesign (${identity})`)
    const baseArgs = ["--force", "--options", "runtime", "--timestamp", "--sign", identity]
    if (bundledHelper) {
      // The context-menu helper needs no JIT, so sign it without JIT entitlements.
      exec("/usr/bin/codesign", [...baseArgs, bundledHelper], config.root)
    }
    let entitlementsPath = customEntitlements
    let tempEntitlements: string | null = null
    if (!entitlementsPath) {
      tempEntitlements = join(dist, ".solo-entitlements.plist")
      writeFileSync(tempEntitlements, DEFAULT_MACOS_ENTITLEMENTS)
      entitlementsPath = tempEntitlements
    }
    try {
      // Sign the app bundle (main executable) without `--deep` so the helper's
      // signature is preserved without inheriting the JIT entitlements.
      exec(
        "/usr/bin/codesign",
        [...baseArgs, "--entitlements", entitlementsPath, bundle],
        config.root,
      )
    } finally {
      if (tempEntitlements) {
        rmSync(tempEntitlements, { force: true })
      }
    }
  } else {
    log("[package] codesign (ad-hoc)")
    exec("/usr/bin/codesign", ["--force", "--deep", "--sign", "-", bundle], config.root)
  }
  log(`[package] ${bundle} (executable ${formatSizeMb(executable)})`)

  log("[package] hdiutil create -format ULMO")
  const staging = join(dist, "dmg")
  rmSync(staging, { recursive: true, force: true })
  mkdirSync(staging, { recursive: true })
  try {
    exec("ditto", [bundle, join(staging, `${config.name}.app`)], config.root)
    symlink("/Applications", join(staging, "Applications"))
    // hdiutil sizes an APFS image too small for the executable ("No space left
    // on device" on macOS 15), so ask for HFS+.
    exec(
      "hdiutil",
      ["create", "-quiet", "-volname", config.name, "-srcfolder", staging, "-fs", "HFS+", "-format", "ULMO", "-ov", dmg],
      config.root,
    )
  } finally {
    rmSync(staging, { recursive: true, force: true })
  }

  if (identity) {
    exec("/usr/bin/codesign", ["--force", "--timestamp", "--sign", identity, dmg], config.root)
    const notaryArgs = resolveNotarizationArgs(env)
    if (notaryArgs) {
      log("[package] xcrun notarytool submit")
      exec("xcrun", ["notarytool", "submit", dmg, ...notaryArgs, "--wait"], config.root)
      log("[package] xcrun stapler staple")
      exec("xcrun", ["stapler", "staple", dmg], config.root)
    }
  }
  log(`[package] ${dmg} (${formatSizeMb(dmg)})`)

  return { platform: "darwin", artifacts: [bundle, dmg] }
}

function packageLinux(
  config: PackageConfig,
  arch: string,
  exec: (command: string, args: string[], cwd: string) => void,
  log: (message: string) => void,
): PackageResult {
  const dist = join(config.root, "dist")
  const folderName = `${config.slug}-${config.version}-linux-${arch}`
  const stagingRoot = join(dist, ".solo-package-staging")
  const stageDir = join(stagingRoot, folderName)
  const binDir = join(stageDir, "bin")
  const appsDir = join(stageDir, "share", "applications")
  const executable = join(binDir, config.slug)
  const archive = join(dist, `${folderName}.tar.gz`)

  log("[package] vite build")
  exec("bun", ["run", "build"], config.root)

  rmSync(stagingRoot, { recursive: true, force: true })
  mkdirSync(binDir, { recursive: true })
  mkdirSync(appsDir, { recursive: true })

  try {
    log("[package] bun build --compile")
    exec("bun", ["build", "dist/index.js", "--compile", "--trim", "--minify", "--outfile", executable], config.root)

    let hasIcon = false
    if (config.icon.linux) {
      const ext = extname(config.icon.linux).toLowerCase()
      if (ext !== ".png" && ext !== ".svg") {
        throw new Error(
          `Linux icons must be .png or .svg (got ${basename(config.icon.linux)}). Use solo.icon: { macos, linux } to configure separate icons per platform.`,
        )
      }
      const sizeDir = ext === ".svg" ? "scalable" : "256x256"
      const iconsDir = join(stageDir, "share", "icons", "hicolor", sizeDir, "apps")
      mkdirSync(iconsDir, { recursive: true })
      copyFileSync(config.icon.linux, join(iconsDir, `${config.identifier}${ext}`))
      hasIcon = true
    }

    writeFileSync(
      join(appsDir, `${config.identifier}.desktop`),
      formatDesktopEntry({
        name: config.name,
        executable: config.slug,
        identifier: config.identifier,
        description: config.description,
        hasIcon,
        categories: config.categories,
        urlSchemes: config.urlSchemes,
      }),
    )

    log(`[package] tar -czf ${archive}`)
    exec("tar", ["-czf", archive, "-C", stagingRoot, folderName], config.root)
  } finally {
    rmSync(stagingRoot, { recursive: true, force: true })
  }

  log(`[package] ${archive} (${formatSizeMb(archive)})`)
  return { platform: "linux", artifacts: [archive] }
}

/** Build and package the Solo app in `rootDir` for the current (or overridden) OS. */
export function packageApp(rootDir = ".", options: PackageAppOptions = {}): PackageResult {
  const platform = options.platform ?? process.platform
  const arch = options.arch ?? process.arch
  const env = options.env ?? process.env
  const exec =
    options.exec ??
    ((command, args, cwd) => {
      execFileSync(command, args, { cwd, stdio: "inherit" })
    })
  const symlink = options.symlink ?? ((target, path) => symlinkSync(target, path))
  const log = options.log ?? ((message) => console.log(message))

  const config = readPackageConfig(rootDir)

  if (platform === "darwin") {
    return packageMacos(config, arch, env, exec, symlink, log, options.contextMenuHelper)
  }
  if (platform === "linux") {
    return packageLinux(config, arch, exec, log)
  }
  throw new Error(`solo package supports macOS and Linux (current platform: ${platform})`)
}
