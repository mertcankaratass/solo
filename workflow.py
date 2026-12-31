"""OmniShip pipeline for Solo: Check -> Build -> Ship.

Pull requests and pushes to main run the CI workflow (build.yml), which runs
Check and then Build. A pushed v* tag runs the Release workflow (ship.yml):
Check, Build, then a GitHub release carrying, for every target, the lean
native binding, an automation-enabled one, and the test-renderer binding, plus
the macOS menu helpers, and tarballs of @solo/solid and @solo/native's loader.

Run `omniship generate` after editing this file and commit the regenerated
files with it.
"""

import hashlib
import os
import platform as platform_module
import re
import shutil
import subprocess
import tempfile
import urllib.request
import zipfile
from contextlib import contextmanager
from pathlib import Path

from omniship import Pipeline, Platform
from omniship.plugins.bun import BunToolchain
from omniship.plugins.github import (
    GitHubActions,
    GitHubActionStep,
    GitHubMatrix,
    GitHubPullRequest,
    GitHubPush,
    GitHubPushedTag,
    GitHubRelease,
    GitHubRunner,
    GitHubWorkflow,
)
from omniship.plugins.system import SystemPackages

REPOSITORY = "octacity-org/solo"
NATIVE = "packages/native"

# Release targets: Rust target -> runner, artifact platform, napi file suffix.
# The x86_64 macOS and arm64 Windows bindings are cross-compiled. A Linux
# binding needs a glibc as new as its runner's, so those runners are pinned to
# the oldest image; see GLIBC_MAX.
TARGETS = {
    "aarch64-apple-darwin": (GitHubRunner.MACOS_LATEST, Platform.MACOS_ARM64, "darwin-arm64"),
    "x86_64-apple-darwin": (GitHubRunner.MACOS_LATEST, Platform.MACOS_X86_64, "darwin-x64"),
    "x86_64-unknown-linux-gnu": (GitHubRunner.UBUNTU_22_04, Platform.LINUX_X86_64, "linux-x64-gnu"),
    "aarch64-unknown-linux-gnu": (GitHubRunner.UBUNTU_22_04_ARM, Platform.LINUX_ARM64, "linux-arm64-gnu"),
    "x86_64-pc-windows-msvc": (GitHubRunner.WINDOWS_LATEST, Platform.WINDOWS_X86_64, "win32-x64-msvc"),
    "aarch64-pc-windows-msvc": (GitHubRunner.WINDOWS_LATEST, Platform.WINDOWS_ARM64, "win32-arm64-msvc"),
}  # fmt: skip

# The newest glibc a released Linux binding may need, stated in
# docs/linux-packaging.md. It is Ubuntu 22.04's.
GLIBC_MAX = (2, 35)

github = GitHubActions(
    default_runner=GitHubRunner.UBUNTU_LATEST,
    # Only called by build.yml, so a pull request runs Check once.
    check=GitHubWorkflow(file="check.yml", name="Check", triggers=[]),
    build=GitHubWorkflow(
        file="build.yml",
        name="CI",
        triggers=[
            GitHubPush(
                branches=["main"],
                paths_ignore=["**/*.md", "LICENSE", "**/*.gitignore", "docs/**"],
            ),
            GitHubPullRequest(),
        ],
        cancel_superseded=True,
    ),
    ship=GitHubWorkflow(
        file="ship.yml",
        name="Release",
        triggers=[GitHubPush(tags=["v*"])],
    ),
)
pipeline = Pipeline(targets=[github])

BUN = BunToolchain(version="1.5.0")
# The toolchain comes from rust-toolchain.toml. Empty rustflags and
# build-warnings keep the action from setting RUSTFLAGS="-D warnings" and
# CARGO_BUILD_WARNINGS=deny; lint policy stays in the crate.
RUST_INPUTS = {"cache": False, "rustflags": "", "build-warnings": ""}
SETUP_RUST = GitHubActionStep("setup-rust-toolchain", "Set up Rust", RUST_INPUTS)
INSTALL_NEXTEST = GitHubActionStep(
    "taiki-e/install-action@75a7c0f87bd666af3cdb75c5b9e9d03ab6044e6f",  # v2.90.6
    "Install cargo-nextest",
    {"tool": "nextest"},
)
# GPUI's Linux build and display dependencies (Vulkan, Wayland, X11, fonts),
# based on longbridge/gpui-component and Zed's script/linux.
LINUX_BUILD_PACKAGES = [
    "gcc", "g++", "clang", "libfontconfig-dev", "libwayland-dev",
    "libxkbcommon-x11-dev", "libx11-xcb-dev", "libssl-dev", "libzstd-dev",
    "libvulkan1", "libwebkit2gtk-4.1-dev", "libjavascriptcoregtk-4.1-dev",
]  # fmt: skip
ENV = {"MACOSX_DEPLOYMENT_TARGET": "10.13"}
# Xvfb has no DRI3 and runners have no GPU, so Vulkan must use Mesa's
# lavapipe CPU driver.
LAVAPIPE = {
    "VK_DRIVER_FILES": "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
    "LIBGL_ALWAYS_SOFTWARE": "1",
}
# GPUI's wgpu headless renderer only enables Vulkan and OpenGL backends
# (not DX12/WARP), and Windows CI runners ship without a Vulkan loader or
# driver. Fetch pinned, checksum-verified copies of the Khronos Vulkan
# loader (LunarG VulkanRT) and Mesa's software Vulkan driver (lavapipe).
WINDOWS_VULKAN_RT = (
    "https://sdk.lunarg.com/sdk/download/1.4.341.0/windows/VulkanRT-X64-1.4.341.0-Components.zip",
    "20571dcc8292b80a47d68bbbfa4094d87044041f50f4e2e1f326a01e3732b226",
)
WINDOWS_MESA_LAVAPIPE = (
    "https://github.com/pal1000/mesa-dist-win/releases/download/26.3.3/mesa3d-26.3.3-release-msvc.7z",
    "13e1eac06eae95235d9fc539479e76249aae620073db2a9f3724c25a4d92f48c",
)


def download_verified(ctx, url, expected_sha256, destination):
    """Download `url` to `destination` and verify its SHA-256 checksum."""
    ctx.log.output(f"downloading {url}")
    request = urllib.request.Request(url, headers={"User-Agent": "solo-ci"})
    with urllib.request.urlopen(request) as response, open(destination, "wb") as out:
        shutil.copyfileobj(response, out)
    actual = hashlib.sha256(destination.read_bytes()).hexdigest().lower()
    if actual != expected_sha256:
        ctx.fail(
            f"SHA-256 mismatch for {url}: expected {expected_sha256}, got {actual}"
        )


@contextmanager
def windows_lavapipe(ctx):
    """Download and verify VulkanRT (`vulkan-1.dll`) and Mesa lavapipe for
    Windows CI, yielding the env overrides for running `@solo/solid` tests.

    The Khronos Vulkan loader ignores `VK_DRIVER_FILES` when running elevated
    (which GitHub's Windows runners do), so in CI we register `lvp_icd.x86_64.json`
    under `HKLM\\SOFTWARE\\Khronos\\Vulkan\\Drivers` and remove it on exit.
    """
    root = Path(tempfile.mkdtemp(prefix="solo-win-lavapipe-"))
    runtime_dir = root / "x64"
    runtime_dir.mkdir()

    rt_zip = root / "vulkan-rt.zip"
    download_verified(ctx, *WINDOWS_VULKAN_RT, rt_zip)
    with zipfile.ZipFile(rt_zip) as archive:
        loader_member = "VulkanRT-X64-1.4.341.0-Components/x64/vulkan-1.dll"
        (runtime_dir / "vulkan-1.dll").write_bytes(archive.read(loader_member))

    mesa_archive = root / "mesa-release-msvc.7z"
    download_verified(ctx, *WINDOWS_MESA_LAVAPIPE, mesa_archive)
    run(
        ctx,
        "tar", "-xf", str(mesa_archive), "-C", str(root),
        "x64/lvp_icd.x86_64.json", "x64/vulkan_lvp.dll",
    )  # fmt: skip

    icd = runtime_dir / "lvp_icd.x86_64.json"
    if not icd.is_file() or not (runtime_dir / "vulkan_lvp.dll").is_file():
        ctx.fail(f"lavapipe extraction incomplete in {runtime_dir}")

    current_path = ctx.env.get("PATH", "")
    env = {
        "PATH": f"{runtime_dir}{os.pathsep}{current_path}" if current_path else str(runtime_dir),
    }

    in_ci = bool(ctx.env.get("CI") or ctx.env.get("GITHUB_ACTIONS"))
    drivers_key = r"SOFTWARE\Khronos\Vulkan\Drivers"
    registered = False
    if in_ci:
        import winreg

        with winreg.CreateKeyEx(
            winreg.HKEY_LOCAL_MACHINE, drivers_key, 0, winreg.KEY_SET_VALUE
        ) as key:
            winreg.SetValueEx(key, str(icd), 0, winreg.REG_DWORD, 0)
        registered = True
    else:
        env["VK_DRIVER_FILES"] = str(icd)

    try:
        yield env
    finally:
        if registered:
            import winreg

            with winreg.OpenKey(
                winreg.HKEY_LOCAL_MACHINE, drivers_key, 0, winreg.KEY_SET_VALUE
            ) as key:
                try:
                    winreg.DeleteValue(key, str(icd))
                except FileNotFoundError:
                    pass


# Require a built binding directly. napi's loader hides a failed load in a
# `cause` that Bun does not print; this fails with the real error.
LOAD_BINDING = """
const { resolve } = require("node:path")
const binding = resolve(process.env.SOLO_BINDING)
console.log("loading", binding)
console.log("exports:", Object.keys(require(binding)).length)
"""


def load_binding(ctx, binding):
    run(ctx, "bun", "-e", LOAD_BINDING, cwd=NATIVE, env={"SOLO_BINDING": binding})


def check_glibc(ctx, binding):
    """Fail if `binding` needs a glibc newer than GLIBC_MAX.

    This reads the versions the file as a whole requires, not its symbols:
    glibc refuses to load a file that names a version it lacks, even when only
    weak symbols use that version, unless the entry itself is flagged weak.
    """
    headers = subprocess.run(
        ["objdump", "-p", str(ctx.workspace / binding)],
        capture_output=True, text=True, check=True,
    ).stdout  # fmt: skip
    # "    0x069691b4 0x00 25 GLIBC_2.34": hash, flags, index, version.
    entries = re.findall(r"^\s+0x[0-9a-f]+ 0x([0-9a-f]+) \d+ GLIBC_([\d.]+)$", headers, re.M)
    required = {
        tuple(int(part) for part in version.split("."))
        for flags, version in entries
        if not int(flags, 16) & 0x2  # VER_FLG_WEAK
    }
    if not required:
        ctx.fail(f"found no required glibc version in {binding}")
    newest = max(required)
    ctx.log.output(f"{binding} needs glibc {'.'.join(map(str, newest))}")
    if newest > GLIBC_MAX:
        limit = ".".join(map(str, GLIBC_MAX))
        ctx.fail(f"{binding} may need glibc {limit} at most")


def cargo_cache(name, restore_prefix):
    return github.cache(
        paths=["~/.cargo/registry", "~/.cargo/git", f"{NATIVE}/target/"],
        key=[name, "cargo", github.hash_files(f"{NATIVE}/Cargo.lock")],
        restore_prefixes=[restore_prefix],
    )


def run(ctx, *arguments, cwd=".", env=None):
    """Run a command from `cwd` (relative to the repository) and stream it."""
    process_env = {**ctx.env, **(env or {})}
    path = process_env.get("PATH")
    executable = shutil.which(arguments[0], path=path) or arguments[0]
    process = subprocess.Popen(
        [executable, *arguments[1:]],
        cwd=ctx.workspace / cwd,
        env=process_env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    for line in process.stdout:
        ctx.log.output(line.rstrip("\r\n"))
    if process.wait() != 0:
        ctx.fail(f"{' '.join(arguments)} failed")


def restore_generated_bindings(ctx):
    """napi rewrites index.js/index.d.ts for the host; the checked-in files
    are the macOS declarations the TypeScript builds expect."""
    run(ctx, "git", "checkout", "--", f"{NATIVE}/index.js", f"{NATIVE}/index.d.ts")


@pipeline.check
def check(stage):
    @stage.task(
        requires=[
            BUN,
            SystemPackages(
                ubuntu=[*LINUX_BUILD_PACKAGES, "mesa-vulkan-drivers", "libegl1",
                        "libegl-mesa0", "xvfb"],
            ),  # fmt: skip
        ],
        execution=github.job(
            runners=[GitHubRunner.UBUNTU_LATEST],
            env={**ENV, **LAVAPIPE},
            caches=[cargo_cache("linux-test", "linux-test-cargo-")],
            before_steps=[SETUP_RUST],
        ),
    )
    def linux_test(ctx):
        run(ctx, "bun", "install")
        # napi runs `cargo metadata` without --locked before building, which
        # silently rewrites a stale Cargo.lock, so check the lock first.
        run(ctx, "cargo", "metadata", "--locked", "--format-version", "1", cwd=NATIVE)

        # The tasks suite drives a live app, which needs the automation
        # feature that release bindings leave out.
        run(ctx, "bun", "run", "build:release:full", cwd=NATIVE)
        restore_generated_bindings(ctx)
        run(ctx, "bun", "run", "build", cwd="packages/solid")
        run(ctx, "bun", "run", "build:automation", cwd="examples/tasks")
        run(
            ctx, "xvfb-run", "-a", "--server-args=-screen 0 1280x1024x24",
            "bun", "run", "test", cwd="examples/tasks",
            env={"SOLO_SCREENSHOT_DIR": str(ctx.workspace / "examples/tasks/screenshots")},
        )  # fmt: skip

        # The Solid native suites mount GPUI's headless TestPlatform windows
        # (no X server), which need the test-support binding.
        run(ctx, "bun", "run", "build:debug", cwd=NATIVE)
        restore_generated_bindings(ctx)
        run(ctx, "bun", "run", "test", cwd="packages/solid")

    @stage.task(
        requires=[BUN],
        execution=github.job(
            runners=[GitHubRunner.WINDOWS_LATEST],
            # OmniShip's log printer otherwise writes in the cp1252 console
            # encoding and crashes on output such as vite's "✓".
            env={"PYTHONUTF8": "1"},
            caches=[cargo_cache("windows-test", "windows-test-cargo-")],
            before_steps=[SETUP_RUST, INSTALL_NEXTEST],
        ),
    )
    def windows_test(ctx):
        run(ctx, "bun", "install")
        # The tasks suite drives a live app, which needs the automation
        # feature that release bindings leave out.
        run(ctx, "bun", "run", "build:release:full", cwd=NATIVE)
        restore_generated_bindings(ctx)
        # The single-instance named pipe and Windows application-control tests
        # are Windows-only code, and the saved appearance is UI-thread code
        # that macOS does not compile. The lib tests need test-support (gpui
        # test contexts, syntax grammars), as on macOS.
        run(
            ctx, "cargo", "nextest", "run", "--locked", "--features", "test-support",
            "--lib", "open_urls::", "appearance_changes_", "application::tests::", cwd=NATIVE,
        )  # fmt: skip
        load_binding(ctx, "solo-native.win32-x64-msvc.node")
        run(ctx, "bun", "run", "build", cwd="packages/solid")
        run(ctx, "bun", "run", "build:automation", cwd="examples/tasks")
        run(ctx, "bun", "run", "test", cwd="examples/tasks")

        # The Solid native suites mount GPUI's headless TestPlatform windows
        # with wgpu (Vulkan/OpenGL; Mesa lavapipe on CI), which need the
        # test-support binding and a Vulkan loader + software driver.
        run(ctx, "bun", "run", "build:debug", cwd=NATIVE)
        restore_generated_bindings(ctx)
        with windows_lavapipe(ctx) as lavapipe_env:
            run(ctx, "bun", "run", "test", cwd="packages/solid", env=lavapipe_env)

    @stage.task(
        requires=[BUN],
        execution=github.job(
            runners=[GitHubRunner.MACOS_LATEST],
            env=ENV,
            caches=[cargo_cache("macos-test", "macos-test-cargo-")],
            before_steps=[SETUP_RUST, INSTALL_NEXTEST],
        ),
    )
    def macos_test(ctx):
        # gpui_apple compiles shaders with `metal`, which Xcode 26 no longer
        # ships by default ("missing Metal Toolchain").
        run(ctx, "xcodebuild", "-downloadComponent", "MetalToolchain")
        run(ctx, "bun", "install")
        # Default features include test-support (TestGpuixRenderer); this also
        # builds the solo-context-menu helper.
        run(ctx, "bun", "run", "build", "--target", "aarch64-apple-darwin", cwd=NATIVE)
        run(
            ctx, "cargo", "nextest", "run", "--locked",
            "--manifest-path", f"{NATIVE}/context-menu-host/Cargo.toml",
        )  # fmt: skip
        run(
            ctx, "cargo", "nextest", "run", "--locked", "--features", "test-support",
            "--lib", "--test", "layout_probe", cwd=NATIVE,
        )  # fmt: skip
        run(ctx, "bun", "run", "test", cwd="packages/solid")
        run(ctx, "bun", "run", "build", cwd="packages/solid")
        # The fixtures import @solo/solid's built types, so this follows the build.
        run(ctx, "bun", "run", "typecheck", cwd="packages/solid")
        run(ctx, "bunx", "tsc", "-p", "examples")
        run(ctx, "bun", "run", "build:automation", cwd="examples/tasks")
        run(ctx, "bun", "run", "test", cwd="examples/tasks")


@pipeline.build
def build(stage):
    @stage.task(
        requires=[BUN, SystemPackages(ubuntu=[*LINUX_BUILD_PACKAGES, "libgtk-3-dev"])],
        execution=github.job(
            runners=list(dict.fromkeys(runner for runner, _, _ in TARGETS.values())),
            # Two targets share a runner, so `include` alone would merge them
            # into one job; pair every runner with every target and exclude
            # the pairs that are not a target's own runner.
            matrix=GitHubMatrix(
                axes={"target": list(TARGETS)},
                exclude=[
                    {"runner": runner.value, "target": target}
                    for runner in dict.fromkeys(r for r, _, _ in TARGETS.values())
                    for target, (own, _, _) in TARGETS.items()
                    if own != runner
                ],
            ),
            env={**ENV, "SOLO_TARGET": github.matrix("target")},
            # Build scripts and proc macros in the cache run on the machine
            # that restores it, so runner images do not share one.
            caches=[
                cargo_cache(
                    "${{ matrix.runner }}-${{ matrix.target }}",
                    "${{ matrix.runner }}-${{ matrix.target }}-cargo-",
                )
            ],
            before_steps=[
                GitHubActionStep(
                    "setup-rust-toolchain",
                    "Set up Rust",
                    {**RUST_INPUTS, "target": "${{ matrix.target }}"},
                )
            ],
        ),
    )
    def bindings(ctx):
        """Build one target's lean (no default features) binding, its
        automation-enabled binding, the test-renderer binding where there is
        a test renderer, and the menu helper on macOS. These files are the
        release assets."""
        target = ctx.env.get("SOLO_TARGET")
        if target not in TARGETS:
            ctx.fail(f"SOLO_TARGET must name a release target, got {target!r}")
        _, platform, suffix = TARGETS[target]
        darwin = target.endswith("-apple-darwin")
        if darwin:
            run(ctx, "xcodebuild", "-downloadComponent", "MetalToolchain")
        run(ctx, "bun", "install")
        binding = f"solo-native.{suffix}.node"
        built = [binding]
        linux = platform in (Platform.LINUX_X86_64, Platform.LINUX_ARM64)
        # Every build writes `binding`, so the lean one is built last and the
        # others are renamed. @solo/solid/testing needs the test renderer.
        testing = f"solo-native-testing.{suffix}.node"
        run(ctx, "bun", "run", "build", "--target", target, cwd=NATIVE)
        shutil.move(ctx.workspace / NATIVE / binding, ctx.workspace / NATIVE / testing)
        built.append(testing)
        # Apps tested through automation (solidUniversal({ automation: true }))
        # need the automation feature.
        automation = f"solo-native-automation.{suffix}.node"
        run(ctx, "bun", "run", "build:release:full", "--target", target, cwd=NATIVE)
        shutil.move(ctx.workspace / NATIVE / binding, ctx.workspace / NATIVE / automation)
        built.append(automation)
        run(ctx, "bun", "run", "build:release", "--target", target, cwd=NATIVE)
        if linux:
            for file in built:
                check_glibc(ctx, f"{NATIVE}/{file}")
        # A binding that builds can still fail to load (a missing DLL export
        # once broke every Windows build). Cross-compiled targets cannot load
        # on the runner's architecture.
        machine = platform_module.machine().lower()
        host = "aarch64" if machine in ("arm64", "aarch64") else "x86_64"
        if target.split("-")[0] == host:
            for file in built:
                load_binding(ctx, file)
        else:
            ctx.log.output(f"Skipping the load check: {target} does not run on {host}")
        for file in built:
            ctx.artifacts.add(f"{NATIVE}/{file}", platform=platform)
        if darwin:
            helper = f"solo-context-menu.{suffix}"
            ctx.artifacts.add(f"{NATIVE}/{helper}", platform=platform)


    @stage.task(requires=[BUN], execution=github.job(timeout_minutes=15))
    def packages(ctx):
        """Pack @solo/solid and @solo/native as release tarballs. `bun pm
        pack` turns `workspace:^` into the version. The native tarball is the
        loader only: an app puts its target's binding from the release beside
        the loader's index.js."""
        native = ctx.workspace / NATIVE
        if any(native.glob("*.node")) or any(native.glob("solo-context-menu.*")):
            ctx.fail("packages/native holds built files; its tarball must be the loader only")
        run(ctx, "bun", "install")
        run(ctx, "bun", "run", "build", cwd="packages/solid")
        destination = ctx.workspace / "release-packages"
        for package in ("packages/solid", NATIVE):
            run(ctx, "bun", "pm", "pack", "--destination", str(destination), cwd=package)
        tarballs = sorted(destination.glob("*.tgz"))
        if len(tarballs) != 2:
            ctx.fail(f"expected two tarballs, got {[tarball.name for tarball in tarballs]}")
        for tarball in tarballs:
            ctx.artifacts.add(tarball, platform=Platform.ANY)


@pipeline.ship
def ship(stage):
    # Publishes the pushed tag with every Build artifact; the title defaults
    # to the tag and the notes are generated by GitHub.
    stage.task(
        GitHubRelease(repository=REPOSITORY, tag=GitHubPushedTag(), prerelease="auto"),
        execution=github.job(timeout_minutes=10),
    )
