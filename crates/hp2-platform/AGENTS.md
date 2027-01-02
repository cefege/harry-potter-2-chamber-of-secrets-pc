# hp2-platform: window, input and OS services

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

This crate is the home for operating-system specific code. Target platforms are macOS,
Windows, Linux, the web (wasm) and, planned, iOS and Android. `target_os` checks,
windowing, input, storage paths, clipboard, crash logs and system message boxes belong
here; the boot sequence that uses them belongs in `hp2-game`. Other crates should not add
new `cfg(target_os)` branches: add a platform service here (or, below this crate, a
capability in `hp2_core::sys`) and call it. `cargo xtask os-cfg` enforces the allowed
files (`Build/os_cfg_allowlist.toml`, Docs/RUST_STYLE.md "OS conditionals"). This crate does
not own the game loop or engine input bindings (`hp2-engine`, e.g. `platform_owner.rs`),
the GPU (`hp2-wgpu`) or audio output (`hp2-audio`).

## Where things are

- `native_window.rs` (feature `native-window`): winit window and event callback.
- `input_pump.rs`, `input_event.rs`, `input_options.rs`: event translation and options.
- `game_controller.rs`, `joystick*.rs`: gilrs and GameController pads.
- `mouse_capture.rs`, `mouse_state.rs`, `native_mouse_{macos,x11,wayland}.rs`: mouse.
- `live_display_mode.rs`, `display_workarea.rs`, `display_mode.rs`: display modes.
- `viewport.rs`, `viewport_policy.rs`, `client_policy.rs`, `window_*.rs`: viewport/window.
- `message_box.rs`, `task_dialog.rs`, `file_dialog.rs` (Windows): system dialogs.
- `crash_reporter*.rs`, `windows_console.rs`, `clipboard.rs`, `speech.rs`, `reveal.rs`.
- `lib.rs`: `background_mode()` (`HP2_BACKGROUND=1`).

## Entry points

`hp2-game/src/main.rs` installs the native event callback and dispatches events to
`hp2_engine::platform_owner`; `boot_services.rs`, `first_run.rs` and
`main_loop_services.rs` use window, dialogs and background mode.

## Check your change

```sh
cargo xtask check hp2-platform  # Clippy (also native-window), unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^verification_input_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_controller_options_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_controller_native_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^platform_live_display_mode_native$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^mouse_state_round_trip$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^crash_log_contracts$'
```

A result on one OS proves nothing about another; use that platform's preset.

## Do not break

- `HP2_BACKGROUND=1`: no window activation, no mouse grab, offscreen viewport.
- Callbacks run without holding registry borrows; reentry stays synchronous.
- Gamepad: stick/D-pad drive the menu pointer, A clicks, B is Escape.
- Bare `cargo test` must build without `native-window` and without a display.
- There is no SDL or nativefiledialog feature; `sdl_runtime.rs` (exported as
  `native_runtime`) is a historical file name.
