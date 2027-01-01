# hp2-game: the `hp2_game_rust` executable and boot host

Read the root [handbook](../../AGENTS.md), [architecture](../../Docs/ARCHITECTURE.md) and
[launcher card](../hp2-launcher/AGENTS.md) first.

This crate is the game process: `main`, the boot host, the main-loop services, first-run
import, reporters and the Windows executable resources. It is where the boot code for
each platform lives. It does not own boot order policy (`hp2-launcher/src/boot.rs`),
engine state (`hp2-engine`), OS services (`hp2-platform`) or data-root policy
(`hp2-bootstrap-paths`). There is no launcher window; the game boots into the in-game
retail main menu.

The player default is the retail UnrealScript bytecode interpreter: default feature
`script-interpreter` (enables `hp2-engine/retail-bytecode`). `compiled-scripts` selects
the generated `hp2-script-aot` catalog as a comparison backend only
(`--no-default-features --features compiled-scripts`).

## Where things are

- `main.rs`: argument filtering (`--rng-seed=`), boot phases, event callback, exit code.
- `boot_services.rs`: `BootHost`, the engine owner, `--mod=PATH`, script mode, teardown.
- `main_loop_services.rs`: loop services, frame timing (`HP2_FRAME_TIMING=1`).
- `first_run.rs`: folder/archive chooser and bundled `hp2_import` run when data is missing;
  on iOS/Android `in_process` calls the `hp2-import` library instead (folders only).
- `reporters.rs`, `gate_reporters.rs`, `runtime_trace.rs`, `fire_probe.rs`: diagnostics.
- `windows_dialogs.rs`; `build.rs` (MSVC stack size, manifest, icon, version).

## Entry points

`main` → `hp2_launcher::boot::run_main` → `run_boot_pre_try` → `run_after_launcher`
inside `hp2_platform::native_window::with_event_callback` → `BootHost::finish`.

## Check your change

```sh
cargo xtask check hp2-game  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_script_interpreter_mode_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_script_mode_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_first_run_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_boot_unwind_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^content_mod_argument_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^no_startup_launcher_contracts$'
```

`game_first_run_contracts` and `game_boot_unwind_contracts` are registered on macOS only.

## Do not break

- Retail only: missing data exits 1 with `hp2_import` guidance, except from the macOS app
  bundle, where first run offers the chooser. Never fall back to prototype data.
- Startup requires the verified retail index token; `--mod=` needs an explicit path.
- Teardown order in `BootHost` and the exit code from `boot::finish`.
- Keep the default feature `script-interpreter`; `HP2_SCRIPT_MODE` rejects unknown values.
