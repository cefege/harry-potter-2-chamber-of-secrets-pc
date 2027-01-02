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

Status: compile-only. There is no Gradle or Xcode project and no phone result is
evidence for any other platform. `Build/ios/sim.sh` (see its README) packages and runs
the staticlib in the iOS Simulator where Xcode is installed; it has not been run yet.

## Entry points

- iOS: `hp2_ios_main` → `hp2_game::ios_main` → `hp2-game/src/ios_app.rs` →
  `hp2_platform::native_window::run_app` (winit `run_app`; boot on first `resumed`, one
  main-loop step per `about_to_wait`, teardown then `std::process::exit`).
- Android: `android_main` → `hp2_game::android_main` → `set_android_app` → the desktop
  process (`entry::run`, blocking `run_native` over winit `pump_events`).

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
