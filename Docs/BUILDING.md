# Building from source

Players do not need any of this — see the [README](../README.md) to install and
play. This page is for building, testing, and hacking on the engine.

## Overview

The current desktop application is a Rust workspace for a UE1-derived engine.
Supported targets are **macOS 15+ on Apple silicon (arm64)** and **Linux arm64/x64**.
CMake imports the Rust executables through Corrosion. Native archive/compression
libraries are built only for the separate `hp2_import` helper, not the game.
The former first-party C++ engine and `hp2-ffi` static library are not the current
build graph. See [ARCHITECTURE.md](ARCHITECTURE.md) for crate owners.

- **wgpu** (`crates/hp2-wgpu`) supplies the GPU backend. The Engine runtime owner
  is `crates/hp2-engine/src/render_device_owner.rs`; the older
  `HarryPotter2/Unreal/WgpuDrv/` tree is reference material, not this Rust source root.
- **Window/input** uses Rust winit, gilrs and native clipboard/pointer integration
  through `crates/hp2-platform`. SDL-compatible retail class names and controller
  mapping data do not imply an SDL library dependency.
- **Audio** uses the Rust mixer, oddio and HRTF convolution, with CoreAudio output
  on macOS and system PulseAudio/ALSA output on Linux. Positional audio, surround
  and measured headphone responses remain supported; mixed samples differ from
  the retired OpenAL backend.
- **Text providers** include OS-linked CoreText and optional FreeType configurations.
  Provider compilation does not establish activation or qualification. Historical
  native-text default claims disagree with `Build/feature-gates.json`; this page
  does not resolve that disagreement or change defaults. The bitmap/page-backed
  `[Display] NativeText=False` compatibility path remains supported.

## Requirements

### System

**macOS**
- macOS 15.0 or later
- Apple silicon (arm64 / Apple M1, M2, M3, M4, M5, etc.)
- Xcode (Command Line Tools or full IDE)
- CMake 3.24+

**Linux**
- arm64 (including Raspberry Pi 4/5 with 64-bit Raspberry Pi OS) and x86_64
- CMake 3.24+, Git, `pkg-config`, and Clang
- `make` for the Linux presets
- OpenGL development files (existing graphics policy), X11, Wayland and
  libxkbcommon libraries. The X11 window backend loads `libxkbcommon-x11`
  dynamically, even when the build linked successfully without it.
- system `libudev` development files for controller enumeration
- PulseAudio and ALSA development/runtime libraries for native audio output
- GTK3 development/runtime files for system message boxes, not a launcher
- FreeType, HarfBuzz and Fontconfig development files for the optional Linux native
  text provider. Missing provider dependencies leave bitmap compatibility available.

SDL2, OpenAL Soft, Ogg, Vorbis, Squish, Dear ImGui and nativefiledialog are no longer
fetched or compiled for the desktop products. The importer still builds pinned
libarchive, zlib, bzip2 and xz. OS frameworks/libraries are not rewritten in Rust.
Python remains a developer helper: regenerating the checked-in SADIE H14 response
asset requires NumPy/SciPy/h5py, but normal Cargo/CMake builds do not.

Omarchy / Arch (Hyprland or X11):

```sh
sudo pacman -S --needed base-devel clang make cmake pkgconf git python libarchive
sudo pacman -S --needed libglvnd mesa libx11 libxext libxrandr libxcursor \
  libxfixes libxi libxss wayland libxkbcommon libxkbcommon-x11 alsa-lib libpulse \
  freetype harfbuzz fontconfig gtk3 systemd-libs
```

Debian / Ubuntu:

```sh
sudo apt install build-essential clang make cmake ninja-build pkg-config \
  git python3 libarchive-tools libgtk-3-dev libgl1-mesa-dev libegl1-mesa-dev \
  libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxfixes-dev \
  libxi-dev libxss-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-0 libasound2-dev \
  libpulse-dev libudev-dev libfreetype-dev libharfbuzz-dev libfontconfig-dev
```

Fedora:

```sh
sudo dnf install clang make cmake ninja-build pkgconf-pkg-config git \
  python3 bsdtar gtk3-devel mesa-libGL-devel libX11-devel libXext-devel \
  libXrandr-devel libXcursor-devel libXfixes-devel libXi-devel \
  libXScrnSaver-devel wayland-devel wayland-protocols-devel \
  libxkbcommon-devel libxkbcommon-x11 alsa-lib-devel pulseaudio-libs-devel freetype-devel \
  harfbuzz-devel fontconfig-devel systemd-devel
```

`bsdtar` is not used by the runtime importer: the Rust `hp2-import` crate's
`archive` feature uses linked libarchive for ZIP, TAR, and 7z extraction. The test suite still uses
`/usr/bin/bsdtar` in `verify_prototype_archive.py`; install the package above
(`libarchive-tools` on Debian/Ubuntu, `bsdtar` on Fedora) when running the full
Linux test suite.

### Windows (x64 and arm64) — preview

Windows 10/11 builds use MSVC and produce a ZIP and a per-user installer. They are
built and smoke-tested in CI on GPU-less runners only; rendering on real GPU
hardware is not qualified yet, and the executables are not code-signed.

Requirements on the build machine:
- Windows 10 or 11 on x64 or arm64 (build for the machine's own architecture)
- Visual Studio 2022 or its Build Tools with *Desktop development with C++*:
  MSVC v143 (*x64/x86* or *ARM64* build tools) and a Windows 10/11 SDK
- CMake 3.24+ and Ninja (Visual Studio's bundled copies are fine), Git, Python 3
- [rustup](https://rustup.rs); the toolchain pinned in `rust-toolchain.toml`
  installs on first use
- [Inno Setup](https://jrsoftware.org/isinfo.php) 6.3+ only for the installer

Clone without line-ending conversion. Fixtures, hashes and generated sources are
byte-exact, and Git for Windows converts to CRLF by default:

```powershell
git clone -c core.autocrlf=false https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc.git
```

Build in a shell with the MSVC environment for the target architecture. Use a
*Developer PowerShell for VS*, or dot-source the repository helper. The helper also
gives Cargo an absolute `link.exe` path, so Git's POSIX `link` cannot shadow it:

```powershell
. .\Build\windows\msvc_env.ps1 -Arch x64 -Apply      # or -Arch arm64
cmake --preset windows-x64                           # or windows-arm64
cmake --build --preset windows-x64
ctest --preset windows-x64 --no-tests=error -L data-none --output-on-failure
cmake --build --preset windows-x64 --target hp2_windows_package
```

`hp2_windows_package` writes, for `<arch>` = `x64` or `arm64`:

```
dist/windows-<arch>/HP2-Windows-<arch>/           staged package (what the ZIP and installer contain)
dist/windows-<arch>/HP2-Windows-<arch>.zip        hp2_game_rust.exe, hp2_import.exe, README.txt, licenses/
dist/windows-<arch>/HP2-Windows-<arch>-Setup.exe  per-user installer (no administrator rights)
```

The installer (`Build/windows/HarryPotter2.iss`) installs into
`%LOCALAPPDATA%\Programs`. It adds a Start-menu shortcut *Harry Potter and the
Chamber of Secrets* and registers an uninstaller for the current user. The x64
installer also runs on Windows 11 on Arm under emulation. `hp2_windows_zip` and
`hp2_windows_installer` build each package alone. Without Inno Setup, the
installer target fails and says so. Check the result, and on Windows exercise
the installer:

```powershell
python Build\check_windows_package.py --arch x64 --launch --output out\windows-package.json `
  --zip dist\windows-x64\HP2-Windows-x64.zip --installer dist\windows-x64\HP2-Windows-x64-Setup.exe
pwsh -File Build\windows\smoke_installer.ps1 -Installer dist\windows-x64\HP2-Windows-x64-Setup.exe `
  -PackageDir dist\windows-x64\HP2-Windows-x64 -ArtifactDir out\installer-smoke
```

**Static C runtime.** Packages need no Visual C++ Redistributable. Rust links the
static CRT through `+crt-static` in `.cargo/config.toml`. The importer's C
libraries (libarchive, zlib, bzip2, xz) use `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`,
and configure fails for any other runtime. A `RUSTFLAGS` or
`CARGO_ENCODED_RUSTFLAGS` environment variable replaces the config file's flags. It
drops `+crt-static` without warning, so leave both unset.
`Build/check_windows_package.py` rejects any executable that imports
`vcruntime*`, `msvcp*`, `ucrtbase*` or `api-ms-win-crt-*`.

**Icon and version.** `crates/hp2-game/build.rs` embeds
`crates/hp2-game/windows/hp2_game.ico` (regenerated on macOS by
`crates/hp2-game/windows/make_icon.py` from the app icon artwork), and the installer
uses the same file. CMake passes `CMakeLists.txt`'s `VERSION` to `build.rs` as
`HP2_PRODUCT_VERSION` for the executable's VERSIONINFO, and to Inno Setup for the
installer. A plain Cargo build falls back to the Cargo workspace version.
`check_windows_package.py --expect-version` verifies both.

**Licenses.** `ThirdParty/rust/RUNTIME-LICENSES-WINDOWS.txt` adds the notices of
the Windows-only Rust packages to `RUNTIME-LICENSES.txt`. Regenerate it with
`python3 Build/windows_runtime_licenses.py` after a dependency change. `--check`
reports a stale file.

Cross-compiling the game from macOS or Linux with
[cargo-xwin](https://github.com/rust-cross/cargo-xwin) also links the static CRT:

```sh
cargo xwin build --locked --release --target x86_64-pc-windows-msvc -p hp2-game --bin hp2_game_rust
```

Run the game against a prepared `retail-only` overlay (see `Build/windows/README.txt`
for the importer command):

```bat
hp2_game_rust.exe -datadir="C:\Games\HP2\Retail"
```

### Rust browser development build

`bash Build/build_web_rust.sh` builds the current game with Emscripten 6.0.10
and the pinned Rust nightly revision checked by the script. Set `EMSCRIPTEN`
to its compiler directory if it isn't in the default emsdk checkout. The
build needs that toolchain's `rust-src` component. It applies the WebGL
compatibility patch to checksum-verified dependency copies under `out/`.
Serve the generated files over HTTP with the included server:

```sh
python3 Build/serve_web.py --root out/web-rust-build/public
```

Open the URL printed by the server and choose a prepared retail overlay
folder. The browser checks each indexed file locally. No game data is
included in the browser build.

Desktop and browser builds normally run retail UnrealScript through the
interpreter. Build the desktop comparison with `cargo build --locked --release
-p hp2-game --no-default-features --features compiled-scripts` (the same feature
exists on `hp2-ucc`). For the browser comparison, `bash Build/build_web_rust.sh
--compiled` stages its files under `out/web-rust-build/public-compiled`.

The generated catalog (`hp2-script-aot*`, about 700k lines) is never built by
default. The root workspace's `default-members` exclude it, and `hp2-engine`'s
default feature is `retail-bytecode`. Opt in explicitly:

```sh
cargo clippy --locked --no-deps -p hp2-engine --features compiled-script-catalog --all-targets -- -D warnings
cargo test --locked -p hp2-engine --features compiled-script-catalog --no-run
```

Use `--no-deps` when linting the catalog configuration: without it Clippy also
lints the generated crates, whose code has compiler warnings. Tests that need the
catalog are gated on the feature; their CTest registrations pass
`--features=compiled-script-catalog`, and naming such an integration test without
the feature makes Cargo stop with a `required-features` error.

## Build

For a verification-only build, use the explicit target after configuration:

```sh
cmake --preset macos-arm64
cmake --build --preset macos-arm64 --target hp2_verification_binaries
ctest --preset macos-arm64 --show-only=json-v1
```

Run each applicable behavioral test by its exact name, with `--no-tests=error`.
A listing or successful compilation is not behavioral qualification. Check the
configured data profile and required SDKs. Packaging and native-oracle checks have
additional provenance/path-separation requirements; do not clear a failing guard
or use a Rust executable as an independent native oracle. Consult
[AGENTS.md](../AGENTS.md) before running the general build commands below.

```sh
# macOS
cmake --preset macos-arm64
cmake --build --preset macos-arm64

# Linux arm64 / Raspberry Pi OS 64-bit
cmake --preset linux-arm64
cmake --build --preset linux-arm64

# Linux x86_64
cmake --preset linux-x64
cmake --build --preset linux-x64
```

Packaged builds:
```
dist/macos-arm64/HarryPotter2.app   # macOS
dist/linux-arm64/                   # Linux arm64 (Rust game/import helper and fonts)
dist/linux-x64/                     # Linux x86_64 (Rust game/import helper and fonts)
dist/windows-x64/                   # Windows x64 ZIP and installer (hp2_windows_package)
dist/windows-arm64/                 # Windows arm64 ZIP and installer (hp2_windows_package)
```

## Import game data from a checkout

Players import a retail folder or supported archive with the `hp2_import` CLI;
the game has no startup launcher window and exits with guidance when no data is
installed. No Python runtime or external archive utility is needed.

For developer workflows, build and run the native CLI:

```sh
cmake --build --preset linux-arm64 --target hp2_import
out/linux-arm64/hp2_import \
  --archive "/path/to/Harry Potter and the Chamber of Secrets.7z" \
  --output "$HOME/.local/share/harry-potter-2/Data/Retail" \
  --profile retail-only --link-mode copy
```

Use `--retail-root` instead of `--archive` for an extracted installation.
`Build/prepare_retail_data.py` remains the reference oracle used to check
byte-for-byte importer parity; it is not part of any player installation.

**For detailed import instructions, security notes, and validation steps, see [RETAIL_IMPORT.md](../RETAIL_IMPORT.md).**

## Run a build

Open the packaged build:

```sh
# macOS
open dist/macos-arm64/HarryPotter2.app

# Linux
./dist/linux-arm64/bin/hp2_game_rust
./dist/linux-x64/bin/hp2_game_rust
```

The game starts directly in the stock menus (`Startup.unr`). If data is missing it
prints import guidance and exits 1; pass `-datadir=PATH` to select a data root.
Use the stock New Game / Load menus and Options pages in game.

## Build Presets

| Preset | Platform | Purpose |
|--------|----------|---------|
| `macos-arm64` | macOS | Release build with optimizations |
| `macos-arm64-asan-ubsan` | macOS | AddressSanitizer + UndefinedBehaviorSanitizer |
| `macos-arm64-tsan` | macOS | ThreadSanitizer |
| `macos-arm64-full-smoke` | macOS | Full test suite with renderer validation |
| `macos-arm64-vulkan` | macOS | Release build with Vulkan driver |
| `macos-arm64-retail` | macOS | Release build against retail-only test data |
| `linux-arm64` | Linux arm64 | Release build with optimizations |
| `linux-arm64-asan-ubsan` | Linux arm64 | AddressSanitizer + UndefinedBehaviorSanitizer |
| `linux-arm64-tsan` | Linux arm64 | ThreadSanitizer |
| `linux-arm64-full-smoke` | Linux arm64 | Full test suite with renderer validation |
| `linux-arm64-retail` | Linux arm64 | Release build against retail-only test data |
| `linux-x64` | Linux x86_64 | Release build with optimizations |
| `linux-x64-asan-ubsan` | Linux x86_64 | AddressSanitizer + UndefinedBehaviorSanitizer |
| `linux-x64-retail` | Linux x86_64 | Release build against retail-only test data |
| `windows-x64` | Windows x64 | Release build (MSVC, static CRT) from an x64 developer shell |
| `windows-arm64` | Windows arm64 | Release build (MSVC, static CRT) from an ARM64 developer shell |

Example:
```sh
cmake --preset macos-arm64-asan-ubsan
cmake --build --preset macos-arm64-asan-ubsan
ctest --preset macos-arm64-asan-ubsan
```

## Verification & Tests

Run the full test suite:

```sh
# macOS
ctest --preset macos-arm64

# Linux
ctest --preset linux-arm64

# Linux x86_64
ctest --preset linux-x64
```

Run a single test:

```sh
ctest --preset macos-arm64 -R <test_name>
```

Cargo-backed tests do not compile inside their own time limit. Each distinct Cargo
build (packages, features, profile flags, RUSTFLAGS, target selection) is compiled
by a `cargo_build_*` fixture test (label `cargo-build`, 3600 s timeout) that CTest
runs before the tests needing it, including in `-R`/`-L` selections. Builds share
the target directories `Testing/HP2/Cargo/engine` (hp2-engine/hp2-game, the
generated catalog) and `Testing/HP2/Cargo/crates`; tests that set RUSTFLAGS keep
their own. `python3 -B Build/ctest_cargo_inventory.py --preset macos-arm64 --groups`
lists every directory, build and fixture.

For a hosted diagnostic, use the **ci** workflow’s **Run workflow** menu.
Choose a `platform` and set `ctest_regex` to the failing data-none checks, for
example `^(core_owner_paths_contracts|native_free_game)$`. This builds the
verification executables and runs just the matching CTests. A pattern that
matches no tests fails. Enable `skip_verification_build` for checks that build
their own test executables, such as `core_owner_paths_contracts`. Choose `all`
and leave the pattern blank for the full CI matrix, including workspace tests,
Clippy, and packaging. For `^native_free_import$` on Windows, enable
`windows_importer_only` to avoid building the game and UCC.

Commonly useful tests:
- `game_test_contract` — baseline game behavior
- `renderer_smoke_wgpu` — renderer correctness
- `package79_manifest` — data serialization

**For complete test documentation, see [BEHAVIOR_MATRIX.md](BEHAVIOR_MATRIX.md).**

### Checking a change

`cargo xtask` (`crates/xtask`) runs the same checks as CI from any directory. Each
command prints what it runs and stops at the first failure; add `--list` to print
the commands without running them.

```sh
cargo xtask fmt                       # rustfmt --check for the hand-written crates
cargo xtask fmt --write               # apply rustfmt to the hand-written crates
cargo xtask check hp2-ini             # Clippy, library unit tests, then the crate's CTests
cargo xtask check hp2-ini --no-ctest  # without CTest (no configured CMake build needed)
cargo xtask lint                      # Clippy -D warnings for the hand-written workspace
cargo xtask lint --target aarch64-unknown-linux-gnu
cargo xtask lint-targets              # host, aarch64 Linux, x64 Windows, iOS and Android
cargo xtask deps                      # cargo deny check + cargo machete
cargo xtask miri                      # curated hp2-core unit tests under Miri (dated nightly)
cargo xtask os-cfg                    # OS conditionals only in the allowed seams
cargo xtask os-cfg --inventory        # per-crate/per-file table of OS conditionals
cargo xtask extern-c                  # Rust-to-Rust extern "C" fn counts only fall
cargo xtask extern-c --inventory      # extern "C" fn families and the service-table inventory
```

- `fmt` runs `cargo fmt -p <crate>` for every hand-written crate (never the generated
  `hp2-script-aot*` crates). `--check`, the default, prints the diff rustfmt would apply and
  fails if there is one; `--write` applies it. Generated modules inside hand-written crates
  (first line `// @generated ...`) stay out through `#[rustfmt::skip]` on their `mod`
  declaration, because the pinned stable rustfmt does not support the nightly-only
  `ignore` option; `fmt` first fails if any such module is declared without it. A bare
  `cargo fmt --all` would also reformat the generated crates: use `cargo xtask fmt`. CI's
  Linux x64 job runs `cargo xtask fmt --check` (skipped in focused `ctest_regex` runs).
  The crates were formatted one commit per crate; to keep `git blame` on the authored
  change rather than the formatting commit, run once per clone:
  `git config blame.ignoreRevsFile .git-blame-ignore-revs`.
- `check <crate>` runs Clippy for the crate (and its extra feature sets), `cargo test
  --lib`, then the CTests [`Build/crate_tests.toml`](../Build/crate_tests.toml) maps
  to it with the host preset (`macos-arm64`, `linux-arm64`, `linux-x64`,
  `windows-x64`, `windows-arm64`) and `--no-tests=error`. It first confirms that
  every mapped name is registered in the configured build; a missing name (for
  example a test that needs game data) fails the check. The mapping follows each
  crate card's "Check your change" list, and `cargo test -p xtask` rejects a name that
  is not registered through `hp2_add_behavior_test`.
- `os-cfg` runs `Build/os_cfg_inventory.py --check` against
  [`Build/os_cfg_allowlist.toml`](../Build/os_cfg_allowlist.toml): an OS conditional in a
  file that is neither a seam, platform code nor a recorded legacy file fails, and so does
  a legacy count that differs from the recorded one (see "OS conditionals" in
  [RUST_STYLE.md](RUST_STYLE.md)). CI's Linux x64 job runs it (skipped in focused
  `ctest_regex` runs).
- `extern-c` runs `Build/extern_c_inventory.py --check` against
  [`Build/extern_c_baseline.toml`](../Build/extern_c_baseline.toml): each crate's count of
  `extern "C" fn` items that are Rust calling Rust (service/ops table fields, the functions
  assigned to them, other Rust fn pointers) must equal the recorded one, so a new use fails
  and a removal lowers the record in the same change (see "Internal calls" in
  [RUST_STYLE.md](RUST_STYLE.md)). CI's Linux x64 job runs it next to `os-cfg`.
- `lint` covers the workspace except the generated `hp2-script-aot*` crates, plus
  `hp2-engine --features renderer-wgpu` and, for Linux, `hp2-render --features
  freetype`.
- `lint-targets` cross-checks with `--target` (install the targets with `rustup
  target add`). Without a target sysroot it skips `hp2-wgpu`, `hp2-game`, the
  `renderer-wgpu` configuration and `hp2-platform --features native-window`, and says
  so; those still need the matching host or CI job. It then lints the phone targets
  `aarch64-apple-ios`, `aarch64-apple-ios-sim` and `aarch64-linux-android` (compile-only:
  no SDK, NDK or Xcode project needed) for exactly `-p hp2-game` and `-p hp2-import --lib
  --no-default-features`, without `--all-targets`; CI's `mobile` job (push, or
  `platform` `all`/`mobile`) runs the same six commands.
- iOS Simulator (development only, no Xcode project): with Xcode and a simulator runtime
  installed, `Build/ios/sim.sh all` builds the `hp2-mobile` staticlib for
  `aarch64-apple-ios-sim`, links a generated `main.c` into an unsigned `HP2.app` under
  `out/ios-sim/`, boots a simulator headless with `simctl`, installs the app, copies the
  prepared retail overlay into its container (`Library/Application Support/Harry Potter
  2/Data/Retail`) and launches it, saving the log and screenshots. The Command Line Tools
  alone are not enough (no iOS SDK, no `simctl`). See
  [`Build/ios/README.md`](../Build/ios/README.md).
- Android emulator (development only, no Gradle project): with a JDK, the Android
  command-line tools, an NDK (r27d LTS), build-tools, a platform and an arm64-v8a system
  image under `~/Library/Android/sdk` (no sudo; exact commands and versions in
  [`Build/android/README.md`](../Build/android/README.md)), `Build/android/emu.sh all`
  builds the `hp2-mobile` cdylib for `aarch64-linux-android` with the NDK clang linker
  (environment set in the script only), hand-assembles a debug-signed NativeActivity APK
  under `out/android/` with `aapt2`/`zipalign`/`apksigner`, boots a headless emulator
  (`-no-window`, `-gpu swiftshader_indirect` by default), installs the APK, copies the
  prepared retail-only overlay into the app's internal storage
  (`files/harry-potter-2/Data/Retail`, via `run-as`) and launches it, saving logcat (the
  game's stdout/stderr, tag `hp2`) and screenshots. It reaches the retail main menu on
  Vulkan; touch input, lifecycle (Suspended/Resumed), physical-resolution rendering and
  first-run import are not done yet.
- `miri` runs the hp2-core library unit-test modules listed in `MIRI_FILTERS`
  (`crates/xtask/src/main.rs`) under Miri with the default Stacked Borrows model and no
  Miri flags, using the dated nightly `MIRI_TOOLCHAIN` only for this check (install it with
  `rustup toolchain install nightly-2026-11-02 --profile minimal --component miri
  --component rust-src`). Modules that need the filesystem, libc wide-string FFI or inline
  assembly are excluded there with the reason; a Miri error is a finding to fix, never a
  reason to drop a module. CI's `miri` job (Ubuntu x64; push, or `platform` `all`/`miri`,
  skipped in focused `ctest_regex` runs) runs the same command.
- `deps` runs `cargo deny check` against [`deny.toml`](../deny.toml) (licenses, bans,
  advisories, sources) and `cargo machete` over the hand-written crates (generated
  `hp2-script-aot*` crates excluded). Install the tools with `cargo install --locked
  cargo-deny@0.22.3 cargo-machete@0.10.1` (the versions CI's Linux x64 job pins). The
  check needs network access for the RustSec database. Do not change pins to satisfy it:
  add a narrowly scoped, commented exception in `deny.toml` (advisory id or exact
  `crate@version` plus the reason), or a commented `[package.metadata.cargo-machete]
  ignored` entry for a dependency used only on another OS or feature.

## Documentation

- **[OPERATIONS.md](OPERATIONS.md)** — Authoritative build, test, and launch reference
- **[BEHAVIOR_MATRIX.md](BEHAVIOR_MATRIX.md)** — Every registered test, its data profile, class, and source
- **[../RETAIL_IMPORT.md](../RETAIL_IMPORT.md)** — Game data import security and validation
- **[../NOTICE.md](../NOTICE.md)** — Third-party software attribution
- **[../AGENTS.md](../AGENTS.md)** — Contract for AI coding agents working in this repo

## Build troubleshooting

### Build fails with "CMake not found"

Install CMake via Homebrew (macOS) or your distro package manager (Linux):
```sh
brew install cmake        # macOS
sudo apt install cmake    # Debian/Ubuntu
```

## Releasing

Bump `VERSION` in `CMakeLists.txt`, then
`git tag -a vX.Y.Z -m "X.Y.Z" && git push origin vX.Y.Z`.
`.github/workflows/release.yml` builds the DMG, publishes the GitHub release,
and stamps the checksum into `Casks/harry-potter-2.rb` on the default branch.
It also builds the Windows x64 and arm64 ZIPs and installers and attaches them
with `HP2-Windows-SHA256SUMS.txt` once the macOS release exists.
Never hand-edit the cask's `version` or `sha256`. Full details:
[OPERATIONS.md](OPERATIONS.md#distribution).
