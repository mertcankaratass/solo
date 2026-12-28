import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterEach, describe, expect, it } from "vitest"
import {
  DEFAULT_MACOS_ENTITLEMENTS,
  formatDesktopEntry,
  formatInfoPlist,
  packageApp,
  readPackageConfig,
  resolveNotarizationArgs,
  type PackageCommand,
} from "../package.js"

const tempDirs: string[] = []

function makeProject(manifest: Record<string, unknown>, files: Record<string, string | Buffer> = {}): string {
  const dir = mkdtempSync(join(tmpdir(), "solo-package-test-"))
  tempDirs.push(dir)
  writeFileSync(join(dir, "package.json"), JSON.stringify(manifest, null, 2))
  for (const [rel, content] of Object.entries(files)) {
    const full = join(dir, rel)
    mkdirSync(join(full, ".."), { recursive: true })
    writeFileSync(full, content)
  }
  return dir
}

afterEach(() => {
  for (const dir of tempDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true })
  }
})

describe("readPackageConfig", () => {
  it("reads name, identifier, version, icon, urlSchemes and categories from package.json", () => {
    const root = makeProject(
      {
        name: "@acme/tasks",
        version: "1.2.3",
        description: "Task manager",
        solo: {
          name: "Tasks",
          identifier: "dev.solo.tasks",
          icon: "assets/icon.icns",
          urlSchemes: ["solo-tasks", "tasks-open"],
          categories: ["Office", "Utility"],
        },
      },
      { "assets/icon.icns": "icns-bytes" },
    )

    expect(readPackageConfig(root)).toEqual({
      root,
      name: "Tasks",
      slug: "tasks",
      identifier: "dev.solo.tasks",
      version: "1.2.3",
      description: "Task manager",
      icon: {
        macos: join(root, "assets", "icon.icns"),
        linux: join(root, "assets", "icon.icns"),
      },
      urlSchemes: ["solo-tasks", "tasks-open"],
      categories: ["Office", "Utility"],
    })
  })

  it("falls back to unscoped package.json name and default version/categories", () => {
    const root = makeProject({
      name: "@acme/notes",
      solo: { identifier: "com.acme.notes" },
    })

    const config = readPackageConfig(root)
    expect(config.name).toBe("notes")
    expect(config.slug).toBe("notes")
    expect(config.version).toBe("0.0.0")
    expect(config.categories).toEqual(["Utility"])
    expect(config.urlSchemes).toEqual([])
    expect(config.icon).toEqual({ macos: null, linux: null })
  })

  it("supports per-platform solo.icon objects and rejects unknown keys", () => {
    const root = makeProject(
      {
        name: "tasks",
        solo: {
          identifier: "dev.solo.tasks",
          icon: { macos: "assets/icon.icns", linux: "assets/icon.png" },
        },
      },
      { "assets/icon.icns": "icns", "assets/icon.png": "png" },
    )

    expect(readPackageConfig(root).icon).toEqual({
      macos: join(root, "assets", "icon.icns"),
      linux: join(root, "assets", "icon.png"),
    })

    const badKey = makeProject({
      name: "tasks",
      solo: { identifier: "dev.solo.tasks", icon: { windows: "icon.ico" } },
    })
    expect(() => readPackageConfig(badKey)).toThrow(/solo\.icon/)
  })

  it("rejects missing or invalid solo.identifier, invalid urlSchemes, and missing icon", () => {
    const noId = makeProject({ name: "app" })
    expect(() => readPackageConfig(noId)).toThrow(/solo\.identifier/)

    const badId = makeProject({ name: "app", solo: { identifier: "not valid" } })
    expect(() => readPackageConfig(badId)).toThrow(/solo\.identifier/)

    const badScheme = makeProject({
      name: "app",
      solo: { identifier: "com.example.app", urlSchemes: ["bad://scheme"] },
    })
    expect(() => readPackageConfig(badScheme)).toThrow(/urlSchemes/)

    const missingIcon = makeProject({
      name: "app",
      solo: { identifier: "com.example.app", icon: "missing.icns" },
    })
    expect(() => readPackageConfig(missingIcon)).toThrow(/icon/)
  })
})

describe("formatInfoPlist", () => {
  it("renders Info.plist with version, escaped strings, icon and URL schemes", () => {
    const plist = formatInfoPlist({
      name: "Notes & Tasks",
      executable: "Notes & Tasks",
      identifier: "dev.solo.tasks",
      version: "2.1.0",
      iconFile: "icon.icns",
      urlSchemes: ["solo-tasks"],
    })

    expect(plist).toContain("<key>CFBundleName</key><string>Notes &amp; Tasks</string>")
    expect(plist).toContain("<key>CFBundleIdentifier</key><string>dev.solo.tasks</string>")
    expect(plist).toContain("<key>CFBundleShortVersionString</key><string>2.1.0</string>")
    expect(plist).toContain("<key>CFBundleVersion</key><string>2.1.0</string>")
    expect(plist).toContain("<key>CFBundleIconFile</key><string>icon.icns</string>")
    expect(plist).toContain("<key>CFBundleURLTypes</key>")
    expect(plist).toContain("<key>CFBundleURLName</key><string>dev.solo.tasks</string>")
    expect(plist).toContain("<string>solo-tasks</string>")
    expect(plist).toContain("<key>NSHighResolutionCapable</key><true/>")
  })
})

describe("formatDesktopEntry", () => {
  it("renders a freedesktop .desktop entry with StartupWMClass, icon and URL scheme MIME types", () => {
    const entry = formatDesktopEntry({
      name: "Solo Tasks",
      executable: "tasks",
      identifier: "dev.solo.tasks",
      description: "Dogfood task manager",
      hasIcon: true,
      categories: ["Utility", "Office"],
      urlSchemes: ["solo-tasks"],
    })

    expect(entry).toContain("[Desktop Entry]")
    expect(entry).toContain("Type=Application")
    expect(entry).toContain("Name=Solo Tasks")
    expect(entry).toContain("Comment=Dogfood task manager")
    expect(entry).toContain("Exec=tasks %u")
    expect(entry).toContain("Icon=dev.solo.tasks")
    expect(entry).toContain("Categories=Utility;Office;")
    expect(entry).toContain("StartupWMClass=dev.solo.tasks")
    expect(entry).toContain("MimeType=x-scheme-handler/solo-tasks;")
  })
})

describe("resolveNotarizationArgs", () => {
  it("supports keychain profile, Apple ID, and App Store Connect API key credentials", () => {
    expect(resolveNotarizationArgs({ SOLO_NOTARY_PROFILE: "solo-notary" })).toEqual([
      "--keychain-profile",
      "solo-notary",
    ])
    expect(
      resolveNotarizationArgs({
        APPLE_ID: "dev@example.com",
        APPLE_TEAM_ID: "TEAM123456",
        APPLE_APP_SPECIFIC_PASSWORD: "secret",
      }),
    ).toEqual([
      "--apple-id",
      "dev@example.com",
      "--team-id",
      "TEAM123456",
      "--password",
      "secret",
    ])
    expect(
      resolveNotarizationArgs({
        APPLE_API_KEY: "/path/AuthKey.p8",
        APPLE_API_KEY_ID: "KEY123",
        APPLE_API_ISSUER: "ISSUER-UUID",
      }),
    ).toEqual([
      "--key",
      "/path/AuthKey.p8",
      "--key-id",
      "KEY123",
      "--issuer",
      "ISSUER-UUID",
    ])
    expect(resolveNotarizationArgs({})).toBeNull()
  })
})

describe("packageApp", () => {
  it("builds a macOS .app and ULMO .dmg with ad-hoc signing when no credentials are set", () => {
    const root = makeProject(
      {
        name: "tasks",
        version: "0.4.0",
        solo: {
          name: "Tasks",
          identifier: "dev.solo.tasks",
          icon: "icon.icns",
          urlSchemes: ["solo-tasks"],
        },
      },
      { "icon.icns": "fake-icns" },
    )

    const calls: PackageCommand[] = []
    const result = packageApp(root, {
      platform: "darwin",
      arch: "arm64",
      env: {},
      exec: (command, args, cwd) => {
        calls.push({ command, args, cwd })
        if (command === "bun" && args[0] === "build") {
          const outIdx = args.indexOf("--outfile")
          if (outIdx >= 0) writeFileSync(args[outIdx + 1]!, "binary")
        }
        if (command === "hdiutil") {
          const ovIdx = args.indexOf("-ov")
          if (ovIdx >= 0) writeFileSync(args[ovIdx + 1]!, "dmg")
        }
      },
      symlink: () => {},
      log: () => {},
    })

    expect(result.platform).toBe("darwin")
    expect(result.artifacts).toEqual([
      join(root, "dist", "Tasks.app"),
      join(root, "dist", "Tasks.dmg"),
    ])

    // Info.plist and icon were placed in the bundle.
    const plist = readFileSync(join(root, "dist", "Tasks.app", "Contents", "Info.plist"), "utf8")
    expect(plist).toContain("<key>CFBundleIdentifier</key><string>dev.solo.tasks</string>")
    expect(plist).toContain("<key>CFBundleIconFile</key><string>icon.icns</string>")
    expect(plist).toContain("<string>solo-tasks</string>")
    expect(existsSync(join(root, "dist", "Tasks.app", "Contents", "Resources", "icon.icns"))).toBe(true)

    // Commands: vite build, bun build --compile (both bootstrap & worker), ad-hoc codesign, ditto, hdiutil ULMO.
    expect(calls[0]).toEqual({ command: "bun", args: ["run", "build"], cwd: root })
    expect(calls[1]!.command).toBe("bun")
    expect(calls[1]!.args).toContain("dist/index.js")
    expect(calls[1]!.args).toContain("dist/index.app.js")
    expect(calls[1]!.args).toContain("--compile")
    expect(calls[1]!.args).toContain("--trim")

    const codesign = calls.find((c) => c.command === "/usr/bin/codesign")
    expect(codesign?.args).toEqual([
      "--force",
      "--deep",
      "--sign",
      "-",
      join(root, "dist", "Tasks.app"),
    ])
    expect(calls.some((c) => c.command === "xcrun")).toBe(false)
    const hdiutil = calls.find((c) => c.command === "hdiutil")
    expect(hdiutil?.args).toContain("ULMO")
    expect(hdiutil?.args[hdiutil.args.indexOf("-fs") + 1]).toBe("HFS+")
  })

  it("signs with Developer ID using default JIT entitlements when SOLO_ENTITLEMENTS is unset and notarizes/staples the .dmg", () => {
    const root = makeProject({
      name: "tasks",
      version: "0.4.0",
      solo: { name: "Tasks", identifier: "dev.solo.tasks" },
    })

    const calls: PackageCommand[] = []
    let capturedEntitlements = ""
    let entitlementsFile = ""
    packageApp(root, {
      platform: "darwin",
      arch: "arm64",
      env: {
        SOLO_SIGN_IDENTITY: "Developer ID Application: Acme Inc (TEAM123456)",
        SOLO_NOTARY_PROFILE: "acme-notary",
      },
      exec: (command, args, cwd) => {
        calls.push({ command, args, cwd })
        if (command === "bun" && args[0] === "build") {
          const outIdx = args.indexOf("--outfile")
          if (outIdx >= 0) writeFileSync(args[outIdx + 1]!, "binary")
        }
        if (command === "/usr/bin/codesign") {
          const entIdx = args.indexOf("--entitlements")
          if (entIdx >= 0) {
            entitlementsFile = args[entIdx + 1]!
            capturedEntitlements = readFileSync(entitlementsFile, "utf8")
          }
        }
        if (command === "hdiutil") {
          const ovIdx = args.indexOf("-ov")
          if (ovIdx >= 0) writeFileSync(args[ovIdx + 1]!, "dmg")
        }
      },
      symlink: () => {},
      log: () => {},
    })

    const appSign = calls.find(
      (c) => c.command === "/usr/bin/codesign" && c.args.at(-1) === join(root, "dist", "Tasks.app"),
    )
    expect(appSign?.args).toEqual([
      "--force",
      "--options",
      "runtime",
      "--timestamp",
      "--sign",
      "Developer ID Application: Acme Inc (TEAM123456)",
      "--entitlements",
      join(root, "dist", ".solo-entitlements.plist"),
      join(root, "dist", "Tasks.app"),
    ])
    expect(capturedEntitlements).toBe(DEFAULT_MACOS_ENTITLEMENTS)
    expect(capturedEntitlements).toContain("com.apple.security.cs.allow-jit")
    expect(capturedEntitlements).toContain("com.apple.security.cs.allow-unsigned-executable-memory")
    // Without it the hardened runtime refuses the ad-hoc signed native addon.
    expect(capturedEntitlements).toContain("com.apple.security.cs.disable-library-validation")
    // Temporary default entitlements plist is removed after signing.
    expect(existsSync(entitlementsFile)).toBe(false)

    const dmgSign = calls.find(
      (c) => c.command === "/usr/bin/codesign" && c.args.at(-1) === join(root, "dist", "Tasks.dmg"),
    )
    expect(dmgSign?.args).toEqual([
      "--force",
      "--timestamp",
      "--sign",
      "Developer ID Application: Acme Inc (TEAM123456)",
      join(root, "dist", "Tasks.dmg"),
    ])

    const notary = calls.find((c) => c.command === "xcrun" && c.args[0] === "notarytool")
    expect(notary?.args).toEqual([
      "notarytool",
      "submit",
      join(root, "dist", "Tasks.dmg"),
      "--keychain-profile",
      "acme-notary",
      "--wait",
    ])

    const staple = calls.find((c) => c.command === "xcrun" && c.args[0] === "stapler")
    expect(staple?.args).toEqual(["stapler", "staple", join(root, "dist", "Tasks.dmg")])
  })

  it("packages a Linux tarball with compiled executable, .desktop entry and icon", () => {
    const root = makeProject(
      {
        name: "tasks",
        version: "0.4.0",
        description: "Dogfood task manager",
        solo: {
          name: "Solo Tasks",
          identifier: "dev.solo.tasks",
          icon: "icon.png",
          urlSchemes: ["solo-tasks"],
        },
      },
      { "icon.png": "fake-png" },
    )

    const calls: PackageCommand[] = []
    let desktopContent = ""
    let iconStaged = false
    const result = packageApp(root, {
      platform: "linux",
      arch: "x64",
      env: {},
      exec: (command, args, cwd) => {
        calls.push({ command, args, cwd })
        if (command === "bun" && args[0] === "build") {
          const outIdx = args.indexOf("--outfile")
          if (outIdx >= 0) writeFileSync(args[outIdx + 1]!, "linux-binary")
        }
        if (command === "tar") {
          // Verify staging contents before cleanup.
          const stagingParent = args[args.indexOf("-C") + 1]!
          const dirName = args.at(-1)!
          desktopContent = readFileSync(
            join(stagingParent, dirName, "share", "applications", "dev.solo.tasks.desktop"),
            "utf8",
          )
          iconStaged = existsSync(
            join(stagingParent, dirName, "share", "icons", "hicolor", "256x256", "apps", "dev.solo.tasks.png"),
          )
          const archivePath = args[args.indexOf("-czf") + 1]!
          writeFileSync(archivePath, "tarball")
        }
      },
      log: () => {},
    })

    expect(result.platform).toBe("linux")
    expect(result.artifacts).toEqual([
      join(root, "dist", "solo-tasks-0.4.0-linux-x64.tar.gz"),
    ])
    expect(calls[1]!.args).not.toContain("dist/index.app.js")
    expect(calls[1]!.args).toContain("dist/index.js")
    expect(calls[1]!.args).toContain("--trim")
    expect(desktopContent).toContain("StartupWMClass=dev.solo.tasks")
    expect(desktopContent).toContain("MimeType=x-scheme-handler/solo-tasks;")
    expect(desktopContent).toContain("Icon=dev.solo.tasks")
    expect(iconStaged).toBe(true)
  })

  it("stages SVG icons under hicolor/scalable and rejects non-PNG/SVG icons on Linux", () => {
    const svgRoot = makeProject(
      {
        name: "tasks",
        version: "0.4.0",
        solo: {
          name: "Tasks",
          identifier: "dev.solo.tasks",
          icon: { macos: "icon.icns", linux: "icon.svg" },
        },
      },
      { "icon.icns": "icns", "icon.svg": "<svg/>" },
    )

    let svgStaged = false
    packageApp(svgRoot, {
      platform: "linux",
      arch: "x64",
      env: {},
      exec: (command, args) => {
        if (command === "bun" && args[0] === "build") {
          const outIdx = args.indexOf("--outfile")
          if (outIdx >= 0) writeFileSync(args[outIdx + 1]!, "linux-binary")
        }
        if (command === "tar") {
          const stagingParent = args[args.indexOf("-C") + 1]!
          const dirName = args.at(-1)!
          svgStaged = existsSync(
            join(stagingParent, dirName, "share", "icons", "hicolor", "scalable", "apps", "dev.solo.tasks.svg"),
          )
          const archivePath = args[args.indexOf("-czf") + 1]!
          writeFileSync(archivePath, "tarball")
        }
      },
      log: () => {},
    })
    expect(svgStaged).toBe(true)

    const icnsRoot = makeProject(
      {
        name: "tasks",
        version: "0.4.0",
        solo: {
          name: "Tasks",
          identifier: "dev.solo.tasks",
          icon: "icon.icns",
        },
      },
      { "icon.icns": "icns" },
    )
    expect(() =>
      packageApp(icnsRoot, {
        platform: "linux",
        arch: "x64",
        env: {},
        exec: (command, args) => {
          if (command === "bun" && args[0] === "build") {
            const outIdx = args.indexOf("--outfile")
            if (outIdx >= 0) writeFileSync(args[outIdx + 1]!, "linux-binary")
          }
        },
        log: () => {},
      }),
    ).toThrow(/\.png or \.svg/)
  })

  it("bundles and signs the macOS context-menu helper without JIT entitlements and applies SOLO_ENTITLEMENTS to the app bundle only", () => {
    const root = makeProject(
      {
        name: "tasks",
        version: "0.4.0",
        solo: { name: "Tasks", identifier: "dev.solo.tasks" },
      },
      {
        "entitlements.plist": "<plist/>",
        "solo-context-menu.darwin-arm64": "helper-bin",
      },
    )

    const calls: PackageCommand[] = []
    packageApp(root, {
      platform: "darwin",
      arch: "arm64",
      env: {
        SOLO_SIGN_IDENTITY: "Developer ID Application: Acme Inc (TEAM123456)",
        SOLO_ENTITLEMENTS: join(root, "entitlements.plist"),
      },
      contextMenuHelper: join(root, "solo-context-menu.darwin-arm64"),
      exec: (command, args, cwd) => {
        calls.push({ command, args, cwd })
        if (command === "bun" && args[0] === "build") {
          const outIdx = args.indexOf("--outfile")
          if (outIdx >= 0) writeFileSync(args[outIdx + 1]!, "binary")
        }
        if (command === "hdiutil") {
          const ovIdx = args.indexOf("-ov")
          if (ovIdx >= 0) writeFileSync(args[ovIdx + 1]!, "dmg")
        }
      },
      symlink: () => {},
      log: () => {},
    })

    const bundledHelper = join(root, "dist", "Tasks.app", "Contents", "Resources", "solo-context-menu.darwin-arm64")
    expect(existsSync(bundledHelper)).toBe(true)

    const codesignCalls = calls.filter((c) => c.command === "/usr/bin/codesign")
    // Helper is signed with hardened runtime, without JIT entitlements.
    expect(codesignCalls[0]!.args).not.toContain("--entitlements")
    expect(codesignCalls[0]!.args).toContain("--options")
    expect(codesignCalls[0]!.args.at(-1)).toBe(bundledHelper)
    // Main app bundle gets entitlements and omits --deep so the helper keeps its own signature.
    expect(codesignCalls[1]!.args).not.toContain("--deep")
    expect(codesignCalls[1]!.args).toContain("--entitlements")
    expect(codesignCalls[1]!.args).toContain(join(root, "entitlements.plist"))
    expect(codesignCalls[1]!.args.at(-1)).toBe(join(root, "dist", "Tasks.app"))
  })

  it("reads examples/tasks/package.json cleanly", () => {
    const tasksDir = join(import.meta.dirname, "../../../../examples/tasks")
    const config = readPackageConfig(tasksDir)
    expect(config.name).toBe("Tasks")
    expect(config.identifier).toBe("dev.solo.tasks")
  })

  it("throws a clear error on unsupported platforms", () => {
    const root = makeProject({
      name: "tasks",
      solo: { identifier: "dev.solo.tasks" },
    })
    expect(() =>
      packageApp(root, { platform: "win32", arch: "x64", exec: () => {}, log: () => {} }),
    ).toThrow(/macOS and Linux/)
  })
})
