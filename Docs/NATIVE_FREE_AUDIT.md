# Native-free audit: LLVM support and evidence limits

The audit remains fail-closed. It now supports LLVM bitcode in selected Rust
library archives. This does **not** establish complete binary-crate coverage or
qualify a default change to LTO.

## Desktop game and helper boundary

The desktop game uses Rust window/input middleware (winit/gilrs) and a Rust
positional/HRTF/surround mixer. SDL2, OpenAL, nativefiledialog and the native
Ogg/Vorbis/Squish libraries are no longer desktop build/link dependencies.
OS GUI, graphics, audio and text libraries remain system dependencies.
The separate `hp2_import` helper still links pinned native archive/compression
libraries; its native-source allowlist is intentionally distinct from the game.
Python build, qualification and data-conversion helpers are permitted.
This dependency cutover does not resolve the audit coverage limits below.

### Runtime cutover evidence

macOS arm64 Release (`native-window`, `native-audio`, `renderer-wgpu`,
`text-coretext`) was exercised against the private, checksum-verified retail
overlay at `out/ai-modernization-20261122T150638Z/retail`, not prototype data.
Evidence lives under `out/game-rust-runtime.ITZblnvI/`:

- `build-runtime-final06.log` and `mac-game-identity-final06.txt`: successful game
  build; linked libraries are OS libraries/frameworks, without SDL or OpenAL.
- `native-audits/native_free_game-final06.log`: selected game-closure audit passed
  for the final macOS executable. Audit coverage limits remain recorded below.
- `retail-title-actions04/`: complete title/options/bindings navigation and
  cinematic-bars persistence passed, with 40 captured frames.
- `retail-menu-pixel-comparison04.json` and `retail-menu-comparison04.png`: selected
  captures compared with the frozen prior **Rust** build, not a C++ parity oracle.
  Main, Options and Audio were pixel-identical; other pages include current
  controls and windowless capability differences.
- `native-surface-audio04/`: actual native-window retail startup presented 139
  frames; CoreAudio reported active output IO for the game PID. This proves an
  output stream, not physical headphone/surround playback or sample equivalence.
  The rebuilt executable also passed native startup/capture and active CoreAudio
  IO checks (`native-surface-audio06/`, `native-surface-audio-awake07/`), but those
  desktop sessions reported all 140 frames occluded, including after an OS
  user-activity request made a display active. Their captures were inspected;
  they do not prove renewed onscreen presentation for the final binary.
- `retail-save-reload04/`: `Adv1Willow.unr` saved to private slot 9 and loaded
  `Save9.usa` successfully through real replayed F5/F9 bindings (`-nosound`).

The generic smoke report labels that last direct-engine run `data-none`; its
explicit `-datadir`, startup log and separately verified overlay establish the
retail input. That report-label discrepancy is not a data-profile qualification.
Linux results and first-failure logs are retained separately under `linux-x64/`
and `linux-arm64/`; the macOS observations do not qualify either Linux target.

Linux arm64 native unit gates passed: `verification_audio_contracts` (92 tests),
`platform_live_display_mode_native` (12) and `game_controller_native_contracts`
(35). The game build exhausted the remote host's 1.5 GiB temporary filesystem
before producing an executable, even with one job and debug info disabled.
`linux-arm64/final-logs.tar.gz` retains that failure and the passing gate logs.
These unit results do not qualify Linux arm64 retail startup, native presentation
or actual OS audio output; the default shipping profile was not built there.

Qualification exposed and corrected a macOS monitor-enumeration bug: winit's
active-display list was empty while CoreGraphics still reported the window's
display online. `display_workarea` now obtains the real online display index;
it does not invent a monitor. `mac-native-display-inventory06.json` retains the
observed active/online discrepancy, and
`contracts-final04/display_command_routing-after-space06.log` passes all five
native transaction cases after that correction.

Native rollback fixtures now capture and assert their expected restore warning
instead of blocking unattended runs on an OS modal. Production error dialogs
are unchanged. The retail nested-load fault fixture observes both interpreted
and compiled function-entry events; its original error and rollback assertions
remain intact (`retail_resolution_callback-after-observer06.log`).

The first broad Cargo audio-unit selection also linked unrelated integration
executables and exhausted local disk space. `audio_contracts` now uses `--lib`;
no audio assertion was removed. First-failure logs remain in `contracts-final04/`.
Only fresh executables produced by that task and an incomplete task-owned ARM
cache transfer were reclaimed; the executable receipt is
`removed-task-generated-unrelated-test-binaries06.json`. Post-correction runs
use the `-after-space06.log` suffix rather than replacing failure evidence.

After that storage correction, the exact named CTest gates passed:
`display_command_routing`, `audio_contracts`,
`actor_audio_vm_native_owner_contracts`, `game_boot_unwind_contracts`,
`game_first_run_contracts`, `game_state_reporter_lifecycle_contracts`, and
`canvas_compatibility_contracts`. The audio pause/resume backpressure regression
also passed in an isolated child (`audio-pause-backpressure04.log`).

Linux x64 was exercised natively in a private Debian 13 container with Xvfb,
Mesa software Vulkan and bitmap text. The final game
(`0eb9e7bd6b46753b5781bf87a4cc7b6ede48e1d8261ca342af4582870f3f5c97`)
loaded the independently rechecked 490-file retail inventory and `Startup.unr`,
exited 0, and presented 500 frames with no occlusions or presentation failures.
The retained title capture was inspected. This is not physical-GPU acceptance.
`linux-x64/dependencies-final.log` records shipping Rust features and
`ldd`/`readelf`: no SDL, OpenAL or NFD dependency. Linux system GUI, input and
audio libraries remain OS dependencies, not rewritten game middleware.

Linux audio qualification caught a real Pulse bug: an 88,200-byte request
received a 65,472-byte shared-memory block and never completed its prebuffer.
The callback now fills the entire request in bounded, frame-aligned blocks.
Its partial-block/error-progress regression passed. The production-source
440 Hz probe then produced 251,260 nonzero samples through a Pulse null sink
and 9,574,976 nonzero bytes through ALSA file/null. The retail title stream was
uncorked but silent; it is not the nonzero-output proof. These virtual-device
checks do not establish physical headphone, surround or speaker behavior.

The exact Linux gates `verification_audio_contracts`,
`platform_live_display_mode_native`, `game_controller_native_contracts`,
`display_command_routing`, `retail_resolution_callback_contracts` and
`wgpu_background_capture_contracts` passed individually. Test builds used
`debug=0`, not the default test profile. Commands and first failures remain in
`linux-x64/{final-gates,platform-gates,audio-gates,display-gates,runtime-fixed,audio-probe-fixed}.sh`
and their logs. `linux-x64/final-evidence.tar.gz` has SHA-256
`98cb56b00ba82dc38e44928c1642601684532d66587f14192f071df2225fa1aa`.

## Toolchain and first configure

The Rust pin remains `1.99.1`; `rust-toolchain.toml` requests `llvm-tools` alongside
clippy and rustfmt. CI and release toolchain installation must explicitly install
`llvm-tools`. The checker selects `llvm-nm` from the sysroot of Cargo's selected
compiler and checks its LLVM version. It does not fall back to Apple's older nm
when that tool cannot inspect current LLVM bitcode. Archive validation also uses
the matching `llvm-ar`.

CMake reads File API queries before it executes CMakeLists.txt. A query written
from a module during the first configure is too late. Desktop CI and release
workflows therefore seed the query first. For a new local build tree:

```sh
mkdir -p out/macos-arm64/.cmake/api/v1/query
touch out/macos-arm64/.cmake/api/v1/query/codemodel-v2
cmake --preset macos-arm64
cmake --build --preset macos-arm64 --target hp2_verification_binaries
for name in native_free_producer_contracts native_free_import native_free_ucc native_free_game; do
  ctest --preset macos-arm64 --no-tests=error --output-on-failure -R "^${name}$" || exit "$?"
done
```

Use the matching Linux preset and build directory on Linux. A macOS result does
not qualify Linux. The new query-preparation regression runs real fresh CMake
fixtures for all desktop workflow configure blocks; it is not a Linux product test.

## Provenance replay

The Cargo capture proxy retains its selected command, environment subset, Cargo
JSON events, artifact hashes, and build-script output hashes. Schema **3** records
absence semantics for all controlled variables, including `HOME`,
`RUSTUP_TOOLCHAIN`, compiler selectors, profile overrides, and incremental state.
Replay clears audit-time controlled variables before applying the record. Compiler
discovery also forwards the selected invocation's Cargo `--config` arguments.

Earlier capture schemas are rejected, not silently upgraded. After changing the
capture schema, preserve the old records and rerun the actual producer with the
same intended flags before auditing. Copying a version number into an old JSON
record does not establish the missing evidence.

`llvm-nm` can report success while skipping an unrecognized archive member. The
checker therefore compares all `llvm-ar` member names and multiplicities against
nm's output headers. An exact member-specific `no symbols` notice is acceptable
only with matching member/header evidence. Arbitrary diagnostics, malformed
members, missing artifacts, and missing provenance remain failures. A general
stderr suppression or `--quiet` alone is insufficient.

## Evidence and unresolved limits

The macOS arm64 producer-contract suite passes 41 tests, including malformed
bitcode, invalid embedded members, declaration-only members, tool diagnostics,
compiler precedence, Cargo configuration replay, and present/absent `HOME` cases.
Evidence is retained under `out/task-20261111/Artifacts/lto-audits/`.

A private fat-LTO build succeeded with 1 codegen unit and incremental compilation
off. Earlier product-audit failures and subsequent schema-1 passes are preserved.
Those records predate the final selector fixes. Schema-2 recapture rebuilt selected
artifacts; importer stayed byte-identical, while UCC and game changed. Changes in
fire/engine/wgpu inputs support an explanation, but the initial build did not hash
every source file at compilation. These builds are not established as equivalent
performance inputs.

Final schema-3 recapture and the 3 exact product audits passed once each. Every
record contains HOME, fat LTO, 1 codegen unit, and incremental compilation off.
All selected products rebuilt (`fresh=false`); executable hashes and complete
artifact-hash maps match schema 2. The 1,033 first-party source/manifest hashes
match before and after the build. These results qualify those private archive
checks, not the coverage limits or runtime/performance acceptance below.

Two coverage limits remain:

1. The current Rust symbol scan selects first-party `.rlib` files, not a separately
   captured binary-crate `main.rs` object. A forbidden ABI reference only in the
   binary crate can escape that scan. A future fix must bind the actual compiler
   invocation and emitted object to the linked executable and retained provenance.
2. Compiler selection does not yet bind the original compiler binary contents
   against later toolchain replacement. Recording an environment selector or
   checking the current LLVM version is not that identity proof.

A real fat-LTO probe confirmed that `--emit=obj,link,dep-info` retains the normal
executable and dep-info and emits an inspectable object. Cargo's JSON event did
not name that object. A cached rerun reported `fresh=true` but did not recreate a
removed object. A future sidecar implementation must reject missing/tampered
objects rather than treating a fresh Cargo result as proof of their presence.

Do not call the audit complete, enable LTO defaults, or claim a speedup from
compilation or archive checks alone. Matching behavioral, performance, data-profile,
and acceptance evidence is still required.
