# hp2-mobile: iOS and Android entry symbols

Read the root [handbook](../../AGENTS.md), [architecture](../../Docs/ARCHITECTURE.md) and
the [hp2-game card](../hp2-game/AGENTS.md) first.

This crate only gives the phone build systems the artifact they load: a `staticlib`
exporting `hp2_ios_main` (called from an Xcode app's `main`) and a `cdylib` exporting
`android_main` (android-activity NativeActivity glue). Everything else is `hp2-game`'s
library (`crates/hp2-game/src/lib.rs`), which compiles the executable's module tree on
iOS/Android only. On desktop and web this crate is empty. It exists separately because
Cargo cannot scope `crate-type` by target and Corrosion would import a `cdylib`/
`staticlib` from `hp2-game` on desktop.

Status: iOS compile-only; Android boots to the retail main menu in a headless emulator.
There is no Gradle or Xcode project and no phone result is evidence for any other
platform. `Build/ios/sim.sh` (see its README) packages and runs the staticlib in the iOS
Simulator where Xcode is installed; it has not been run yet. `Build/android/emu.sh` (see
[Build/android/README.md](../../Build/android/README.md)) builds the cdylib with the NDK
linker, hand-assembles a debug NativeActivity APK, runs it in a headless emulator with
the retail overlay copied into the app's storage, and captures logcat and screenshots:
first run 2027-01-02, API 36 arm64 emulator, SwiftShader Vulkan (also host GPU and
GLES), retail main menu rendered; no input was exercised.

## Entry points

- iOS: `hp2_ios_main` → `hp2_game::ios_main` → `hp2-game/src/ios_app.rs` →
  `hp2_platform::native_window::run_app` (winit `run_app`; boot on first `resumed`, one
  main-loop step per `about_to_wait`, teardown then `std::process::exit`).
- Android: `android_main` → `hp2_game::android_main` (stdout/stderr to logcat via
  `hp2_platform::android_log`, `TMPDIR` and working directory in the app's files
  directory, `hp2_bootstrap_paths::bootstrap_paths::set_android_storage`) →
  `set_android_app` → the desktop process (`entry::run`, blocking `run_native` over winit
  `pump_events`; `native_window::initialize` pumps until the activity has its native
  window) → `native_window::exit_process` (JNI `Activity.finish()`, then `_exit`: engine
  globals are not re-entrant, so the process is never reused).

## Android facts learned the hard way

- Heap pointers carry a top-byte tag (Scudo, `0xb4…`), so bit 63 is set in ordinary
  pointers. Never use high pointer bits as tags; `hp2_core::vm_variable` notes now also
  require bits 48..56 (`note_tests`).
- `android_main` runs on a 2 MiB Rust thread (android-activity), smaller than desktop
  main threads; no overflow was seen, but deep script recursion should be watched.
- Directories adb's shell user creates under `Android/data/<package>` are unreadable to
  the app; development data goes to internal storage with `run-as`.
- Viewports are sized in logical points (914×411 on a 2400×1080, 2.625× emulator); the
  compositor upscales (Vulkan) or the frame sits in a corner of the surface (GLES).

## Check your change

```sh
cargo clippy --locked --target aarch64-apple-ios -p hp2-mobile -p hp2-game -- -D warnings
cargo clippy --locked --target aarch64-apple-ios-sim -p hp2-mobile -p hp2-game -- -D warnings
cargo clippy --locked --target aarch64-linux-android -p hp2-mobile -p hp2-game -- -D warnings
```

## Do not break

- No code beyond the entry symbols: boot, loop and teardown belong to `hp2-game`.
- Keep `hp2-game`'s `[lib]` an rlib and empty off-phone (CTest selects the game's unit
  tests with `--bin hp2_game_rust`).
- Remaining `// MOBILE:` items are listed in `crates/hp2-platform/src/mobile/` and
  `crates/hp2-game/src/ios_app.rs`.
