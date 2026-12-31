# Windows test gaps (known failures)

The Windows CI jobs run strict `cargo test --locked --workspace`. Later steps run
under their own conditions so the artifacts and data-none CTest evidence can still
be produced when workspace tests fail.

The `win/test-port` track through `ebdfd8b` reported a passing
`cargo check --locked --workspace --tests` on Windows x64, Windows ARM64, and
macOS. Native CI still has to run the linked workspace tests after integration.
`retail_script_no_vm` is selected separately by CTest with
`--no-default-features --features=retail-no-vm-contract`, retains its compile
error with `script-reference`, and requires verified retail data. Neither
workspace compilation nor data-none CI qualifies that test.

## Historical test compilation failures before the test port

Evidence: `cargo build --locked --workspace --tests --keep-going` for
`x86_64-pc-windows-msvc` (cargo-xwin 0.23.1, Rust 1.99.1) after `windows-support` was
merged, compared with the same command on the macOS arm64 host. That merge made the
`hp2-bootstrap-paths` lib tests compile for Windows. The Windows-specific causes are Unix-only test
code: `std::os::unix` (symlinks, permission modes, `OsStrExt`, `ExitStatusExt`),
`std::os::fd`, `libc` signals, `STDERR_FILENO`, `pipe` and `swprintf`. They also
include 16-bit `TCHAR` (`u16` on Windows, `u32` on macOS/Linux) in the
`console_ini_*` helpers.

Fail only on Windows (16):

| Package | Target | Errors |
| --- | --- | --- |
| hp2-core | lib test (blocks `core_windows_path_forms`, `core_windows_root_forms`) | 6 |
| hp2-core | test `unix_signal_contracts` | 9 |
| hp2-core | test `vm_string_contracts` | 1 |
| hp2-engine | lib test | 36 |
| hp2-engine | test `console_ini_hgame_research` | 1 |
| hp2-engine | test `console_ini_hgame_save_failure` | 1 |
| hp2-engine | test `console_ini_hgame_transaction` | 1 |
| hp2-engine | test `engine_package_load` | 1 |
| hp2-engine | test `lumos_probe` | 1 |
| hp2-engine | test `native_context_result_contracts` | 1 |
| hp2-engine | test `native_script_frame_free_engine_native_contracts` | 1 |
| hp2-engine | test `s4_retail_pawn_animation_natives` | 1 |
| hp2-engine | test `settings_config_contracts` | 3 |
| hp2-engine | test `spell_runtime_contracts` | 1 |
| hp2-engine | test `stock_display_mode_retail_metadata` | 1 |
| hp2-engine | test `stock_fps_menu_retail_metadata` | 1 |

Fail on macOS too, with additional Windows-only errors (12). The macOS count comes
from the feature-unified workspace build; CTest selects features per test:

| Package | Target | macOS → Windows errors |
| --- | --- | --- |
| hp2-engine | test `console_ini_hgame_loaded_get` | 1 → 2 |
| hp2-engine | test `console_ini_hgame_real_vm` | 1 → 2 |
| hp2-engine | test `console_ini_hgame_vm_global_set` | 1 → 2 |
| hp2-engine | test `console_ini_hgame_vm_other_options` | 1 → 2 |
| hp2-engine | test `console_ini_retail_numeric_enum` | 7 → 10 |
| hp2-engine | test `console_ini_retail_restart` | 4 → 6 |
| hp2-engine | test `console_ini_retail_selectors` | 1 → 2 |
| hp2-engine | test `console_ini_transactional_runtime` | 7 → 10 |
| hp2-engine | test `native_script_gameplay_contracts` | 1 → 3 |
| hp2-engine | test `script_aot_allocation` | 1 → 3 |
| hp2-engine | test `script_binding_differential` | 1 → 3 |
| hp2-engine | test `stat_log_vm_native_owner_contracts` | 2 → 5 |

## Historical cross-platform compile blockers

Before the test port, these also stopped `cargo test --workspace` on macOS and Linux:

- `hp2-core` test `script_post_call_hook`:
  `tests/script_post_call_hook/assignment_value.rs` includes
  `crates/hp2-engine/src/ui_sports_style.rs` through `#[path]`, and that file is not
  in the repository.
- `hp2-core` test `retail_script_no_vm`: its `compile_error!("retail_script_no_vm
  must run without script-reference")` fires when workspace feature unification
  enables `script-reference`, as `cargo test --workspace` does.

A further 15 `hp2-engine` integration tests fail to compile with the same error count
on macOS and Windows when every workspace feature is unified. They are
`actor_audio_vm_native_owner_contracts`, `actor_file_transfer_owner_contracts`,
`actor_file_vm_native_owner_contracts`, `actor_iterator_owner_contracts`,
`actor_screenshot_vm_native_owner_contracts`, `actor_script_vm_native_owner_contracts`,
`console_ini_routing`, `console_vm_native_owner_contracts`,
`decal_vm_native_owner_contracts`, `native_script_frame_free_actor_contracts`,
`pawn_move_vm_native_owner_contracts`, `pawn_native_ai_owner_contracts`,
`pawn_path_vm_native_owner_contracts`, `pawn_reach_owner_contracts` and
`scripted_texture_vm_native_owner_contracts`. They are not Windows gaps.
Whether each compiles with the features CTest selects for it was not checked here.

## Native Windows CI evidence before the runtime merge

[CI run 52967834624](https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc/actions/runs/52967834624)
built and checked the ZIP and installer on both architectures. The data-none
CTest selection had 144 failures out of 289 on x64 and 143 out of 289 on arm64.
The workspace test, data-none CTest, and strict Clippy steps all failed.

- **Compile failures:** 120 CTest entries on x64 and 120 on arm64 reported a
  Rust compile failure, including repeated selections of the same crate test
  binaries. This includes the two all-platform issues above. Pre-merge Clippy
  also failed compiling the `hp2-bootstrap-paths` lib tests; the same strict
  Clippy command passed locally for both MSVC targets after the merge.
- **Test and tooling portability:** Unix-only Python helpers (`resource`,
  `os.uname`, and executable-script fixtures), POSIX permission assertions,
  path spelling assertions, the missing Pillow dependency, and the
  `native_free_*` Ninja command parser all produced failures. The generated
  header failures also reproduce on the macOS baseline. The CTest registration
  for `ucc_help_smoke` now includes the executable suffix.
- **Importer behavior:** The importer rejected its own generated overlay because
  `walk_output` in `crates/hp2-import/src/output.rs` used native backslashes for
  file keys, while `validate_output` expected slash-delimited asset paths.
  The installer smoke and importer usage check do not exercise an actual import.
- **Runtime tests needing triage:** The arm64 log reports bit-exact skeletal
  fixture mismatches and a missing reflected `Object.GetStateName` declaration
  in `core_script_execution_disabled`. These observations predate the runtime
  merge. The actor file-transfer test fails earlier on its POSIX-specific
  `strip_prefix("/")` fixture.
