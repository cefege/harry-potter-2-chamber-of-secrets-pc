# Architecture navigation

This is a map of the current in-place Rust port, not a completion claim. Start with [AGENTS.md](../AGENTS.md) for repository rules, [RUST_STYLE.md](RUST_STYLE.md) for port constraints, and [WORKER_CONTRACTS.md](WORKER_CONTRACTS.md) for task handbacks. Check the current source and test registration before each task; this tree can change during parallel work.

## Products and crates

`Cargo.toml` includes `crates/*`. `Build/CMake/HP2Targets.cmake` imports these products through Corrosion:

- `hp2-game` builds the `hp2_game_rust` game executable (no startup launcher UI).
- `hp2-ucc` builds the `hp2_ucc_rust` tool executable.
- `hp2-import` builds the `hp2_import` CLI with its `archive` feature. The CLI is a thin front end over the crate's library (`hp2_import::import(&ImportRequest, ..)` → `Result<(), ImportError>`), which iOS/Android first run calls in-process without `archive` (folder import only).

The 19 workspace packages, under `crates/`, are:

| Package | Start here for |
| --- | --- |
| `hp2-abi` | Shared ABI value types |
| `hp2-audio` | Rust mixer, positional/HRTF/surround audio and OS output |
| `hp2-bootstrap-paths` | Data-root and overlay path policy |
| `hp2-codecs` | EA-XA, DXT1 and Vorbis codecs |
| `hp2-core` | Core objects, archives, configuration and VM |
| `hp2-engine` | Engine, world, input and runtime owners; authored spell policy in `gameplay/`, frozen-layout adapters in `gameplay/retail/` |
| `hp2-ffi-support` | FFI guard and logging support |
| `hp2-file-hash` | File SHA-256 and byte count |
| `hp2-fire` | Fire texture behavior |
| `hp2-game` | Game entry point and boot host |
| `hp2-import` | Game-data importer |
| `hp2-ini` | Importer INI generation |
| `hp2-launcher` | Boot sequence policy, settings store (no launcher UI) |
| `hp2-mobile` | iOS/Android entry symbols (`hp2_ios_main` staticlib, `android_main` cdylib) over `hp2-game`'s phone-only library; empty elsewhere, compile-only |
| `hp2-platform` | Window, input and platform services |
| `hp2-render` | Scene, canvas and text rendering logic |
| `hp2-ucc` | UCC tool entry point |
| `hp2-script-aot` | Generated compatibility catalog (`Build/script_aot.py`); frozen inputs in `Build/ScriptInputs/retail-v1`, never an authored gameplay edit surface |
| `hp2-ui` | Reactive in-game UI toolkit (signals, layout, widgets, draw list); no engine dependency |
| `hp2-wgpu` | GPU renderer and driver policy |

A policy decides ordering and behavior; an owner holds or controls actual state and resource lifetimes. An adapter translates between these and a host or SDK. Names alone do not prove ownership: trace the production call path and resource teardown. In particular, `crates/hp2-platform/src/lib.rs` and `crates/hp2-wgpu/src/lib.rs` describe native SDK leaves and retained state; a policy test does not prove that a production owner was replaced. The current port still contains native interfaces and compatibility constraints; do not assume all historical shell descriptions describe the current build graph.

### Retail player script execution

The desktop game and WebAssembly runtime run the authenticated retail
UnrealScript bytecode through the Rust interpreter (`hp2-game` default feature
`script-interpreter`, which enables `hp2-engine/retail-bytecode`). Gameplay
changes start in UnrealScript. Demos and unrecognized builds are not admitted.

The compiled Rust script catalog (`hp2-script-aot*`) is a comparison backend
only and is strictly opt-in. `hp2-engine`'s default feature is `retail-bytecode`,
the same interpreter the player uses; `hp2-ucc` defaults to it too (feature
`script-interpreter`, `ucc_owner::run`). Build the catalog with
`--no-default-features --features compiled-scripts` on `hp2-game` or `hp2-ucc`
(`ucc_owner::run_compiled`), `--features compiled-script-catalog` on `hp2-engine`,
or `bash Build/build_web_rust.sh --compiled` for the browser; see
[BUILDING.md](BUILDING.md). With the catalog, `EngineOwner::new` and
`EngineOwner::new_with_content` install the function, state, and replication
catalogs against the same authenticated packages. The root `Cargo.toml` lists the
hand-written crates as `default-members`, so a bare `cargo check`/`clippy`/`test`
never compiles the generated crates.

Tests that construct `EngineOwner::new`, read `compiled_script`, or compare the
catalog with the reference VM are gated on `compiled-script-catalog` (`#[cfg]` in
the library, `required-features` for integration tests). This includes the shared
retail fixture `render_owner::render_test_support::owner`, so most retail-data
unit tests need the feature. Every CTest registration that used to rely on the
old default passes `--features=compiled-script-catalog` explicitly; the two
`--no-default-features` registrations still build neither backend.

The VM's struct-member opcode sizes and destroys its temporary from the
*operand's* reflected aggregate type, not the type that declared the member.
For instance, reading inherited `Vector.X` from a `Plane` still evaluates a
complete `Plane`; reserving scratch for only `Vector` corrupts the allocation.
`native_script_vec_bridge` exercises the frozen `Core.Object.PlaneV` constructor
through the interpreter and checks all four return components.

### Authored gameplay boundary

`hp2-engine::gameplay::flipendo` owns the readable target-side Flipendo policy
and immutable tuning. Its retail adapter alone owns packed fields, offsets and
native-call ordering. With `compiled-script-catalog`, the game and UCC install
5,562 function descriptors: 5,561 generated plus the authored
`HGame.HChar.HandleSpellFlipendo` descriptor (the adapter and this descriptor
exist only with that feature);
the generated state catalog is unchanged. The generator validates
`Build/script_gameplay_ownership.json`, omits the owned executable body, and
emits its frozen metadata constructor. `production_script_bindings()` composes
the single catalog statically, without filtering or allocation at startup.

`native_script_flipendo_contracts` exercises the exact reflected declaration,
subclass `Super`, default/tuned forces, reentrant field reads, null diagnostics,
native ordering and partial errors against the test-only retail reference.
`script_gameplay_ownership_contracts` checks ownership admission;
`script_aot_input_contracts` and `script_aot_regeneration` qualify the pinned
offline inputs and generated output. See `Build/ScriptInputs/README.md` for the
explicit refresh workflow. Historical migration records below remain evidence
of their original stages, not the current authoring interface.
The AOT model also preserves `stock_input_fix.rs`'s existing mouse-inversion
repair: only the SHA-256/shape-pinned retail `MouseInvertChanged` persistence
operand lowers to `MouseInvertCheck`, independently of auto-center. Frozen input
bytes and binding identity stay original; unknown handler shapes fail closed.

### Explicit content admission

The shipping `BootHost` removes repeatable `--mod=PATH` arguments before legacy
command forwarding; bare/empty switches are errors and no directories are
discovered automatically. Bootstrap retains an opaque `VerifiedRetail` index
only after manifest/checksum and indexed-byte verification. Shipping startup
requires that token; legacy/unverified roots require `hp2_import` instead.

`hp2-engine::content_profile::LoadedContent` validates strict `mod.ini` sections
using the existing `hp2-ini` lexer, sorts IDs, rejects conflicting field/package
owners and protects retail/user roots. The desktop player installs immutable
Flipendo tuning before class defaults and passes generic identity and prepared
package data into `CoreOptions::content_profile`. The browser does not select
external mods. Non-launch embedding
and fixture constructors explicitly pass `None`. Startup reports selected
IDs/versions and the length-prefixed semantic fingerprint; paths, comments and
the executable are not fingerprint inputs.

`Examples/Mods/strong-flipendo/mod.ini` is a complete tuning-only example:
horizontal scale2, vertical scale1.5. Admission does not mutate the retail root.
`content_mod_contracts`, `content_mod_argument_contracts`,
`content_mod_ini_contracts` and `paths_bootstrap_contracts` cover this boundary.

Texture claims replace only existing indexed `.utx` packages with the same GUID
and exported object paths/classes. Only `Core.Package`, `Engine.Texture` and
`Engine.Palette` exports are eligible; procedural/scripted textures, script and
map packages are rejected. Core resolves the admitted logical stem before
generic/direct searches, including expected-GUID requests. The first linker
moves the admitted package parts into its owner; a later reopen must match the
canonical source path and admitted byte digest. Neither lookup failures nor GUID
mismatches fall back to retail bytes. `content_package_override_contracts`,
`content_texture_admission_contracts` and `content_texture_gpu_contracts` cover
resolution, rejection and real GenFX palette decode/upload/render/readback.

Unmodded saves retain the existing root. Selected content uses
`<save-root>/Profiles/<fingerprint>/`, chosen by the native runtime path owner
before slot, cache and search initialization. `Core.System.SavePath` remains the
single active root; existing save, load, thumbnail, hub-cache and asynchronous
save owners derive their paths from it. A new namespace records content/save
schemas, base identity and sorted mod IDs/versions in `content.ini` (versions are
hex UTF-8). Existing missing, inconsistent or symlinked records are rejected,
never adopted or overwritten. No old saves are moved or deleted.

The loader admits saved packages only within the canonical active root, before
cached-linker returns. Unmodded lookup also excludes its nested `Profiles`
directory; explicit foreign paths and symlink escapes report a save-context
mismatch. `content_save_profile_contracts`,
`content_saved_package_admission_contracts` and `core_runtime_paths_contracts`
cover metadata integrity, resolver/linker admission and native slot/cache routing.

Authoring entry point: [MODDING.md](MODDING.md) maps tasks to owners, documents
the complete Flipendo example, eligible prebuilt texture packages, semantic save
contexts and the additional-function cutover checklist. Maintained process
witnesses are `Tests/CurrentSaveSmoke.py` (warm/resave/cold and profile isolation)
and `Tests/RetailSurvivalSmoke.py` (all 42 indexed maps, native wall clock).
They share read-only JSON inventory/index verification in `RetailSmokeInputs.py`
and the existing `Build/game_test.py` process owner, not another supervisor.

## Platforms and features

`CMakePresets.json` contains macOS arm64, Linux arm64 and Linux x64 presets. Configuration and platform prerequisites are in [BUILDING.md](BUILDING.md); verify the relevant preset and installed SDK. Cargo features are not interchangeable with linked runtime support:

- `hp2-engine` exposes `native-window`, `native-window-test-support`, `native-audio`, `renderer-wgpu`, `text-coretext` and `text-freetype`; `hp2-game` requests `native-window`, `native-audio`, `renderer-wgpu` and `text-coretext`. Inspect platform conditionals and actual linkage before claiming a provider works on a platform.
- `hp2-platform`'s `native-window` enables winit/gilrs and system window/input integration; there is no SDL or nativefiledialog feature. `hp2-audio`'s `native-audio` enables OS output for its Rust mixer, not OpenAL. `hp2-render`'s `coretext` / `freetype` expose system text bindings. `hp2-import`'s `archive` needs libarchive linkage and is enabled only for the `hp2_import` CLI; the library builds without it (and for `aarch64-apple-ios` / `aarch64-linux-android`), where an archive request fails with `ImportError::ArchiveUnavailable`. CMake supplies importer dependencies; Cargo owns game middleware. Bare Cargo compilation does not establish native runtime behavior; `--all-features` is not a supported portable qualification.
- OS conditionals (`cfg` on `target_os`, `windows`, `unix`, ...) live behind named seams: `hp2_core::sys` and `hp2-core`'s platform modules, `hp2-engine`'s `build.rs` capabilities (`hp2_text_coretext`, `hp2_metal_view`, `hp2_browser_host`, `hp2_has_fork`, ...) and `src/sys.rs`, `hp2-audio`'s output files, and the platform crates (`hp2-platform`, `hp2-game`, `hp2-mobile`, `hp2-bootstrap-paths`). `cargo xtask os-cfg` enforces [`Build/os_cfg_allowlist.toml`](../Build/os_cfg_allowlist.toml); see "OS conditionals" in [RUST_STYLE.md](RUST_STYLE.md).
- The CI web job uses the `web-cpp-freeze` checkout, not the current Rust port (`.github/workflows/ci.yml`).

## Domain to test navigation

These are registered names in `Build/CMake/HP2Targets.cmake`, not claims that they passed. Inspect their commands and prerequisites before choosing them.

| Change area | Starting CTest names |
| --- | --- |
| Core configuration | `core_config_safety` |
| Script metadata input identity | `core_gc_script_metadata_contracts` (explicit retail `HP2_TEST_DATA_ROOT`; metadata-only, not native-local GC proof) |
| Metadata-only execution and retained package identity | `core_script_execution_disabled`, `core_script_package_identity` |
| Saved-level clock restoration and fade arithmetic | `load_map_clock_contracts` (scalar, data-none); process reload evidence must identify the actual executable and retail save |
| Actor save lifecycle and actual commit notifications | `save_completion_contracts`: real saved-package consumer plus commit/reap contracts; nonzero retail inventory carry additionally needs real save/reload/travel evidence |
| Input and world collision | `input_binding_runtime`, `engine_world_collision_contracts` |
| Audio | `audio_contracts` |
| Import | `importer_parity` |
| Canvas/text | `canvas_native_text_scalar_contracts`, `canvas_compatibility_contracts` |
| Renderer / process | `renderer_smoke_wgpu`, `game_test_contract` |

Some tests are registered only when data or other prerequisites exist. Check the configured test list and labels; absence is a configuration gap, not a pass. The test wrapper sets `HP2_ARTIFACT_DIR` and isolated environment variables. Report the data profile and exact artifact path.

Package-identity fixtures that exercise an empty compiled catalog must use
`CoreOwner::with_native_classes_context_and_scripts` with explicit empty tables.
`CoreOwner::new` installs Core bindings; adding the same bindings again tests
duplicate installation rather than package admission. `core_script_package_identity`
checks frozen identity independently of catalog population and before publication.

Server travel in `game_tick_owner` resolves the current `GLevel` and `LevelInfo`
after synchronous `browse` before clearing `NextURL`. `game_load_map_owner` can
replace the world and collect the former level during that call; pointers into
the old world must not survive it. Preserve the post-browse clear ordering and
FString/FURL/travel-map cleanup on errors.

`game_save_owner::save_game` waits for any pending save child before dispatching
`PreSaveGame` to live level actors in the parent. Their script-owned status mirrors
are therefore current before synchronous serialization or the copy-on-write fork.
`PostSaveGame` runs in the live parent after logical capture returns, not in the
child and not after waiting for disk I/O. A **Game Saved** notification still requires
an actual primary-package commit or a successfully reaped background save.
`save_completion_contracts` reloads a real package to distinguish the captured
pre-save mirror from later post-save live state. Harry's original pre-save script
clears `PreviousLevelName`; authored entry must be proved at the travel/SmartStart
consumer, not by requiring stale text in a later save.

The viewport constructs its Canvas with explicit `RF_TRANSIENT`, even when the
retail Canvas class metadata omits `CLASS_Transient`. A script's retained Canvas
reference must not pull that private viewport resource into a level save; the
existing save mapper writes the private transient reference as null.

`ULevel.time_seconds` is an opaque eight-byte native fixed-point `FTime`, whereas
`LevelInfo.TimeSeconds` is binary32 seconds. `game_load_map_owner` clears and restores
the former through `game_load_map::level_time_bytes` and `hp2_core::time::from_float`.
Writing an IEEE-754 double's bits into that field corrupts the script clock and loses
sub-second progress, including the mouse-smoothing release window. Preserve the
representation at this boundary; do not compensate by changing input or save data.

Load fades draw with `Blit=false`. WGPU submits those frames without presenting
them, then invalidates the surface configuration: the pinned Vulkan backend does
not release discarded swapchain images. The next lock recreates the swapchain
instead of exhausting its images and timing out on every subsequent frame.
Replacing an unfinished frame has the same invalidation requirement.

`CoreAccess::localize_text` returns counted UTF-32, not a NUL-terminated buffer.
Load, pending-connection and cancellation owners must append NUL before passing a
localized title to `game_engine_owner::set_progress`; otherwise its pointer scan
copies adjacent heap data into the pawn and subsequent saves.
`load_failure_progress_contracts` exercises canonical pawn messages, UTF-32 error
text, deadlines, and cancellation cleanup without replacing the current receiver.

Engine `params::TChar` uses Core's host `Tchar`: signed 32-bit on macOS arm64
and Linux x64, unsigned 32-bit on Linux arm64. TCHAR cursors, buffers and services
must share that type; ANSI assertion/localization callbacks use `libc::c_char`.
Fixed-width UTF-32 codepoint APIs and serialized UTF-16 bytes remain distinct.

`game_load_map_owner` preserves a selected `GAME=` class while parsing subsequent
unrelated URL options, matching `Parse`'s unchanged-on-miss contract. Clearing the
name on every option silently bypasses the requested class and its `GameInfo`
ancestry check. `load_game_options_contracts` covers option order, case, incompatible
classes, and successful explicit class loading through canonical URL/Core owners.

`DynamicLoadObject`'s `MayFail` parameter selects quiet diagnostics, not fatal
loading. Its frame-free bridge passes `LOAD_NoWarn` (`0x0002`) plus optional
`LOAD_Quiet` (`0x2000`), never a boolean as `LOAD_NoFail` (`0x0001`).
`native_script_frame_free_native_contracts` checks omitted/false/true optional
loads, missing/empty exports returning None, existing-object loading and malformed-name
errors through both interpreted and typed native callers. Empty names and trailing-dot
names use normal failed-load handling; `LOAD_Throw`, `LOAD_NoFail` and `-STRICT`
still rethrow or fail rather than silently succeeding.

A failed `StaticLoadObject`/`StaticLoadClass` reports through `object_load.rs`'s
`safe_load_error`, the original `UObject::SafeLoadError`. The order is: a Warning
unless `LOAD_Quiet`; a rethrow under `LOAD_Throw`; fatal under `LOAD_NoFail`;
otherwise a GWarn `Log` echo unless `LOAD_NoWarn`. `-STRICT` replaces the flags with
`LOAD_NoFail`. Texts are the retail `Core.int` `[Errors]` entries (`ObjectNotFound`,
`PackageNotFound`, `FailedLoad`, `FailedLoadObject`, `ConfigNotFound`,
`PackageResolveFailed`). Missing loads therefore log these Warnings in ordinary runs;
a missing package's text matches `Build/game_test.py`'s `package` failure pattern.
`StaticLoadObject` reports after its own `EndLoad`. A missing package is
reported first by `GetPackageLinker` (`FailedLoad`) and then by the object load.
`StaticLoadClass` loads with `LOAD_Throw` and reports the bare error again.
`ResolveName(Create=1)` creates every dotted prefix package under the caller's
outer **before** opening a linker. `StaticLoadObject` then normalizes that outer
to its top-level package; groups survive failed loads but do not constrain
`ULinkerLoad::Create`. Export selection uses the original hash-chain order and
an exact class/package pair across all groups (`INDEX_NONE`), with the original
Mesh-to-LodMesh fallback. Only after that does `StaticFindObject` try the existing
object table with `IsA`, not `ExactClass`.
With `LOAD_Verify`, an export hit returns the original all-ones existence
sentinel without creating or preloading that export, even if an object is
already cached. The sentinel is not a live object and must not be dereferenced
or used for `StaticLoadClass`'s ancestry check.

A null outer is not the transient package: without a filename, the file-loading
path fails with `PackageResolveFailed`; `LOAD_DisallowFiles` instead permits
existing-object lookup with the actual null outer. An existing outer chain
without a linker resolves its top-level package file. Sandbox rejection logs
`Sandbox` and discards the linker, but still permits an already existing object.
The default `UnrealI` → `UnrealShare` remap retries after `EndLoad`, unless
`LOAD_NoRemap` or an explicit filename prevents it.

Class ancestry mismatch follows `SafeLoadError` too: ordinary loads return null,
while throw/fatal flags retain their error policy. Retail `LoadClassMismatch`
has three placeholders but the original passes two arguments; Rust explicitly
uses an empty third argument instead of reproducing undefined vararg reads.
Exact message-byte parity for that undefined argument is not claimed.
`missing_loads_report_through_safe_load_error` and
`load_resolution_orders_packages_before_linker_and_preserves_fallbacks` in
`native_script_frame_free_native_contracts` cover diagnostics, package publication
order, root selection, cached sandbox fallback, remaps and mismatch policy.
`verify_load_checks_export_existence_without_creating_the_export` covers the
retail `Core.Object.DynamicLoadObject` declaration, subsequent ordinary loading
and verification of an already loaded export.

Viewport `EXEC` macro includes run depth-first in `camera_owner.rs` using a
local current text-buffer cursor and heap continuations only for nested files.
Each command retains the complete normal dispatch chain; files are imported
when reached, rooted until normal return and released in reverse include order.
Synchronous callback reentry remains synchronous and separately invokes the
driver. Earlier partial effects and rooted buffers on errors remain unchanged.
This removes native-stack growth from file inclusion itself, not callback or
GC recursion. Deep/cyclic includes can still exhaust heap or other resources;
allocation failure and native-stack-overflow behavior necessarily differ.
The three `camera_owner::render_host_contracts::exec_macro_` regressions cover
nested ordering/reentry, partial failure and 400 nested includes. Their
default-feature library qualification is not production-linked headroom proof.

## Runtime switches

`HP2_SCRIPT_MODE` is a desktop diagnostic switch. Unset or `production`
uses the build's default backend. `retail-bytecode` and `compiled-rust`
select a specific linked backend. Startup rejects unknown values and
unavailable backends, and logs the selected `<HP2_SCRIPT_BACKEND>` on stderr.

## Transitional script calls

Core's `script_binding`, `script_call` and `script_runtime` own immutable body
catalogs, marshalled views and pinned call roots. Cold binding checks the
canonical declaring export, retained package digest, complete function layout and
each declared receiver-field schema, including inherited properties;
function-tail caches use metadata and catalog epochs. Ordinary Rust bodies use
`NativeCall`, not `FFrame`. The temporary mixed path executes an unconverted VM
callee directly.

Every bound retail native (318 of 333 declarations) runs through the frame-free ABI
(`hp2_core::canonical_vm_native::FrameFreeNative`, registered by
`FrameFreeNativeSpec`): Core's 155 entries live in `core_frame_free_natives/`
(`CORE_FRAME_FREE_NATIVES`), Engine's 163 in the per-module `FRAME_FREE_NATIVES`
arrays listed by `engine_vm_native::ENGINE_FRAME_FREE_CATALOGS`. Interpreted
bytecode reaches a native through `core_vm::call_marshalled` (`core_vm_call.rs`); compiled, lowered
and callback callers build a `NativeCall` and enter `execute_native_script_function`.
Omitted optional arguments resolve through the spec's `default_for` at the
omission point (original `P_GET_*_OPTX` order), and caller-lvalue arguments not
declared `out` are listed in `FrameFreeReference` tables. RNG trace scopes open
before argument evaluation, so `Build/rng_equiv.py` traces stay byte-identical.
Only the 98 opcode-only tokens, the lazy `AndAnd`/`OrOr` bytecode route and the
unreachable orphan arms (543, 1030, 1031) remain frame-shaped; 15 retail
declarations (13 `Editor.BrushBuilder`, `OrthoRotation`, `ResetConfig`) have no
backend of either kind. `native_frame_free_registry_reconciliation` proves this
partition against the frozen retail packages.

The same gate also exercises the unavailable paths in a non-editor owner:
actual frozen `Pickup`, `VoicePack` and `BrushBuilder` construction must fail
before object publication. Correct-signature `OrthoRotation` and `ResetConfig`
calls use the owner's live transient-package instance, not a class/default
receiver, and must leave argument/return storage and both INI files unchanged.
These negative consumer contracts do not qualify the abstract script bodies
or invent implementations for the fifteen unavailable native declarations.

Arguments and constructed locals use canonical property ownership. Separate
return roots are published only after initialization. Raw managed writers check
`NativeCall::return_is_initialized` before constructing an output-only result;
nested ignored returns still need their own constructed discard destination.
The shared call scope retains admission, observation, copyback and teardown
ordering, including the original ordered function-error context boundaries.

Generated AOT calls (`script_aot::Frame::invoke`) keep only the parameter prefix
and separate return storage in caller-owned, 16-byte-aligned stack blocks; the
callee owns its locals. The offline generator sizes fixed calls from their target
and virtual/global calls from the frozen per-name dispatch domain. A resolved
signature outside those bounds fails before argument evaluation; there is no
heap-spill fallback. Parameter initialization never writes into callee-local
offsets beyond that prefix.

Direct calls in `Return` and ordinary `Let` write through the actual constructed
destination, retaining values already written before a callee-exit error.
`LetBool`, casts and arithmetic operands retain their own evaluation temporaries.
Output-only returned calls use bounded constructed scratch and move its value
only after a real write; `Return Nothing` and consumed bodies do not constitute
a write. Result-root readiness uses address-stable cells outside the mutably
borrowed `NativeCall`.

Generated expressions preserve dispatch error contexts separately from full VM
step contexts. Native argument preparation and teardown belong to the callee's
native boundary; execution/default failures are decorated by the common owner
without duplication. Context destination writes stay inside the leaf boundary.

Canonical VM and compiled event entries enforce a limit of 250 outstanding
entries independently of the resettable legacy diagnostic counter. Overflow
returns an error even when the Critical logger returns; reentrant overflow
reporting fails before invoking that logger again. Matching exits balance failed
entries too. This bounds admitted script-event nesting, not pre-entry argument,
redirect/remote callbacks or frame-free native recursion, and does not establish
a native-stack capacity bound.

Pilot AOT stack qualification covers retained compiler-owned frames and named,
provenance-pinned retail scenarios, not a universal engine-stack bound. Legacy
native-only recursion hazards remain explicit; neither attributed frame costs
nor successful scenarios prove arbitrary native paths safe. New storage shapes
and body waves require fresh qualification.

Raw `execute_event` result destinations must already be constructed. Typed
`NativeCall::new_output` permits an unconstructed destination only under its
writer/publication contract; it is not permission to pass an uninitialized
FString header to the interpreter or an uninstrumented raw callback.

Class-default receivers are class-owned buffers, not object-table entries.
Admission matches their exact address against a live canonical class without
dereferencing an arbitrary candidate pointer. Dispatch retains the actual buffer;
the common call-root scope roots its owning class instead.

Canonical null-receiver foreach calls warn, evaluate neither their arguments nor
their body, and resume after `IteratorPop`. Native iterator flags identify that
case; ordinary null contexts keep their existing skip/result-clear behavior.
Generated Rust lowers the same zero-iteration policy without decoding bytecode.
This is the separately approved correction to the old operand-as-opcode defect,
not a behavior-preserving transcription of that broken path.

Both VM and AOT statement guards use the shared process counter/reset policy.
The `-NoRunaway` suppression flag uses the existing NUL-terminated `ParseParam`
scanner, including its case-insensitive `-`/`/` flag syntax.

`native_script_vec_bridge` exercises authentic retail `Core.Object.Vec` with a
test-only binding. `native_script_call_contracts` compares mixed saved-package
calls, ordered aliased outs, direct-return partial effects on errors, rejection
of consuming returning calls, and resolved-function redirection. Its managed
fixture adds forty executions across VM/VM, VM/native, native/native and
native/VM calls: counted FString arguments/outs, owned locals, prefix/separate
and nested ignored returns, and scope-exit failure. It compares UTF-32
diagnostics and ordered function-error identities, not interpreter-opcode
history scaffolding or allocation addresses. The admission fixture compares
void pre-consumption, singular reentry suppression and success/error flag and
observation ordering. The packed-boolean fixture adds thirty-two executions
through VM and typed callers, including shared/different instance-bit aliases,
mask remapping, adjacent-bit preservation and failed-copyback suppression.
The VM argument bridge retains the actual lvalue mask before further evaluation;
copying with the callee's mask would read and overwrite the wrong caller bit.
`native_script_gc_contracts` collects during mixed-call reentry and function exit:
an object-bearing local and a freshly constructed separate return survive only
their active roots and become collectible afterward. `native_script_diagnostic_contracts`
compares VM and frame-free warning text, strict errors, suppression and overflow.
`native_script_string_contracts` checks canonical counted FString copying:
embedded NUL units, distinct empty representations and exact self-assignment.
The array fixtures compare fixed-dimension counted FString inputs, locals,
returns and aliased outs, plus by-value dynamic Vector arrays, through all four
VM/native call directions and success/error cleanup. GC fixtures additionally
retain fixed object arrays, dynamic object arrays, object-bearing struct arrays
and array-valued parameters across mixed reentry; after the call, their last
roots leave scope and the referenced objects become collectible. Synthetic
nested ignored fixed-array returns have a native-only witness: the VM statement
scratch initializes only one FString header, so that unsupported array-return
comparison is not executed. No retail array-return declaration was inventoried.
Remote/probe fixtures use canonical ClassOps routing and probe masks to compare
event-before-remote versus nested remote-before-probe/singular admission, remote
consumption/error partial effects, callback reentry and successful-only out
copyback. Native-hook fixtures exercise real named SetPropertyText and indexed
Log effects, script reentry from native output, error partial effects and
success-only post observers; native hook-registration rejection must not disturb
active script hooks. The separate retail frontend callback check exercises
marshalled Notify sender/event parameters, error recovery and ChangePage
redirection/post ordering through the actual modern UI owner.
The retail HUD callback check supplies a real Canvas and a begun-play actor world:
a nested border-height error propagates without changing height, the next event
updates the modern HUD, and dropping the hook restores the retail script body.
That modern HUD timing is not a stock-parity claim.
Further installed HUD witnesses cover state-resolved enemy-health admission,
nested-error/no-stock-replay behavior and guard removal. Challenge points cover
packed menu flags and Canvas position committed before a nested font error.
They observe actual body scopes, not FunctionEnter (which precedes consumption);
they do not qualify full health/score rendering.
The native count painter roots its saved Canvas.Font across nested getters,
successful restoration and error unwinding. A real collecting callback clears
Canvas.Font: both stock and installed paths retain the saved font only until
their caller unwinds. This contract uses the existing Core GC opt-level=1 test
profile; the unoptimized libtest metadata-traversal stack failure is retained
separately. Rooting does not restore Canvas state on an error.
Vendor drawing likewise roots its saved font and the selected Yes/No button
texture identities before position callbacks. Its collecting-error witness
removes all three reflected references, verifies stock/native keepalive and
post-unwind collection, and preserves the callback's mutations without replay.
Quidditch score and house-point tally have separate stock/native collecting-scale
witnesses: both saved fonts were lost only in the native path before the fix.
Each now roots its initialized font slot across callbacks and restoration/error
unwind. Their successful rendering paths are not qualified by those error tests.
Status-group traversal likewise roots its mutable current-item slot, matching
the VM's `siLoop` local. A real held ingredient group calls the cutscene layout
helper on a different receiver; its collecting-error witness removes the item
from both `siList` and the Level-owned actors array. Stock and fixed native paths
retain that item until unwind, reclaim an unrooted sentinel and preserve the
callback's removals and partial color assignment. Traversal still reads `siNext`
after callbacks; it does not snapshot or retain a separate future-item list.
A successful reserved-spacing case also replaces `siNext` during layout, then
collects at the replacement's real spacing getter. It verifies live-link traversal,
collection of the previous item after the rooted slot advances, replacement
keepalive, normal color restoration and collection after return. It does not draw
the children or substitute helper bodies.
The both-root shipping build also passed a private retail New Game→Entryhall→
Escape replay. Its two pause-summary captures are byte-identical to the frozen
Rust VM reference; earlier cinematic frames have unattributed scene differences.
This does not qualify vendor rendering, GC during successful drawing, independent
C++ parity, campaign completion or native/no-VM execution.
The later current-item-root rebuild repeated that private retail route; both
pause-summary captures also match the frozen reference byte for byte. Its scene
captures have unattributed differences and are not whole-scene parity evidence.
Ceremony score rendering retains the stock VM's `fontScore`, `ConsoleForFont`
and `sgHousePts` locals in initialized scoped object slots across status queries.
Real manager/group query callbacks can unlink the font and console and collect;
the retail regression proves both remain live until error unwind, then release.
Each cutscene subtitle invocation likewise retains its selected HUD before the
other receiver's height argument runs. The first root ends before the separate
late comment-HUD lookup: the retail regression retargets the HUD during a normal
first callback, collects, then verifies old-receiver release and second-receiver
survival at the comment callback. Actual shipping retail nonempty subtitles and
pause rendering also pass. Actual authored Entryhall ceremony painting is now
observed through the world texture update, native ceremony callback/root frame,
toolkit text target and canonical `DrawColoredText`; live house-point mutations
also appear on the plaques. Neither proves GC during completed whole-frame painting.
Bitmap glyph page Get/Lock can synchronously notify a ScriptedTexture actor and
reenter script before GPU submission. The shared subtitle/border painter and save
notification therefore root their initialized saved Canvas.Font across drawing.
A real bitmap-page-to-ceremony/status-query collecting/error regression reproduces
the native-only saved-font loss and verifies survival plus release after unwind.
The warning popup and spell-lesson round painter root their saved fonts at the
same bitmap-page callback boundary. The duelling selector uses one retained
toolkit view in ordered icon/hotkey phases: selection, fonts and spacing are read
at their original boundaries, the current icon local stays rooted until its next
assignment, and each hotkey saves/roots/restores Font only after its icon returns.
Actual stock/native collecting-error differentials cover both later icon choices
and the two frozen retail null-spacing diagnostics, including cursor identity.
The stock path also exposed a four-aligned packed FString header; its existing
data-pointer field is now read unaligned, without changing layout or storage.
An additional callback-null console exposed partial native-pointer clearing in
Core's null-context path. The bytecode's encoded result size remains unchanged;
direct Core now uses canonical property/return extents (including whole fixed
arrays), while the legacy service adapter retains its caller ABI. Scalar and
expanded Object/FString canaries cover both Context opcodes. Result typing never
executes the skipped expression; null warnings still precede cursor/result effects.
Actual frozen Engine registrations Spawn/Object, SetLocation/Bool and
GetRenderExtent/Vector also cover null-context native result extents; live
Spawn/SetLocation argument-entry controls distinguish the skipped branch.
The selector's lowered GetScaleFactor/DrawSpellIcon/DrawHotKeyText calls use the
shared Core nested-call admission/root/scope/hook owner with stack parameter
storage, not duplicated Actor admission. The owner resolves canonical redirects
and installed compiled targets before body selection, never running the source
closure under a redirected target's metadata. Its late font lookup reads only the
chosen nullable chain and preserves actual frozen function/cursor warnings,
including cascading Unknown and canonical Canvas TextSize/DrawText no-font output.
Eighteen stock/native collecting-error cases cover all three font branches,
null Console/Player/PlayerHarryActor and the separate null-Level admission error.
These selector cases do not install production script bindings. Separate warning
and lesson contracts complete a real bitmap glyph → scripted-texture status query
→ collection → canonical GPU draw/unlock/readback with saved-font restoration and
release. Controlled stock/native leaf paints have identical complete RGBA output;
their visible images are retained and inspected. The headless fixture publishes
its genuine device through the existing driver leaf before drawing. This is not
whole-HUD/campaign rendering or production native-no-VM acceptance.
A private retail save shows the non-modal Game Saved toast and its later expiry;
that surface run does not observe the fork/reap stack or qualify failed saves.
Font measurement alone is not this callback boundary. Native caller roots do not
replace script gameplay or state dispatch.
Mirrored painting releases the view-registry borrow before script-backed text
measurement, drawing and log callbacks; only owned requests/commands and the
shared metrics handle cross them. A retail `TextSize`-scope reentry witness
reproduced a consumed-but-lost checkbox click and now verifies one actual toggle
and notification after the normal tick. Input is observer-injected, not evidence
that retail text measurement naturally generates pointer events.
Native settings also separate their registry phases from creation, HideWindow,
refresh, measurement and drawing. Input uses the existing pre-call consumption
convention: Core deliberately suppresses nested post-observers, so post-observed
input could not be delivered during Paint even after releasing the registry.
The real slider reentry witness now matches the ordinary action exactly once;
the existing Audio/Input and guard-release contract still passes. These are
manually mounted retail fixtures, not Created or natural-input-producer proof.
Separate shipping retail replays exercise actual created Display controls and
SDL/WGPU resize from 800×600 to 640×480. Yes retains 640×480 in the private INI;
an unanswered confirmation restores 800×600 and shows the stock restoration
information dialog. Captures and persisted dimensions corroborate both outcomes;
the initial Display capture is byte-identical to the frozen Rust VM reference.
These hidden-window, sound-disabled runs do not qualify physical presentation,
fullscreen, HiDPI, audio, independent C++ parity or native/no-VM execution.
The retail FPS witness uses the real control's Notify(E) script to forward a
nested page.Notify(self,E), because its legacy post-hook intentionally excludes
direct ProcessEvent. It checks live/persistent effects and external-edit rollback.
Separate mirror and settings-page witnesses exercise actual receiver-specific
input, asymmetric coordinates and guard release on manually mounted views.
The linked-SDL resolution witness checks WindowDone's nested-error scope cleanup,
prior deferred-request restoration and guard release with real dummy-window
resources; it does not qualify GPU resize or post-tick transaction completion.
The rebuilt shipping game also passes a real retail Main→Options→Display replay.
All four 800×600 full-frame captures match the frozen pre-port Rust VM executable
byte for byte, with no normalization. This proves that frontend regression path,
not independent original-engine parity or native/no-VM acceptance. Other HUD
routed-family behavior and native-local lifetimes across collecting callbacks
still require focused witnesses; static boundary review is not execution proof.
These fixtures are not full call-contract or shipping qualification. Remaining
production callback-owner evidence, state payload GC, state/latent execution,
legacy saves, replication and native-adapter conversion remain separate gates.

Engine's `actor_iterator::AllActorsCursor` exposes the live, frame-free AllActors
scan used by native 304, including patrol recording and yield/exhaustion observers.
Its caller owns rooting and storage validity across callbacks.

`compiled_script::hgame::destroy_trigger` contains ordinary Rust implementations
of `Trigger`, `PassThru` and `Touch`. Their generated registry and inherited
receiver-field schemas are installed by the default `EngineOwner` before native
class constructors. Core owns a separate generated registry, currently empty.
`native_script_gameplay_contracts` compares the default production owner against
an explicit frozen-profile VM reference across eleven scenarios, using canonical
engine primitives, a collision-enabled Level, spawning and destruction. It covers
live retagging, relevance, message reassignment during reentry, partial effects
on errors and null-context diagnostics. The generated three-body integration
passes on macOS arm64 with retail data; this does not qualify a shipping bundle.
Slice-level GC-during-reentry and live spawn/removal remain unqualified.

Most retail gameplay functions and every state still require the interpreter.
This partial production integration does not establish full call-owner acceptance,
campaign coverage, legacy-save continuation mapping or VM removal.

`retail_console_ini_contracts` selects five console/INI integration targets.
Their loaded `Engine.PlayerPawn.ConsoleCommand` calls retain the default frozen
authority; native-host argument thunks use a published native-class node instead
of fabricated script functions. Constructed-only companion fixtures use the
explicit synthetic owner. These checks cover native command/reflection effects,
not HGame script-body execution or a frame-free native adapter.

The mixed in-crate input, object-detail and resolution fixtures likewise use
published native-class argument thunks while retaining their genuine loaded
functions and default frozen owner. `stock_input_owner_contracts`,
`retail_object_detail_vm`, `stock_resolution_lifecycle_vm` and the SDL/Wgpu
`stock_resolution_lifecycle_vm_sdl` branch pass on the prepared retail profile.
These witnesses still use the VM argument boundary.

`ScriptDebugger` receives a borrowed `DebugCall`, not an `FFrame`: object/node
identity, checked raw parameter addresses for function calls, text, line and input
offset. State/class nodes have no function-parameter view. VM delivery adapts its
live frame; compiled bodies call `compiled_debug_info` without constructing one.
The callback retains no `RefCell` borrow across replacement or synchronous reentry.
The saved-package contract exercises VM/compiled debugger payloads, parameter
bounds, callback replacement, reentry, success/error ordering and state/class
nodes. Four exact canvas finish-error contracts also pass using an explicitly
synthetic owner for their constructed metadata; they are data-none native
adapter witnesses, not retail debugger or rendered-surface acceptance.

`native_script_vec_bridge` also saves and reloads three distinct synthetic bodies
to compare exact, virtual, active-state and global dispatch through typed nested
calls, VM argument thunks and `ProcessEvent`. Installing their catalog after VM
calls must invalidate cached unconverted results. Declaring states are loaded
before resolving duplicate-named functions, preserving legacy cross-group
`Linker::Create` behavior. Native classes are only lookup hosts in this fixture;
these are not converted retail override classes.

The same target checks frozen `Core.Object.Vec` source identity with empty,
unrelated-package and matching body catalogs, before and after dispatch warmup.
Foreign linkers, wrong export rows and forged Native claims cannot reach consuming
hooks, admission observers, bodies or parameter/result effects through event,
marshalled nested or lowered entry. The lowered API's Native-claim case rejects
its existing non-native ABI precondition, not a separate profile-error witness.
Real `ResetLoaders` detach preserves valid VM/compiled/lowered results; restoring
the retired linker pointer rejects before effects. This is bounded function-entry
coverage, not state/replication, all UI owners or recycled-allocation acceptance.

It also uses genuine frozen `PlaneF` → `PlaneV` redirection to reject corrupted
original or target identities before hooks and observations through all three
entries. Rejected inner calls preserve the outer lowered call's already-published
result and execute no inner effects. The two Plane functions share plain-float
storage, not general argument grouping or out-parameter contracts.

The same target executes original frozen `Add_PlanePlane` bytecode calling
`PlaneF` under default frozen authority. A corrupted callee source rejects before
its hooks, scopes or body observations; restoring it produces the original plane
sum. Its pure arguments do not provide an independent argument-evaluation canary.

`native_script_frozen_lifetime_contracts` warms a real compiled `Vec`, detaches it,
then destroys and frees the function. The observed canonical object-slot reuse
has no inherited provenance or binding and rejects at call admission. A fresh
owner reloads the genuine source successfully. This does not assert heap-address
reuse or authorize newly constructed functions by their slot number.

`retail_frontend_callback_contracts` also rejects a corrupted genuine pause-menu
`Notify` export row after the real consuming UI hook is installed. The rejected
Back click cannot close the page, hide controls or change focus; restoring the
canonical source allows that same click to close the page. This uses the default
frozen EngineOwner with private retail System copies, not fixture-authoring trust.

The Actor event source contract uses actual LevelInfo membership and the native
begin-play gate: corrupted `BeginPlay` source rejects even when the valid gate
would suppress its hook. The construction contract also invokes real Actor
PostLoad: corruption preserves its pending flag and brush flags; restoring the
class source lets the native callback mark the canonical brush transactional.
No callback replacement is used for that PostLoad control.

`native_script_rpc_source_contracts` enters actual RPC routing with genuine
`DemoPlaySound` condition metadata. A corrupted declaring-class source rejects
without changing roles, level mode or drivers; the restored false-condition
control routes normally. It does not qualify serialized packets or networking.

`native_script_state_source_contracts` selects an ignored Engine unit test with
private retail System copies, native Level/LevelInfo membership and genuine
`cHeadLookAnimChannel.Looking` / `WatchingPosition` metadata. Corrupting either the
code owner or active-state export row rejects before `ProcessState` polls Sleep;
the authenticated control subtracts the actual delta from the latent countdown.
This is a suspended-poll witness, not a naturally reached continuation, timing
instrumentation, replication or full state conversion.

`native_script_replication_source_contracts` uses real Actor class conditions and
a concrete LevelInfo receiver. The owned property linker initializes RepOwner and
groups byte-equal complete conditions in inherited field order, matching the
legacy cleanup policy without executing expressions or requiring script execution
permission. Shared-condition ownership is checked before authority/non-authority
controls and rejection of a corrupted class export row. This covers metadata
initialization and class-source admission, not packet bytes or replication caches.

`native_script_channel_source_contracts` exercises the real Teleporter condition
and published actor channel: corrupted source rejects before condition-cache,
property-counter and packet-writer effects; restored false/true controls leave
the property unsent/send it. A private real demo archive receives the packet and
permits full native shutdown. This is not peer-network or C++ packet parity.
The owned class linker publishes inherited ClassReps and declared NetFields in
the original engine-433 export-index order. Package-map teardown reads the same
`repr(C)` class-cache pair layout as its publisher, and channel Dirty.RemoveItem
removes property values rather than interpreting them as array indices.

Production `EngineOwner` evaluates replication conditions through
`hp2-core/src/replication_binding.rs` and the Engine predicates in
`compiled_script/engine/replication.rs` (`replication_catalog.rs` is generated):
keyed by package digest, zero-based class export row and serialized `rep_offset`,
each verified once per profile epoch against its audited expression bytes. All 61
retail regions live in Engine.u. Unregistered/tampered regions, foreign receivers
and non-null locals are explicit errors; only reference/metadata/fixture owners keep
the bytecode evaluator. `native_script_replication_contracts` compares values,
errors and warning logs against that reference over swept roles/flags, then real
demo-archive actor-channel property and RPC wire bytes. RPC send compares each
parameter against default from the base parameter block (`Matches(Parms)`), and
receive/send role swaps are restored before a condition error propagates.

`native_script_stale_binding_contracts` selects an explicitly ignored, retail-backed
internal unit test. It injects stale metadata, a wrong object slot and a different
live function into the private cache, then checks event/nested dispatch rejects
before consuming hooks, scope observers, body entry or parameter/result writes.
Restoring the valid token executes the authentic `Core.Object.Vec` fixture body.
No cache mutation API is exported, and neither contract promotes shipping bodies.

`native_script_binding_lifetime_contracts` warms the real owned Vec binding, runs
virtual Destroy, frees children before their outer, and releases the allocation.
A canonical replacement reuses that object slot and returns 77 from its distinct
VM body without invoking the retired compiled body. The replacement deliberately
uses fixture-authoring policy; this proves binding lifetime, not frozen-profile
admission or a retail conversion. Same heap-address reuse is not required.

## Offline script migration tooling

`hp2_ucc_rust script-layout` dispatches before script commandlets. Its Engine owner
disables script execution before native-class initialization and uses canonical
Core loading without a renderer. It verifies loaded package hashes and export
indices, then reports class/state flags and probe masks, field/parameter/local
layouts, packed bools, replicated-property condition offsets, nested array types,
structs/enums, state labels and effective defaults (including inherited fields).
Float values retain their bits; FString values retain TCHAR units. Non-replicated
properties do not read the unused RepOffset member. Unresolved layouts fail
instead of receiving invented values.

The output must not exist. Private INI copies are retained beside it in the
same-stem `.config` directory; the inspected retail root is not writable config
storage. Use an isolated artifact environment and an explicit prepared retail root:

```sh
hp2_ucc_rust script-layout --data-root "$D" --output "$HP2_ARTIFACT_DIR/layouts.json"
python3 -B Build/script_port.py census --data-root "$D" --layouts "$HP2_ARTIFACT_DIR/layouts.json" --output "$HP2_ARTIFACT_DIR/inventory.json"
python3 -B Build/script_port.py verify --inventory "$HP2_ARTIFACT_DIR/inventory.json" --data-root "$D" --layouts "$HP2_ARTIFACT_DIR/layouts.json" --output "$HP2_ARTIFACT_DIR/integrity.json"
```

The census scans every package-tagged asset. Ledger identities retain original
export spelling; loaded FName joins use Core's ASCII-only case equivalence and
reject collisions. Serialized script-body hashes are distinct from whole-export
hashes. Pending semantic reviews and unresolved class replication regions are
not conversion acceptance: `verify --final` rejects pending definitions.
`emit-bindings` also rejects pending definitions by default. During migration,
explicit `emit-bindings --allow-pending` emits only reviewed functions and leaves
pending definitions unbound; it still validates reviewed source/profile/layout
evidence and does not relax `verify --final`. Generate into an isolated source
tree when qualifying tooling rather than publishing a production catalog.
`census --script-metadata <script-metadata.json>` additionally corroborates offline
serialized script spans against canonical headers/trailers and loaded memory
sizes, retaining the metadata file's identity. Resolved spans do not constitute
a semantic or control-flow audit.

`audit-source --inventory <inventory.json> --data-root "$D" --layouts <layouts.json>
--unit-audit <recovery/source/unit-audit.json> --output <source-operands.json>` checks
the unaltered census and recovered source hashes against the original package
bytes. It records expression parents, call/argument roots, object/name operands,
literal bits, branch targets, state labels, null-context skip/clear sizes and
short-circuit skips. Extended-native serialized positions are normalized without
changing the retained exporter observations. Dynamic call sets are conservative
name domains, not resolved receivers; native metadata targets are not proof of
runtime registration ownership. The report never accepts semantic reviews or
legacy resume mappings and is not consumed by the game.

Successful extraction is not default-value fidelity: the pinned offline
decompiler can misdecode custom binary structs and colliding short struct names.
Keep its diagnostics and reconcile defaults against qualified canonical schemas
and original serialized payloads before accepting recovered source.

`audit-defaults --inventory <inventory.json> --data-root "$D" --layouts <layouts.json>
--output <defaults.json>` independently decodes original class default tags using
qualified property schemas, retaining tag/payload hashes and exact scalar values.
Class properties use the legacy ObjectProperty wire ID. Complete byte decoding
is separate from effective snapshot agreement: configuration can change loaded
defaults. Snapshot differences and extraction diagnostics remain recorded, and
neither this audit nor a matching struct snapshot accepts a semantic review.

`repair-defaults --inventory <inventory.json> --data-root "$D" --layouts <layouts.json>
--unit-audit <unit-audit.json> --default-audit <defaults.json> --output <new-directory>`
revalidates those original tags and materializes their readable values in a new
source tree. It replaces only each class's `defaultproperties` block, preserves
token operands, and retains configuration-backed snapshot differences.

`analyze --inventory <inventory.json> --data-root "$D" --layouts <layouts.json>
--unit-audit <unit-audit.json> --default-audit <defaults.json>
--frozen-manifest <frozen-manifest.json> --output <new-directory>` joins original
call operands, inheritance, conservative virtual/global targets, native metadata,
replication offsets, latent sites and readable Rust naming proposals into a pending
conversion ledger. Sidecars retain all container name/export tables, original
default text, byte-preserving INI records and decoded map property prefixes.
CutScene disk/inline strings use canonical class defaults plus map overrides;
external files must match frozen input hashes. Map versions match their frozen
census entries (retail `Entry.unr` is v76, not a declaring v79 script package).
Missing cutscene files remain errors; native map payload tails are not decoded.
Name reports separately enumerate frozen function/exec, class, state and label
candidate universes with original export/hash provenance and FName comparison
rules; that accounting is not receiver-aware dynamic-target resolution. Map
reports separate property traversal, external-resource accounting and actual
resource availability. Missing authored filenames are neither corrected nor
treated as available. Per-node resume obligations record original label,
statement, iterator and latent-return evidence, not accepted native continuation
IDs. Analysis requires the exact current census schema: regenerate a new census
when nullable review fields change, retaining the original and proving its
declaration/body/layout metadata is unchanged rather than relaxing equality.

Analysis success and ledger integrity do not close computed name domains, prove
native adapter ownership, accept source semantics, or verify save/resume mappings.
Keep the unaltered census for recovery/audits; use the enriched ledger for reviews
and `verify`. Final verification still rejects pending definitions.
The required `retail_script_inventory` CTest consumes the explicit frozen evidence
paths `HP2_SCRIPT_CONVERSION_LEDGER`, `HP2_SCRIPT_UNIT_OWNERSHIP` and
`HP2_SCRIPT_CLASS_OWNERSHIP`. It verifies a fresh original-package census and
reviewed body proofs, all declaring owners/scenarios/original resume obligations,
six wave denominators, immutable analysis sidecars and malformed-consumer rejection.
Missing evidence disables the required test and blocks qualification; it is not a pass.
Migration mode permits explicitly pending bodies. Final cutover must configure
`HP2_SCRIPT_INVENTORY_FINAL=ON`, which additionally invokes `verify --final`;
inventory integrity alone never establishes semantic, campaign or no-VM acceptance.


The frozen `Core.u` catalog now implements its sixteen non-native functions:
Object vector/plane helpers and authored-empty state events, plus both commandlet
classes. Core and higher-layer catalogs are installed before native-class
publication. Controlled differential owners use
`CoreOwner::new_for_script_reference` / `EngineOwner::new_for_script_reference`;
these preserve frozen-source authentication while omitting both production
catalogs. Custom instrumented fixtures must not duplicate the default Core
bindings. `native_script_core_object_contracts` and
`native_script_core_commandlet_contracts` compare actual interpreted and
production-compiled backends. These bodies do not remove the VM or qualify other
functions, state continuations, native adapters, saves or campaign progression.

`hp2-engine::compiled_script::authored_empty` is shared only by individually
corroborated original `Return Nothing` declarations, never by missing bodies.
`native_script_authored_empty_contracts` compares 572 declaring bodies through
actual interpreted/default-production owners, including typed parameters/out
values and default/preseeded returns. Four abstract declarations remain
behaviorally unqualified: `Engine.Pickup.{PickupFunction,UseCharge}` and
`Engine.VoicePack.{ClientInitialize,PlayerSpeech}` have no concrete frozen receiver.

`compiled_script::engine::local_message` implements the five original LocalMessage
bodies with typed fields/calls. `native_script_local_message_contracts` covers
ordered HUD/beep/console callbacks, live reentrant mutation, null-context warnings
at original memory positions and partial effects on callback failure. These
function proofs do not qualify state continuations, adapters or campaign behavior.

`recover` requires explicit offline exporter/runtime/source paths and records
producer identities and diagnostics. `emit-bindings` is restricted to generated
registries/accessors and requires reviewed handwritten bodies; it does not
generate gameplay implementations. These tools do not establish VM removal or
campaign completion, and normal product builds do not require .NET or UELib.

The original-source recovery witnesses are
`native_script_original_console_cfg_contracts`,
`native_script_original_harry_cast_cfg_contracts` and
`native_script_original_quidditch_cfg_contracts`. They execute the actual frozen
VM bodies, settling Console action/fallthrough/null-camera behavior, Cast's
positive-time return/shared sound join and Quidditch's sibling cheer cases and
outside-block seeker maintenance. Original operands, exact control edges and
float bits remain beside manually corrected offline source. Fixtures use the
actual retail language and localized assets, never renamed substitutes. These
checks accept source reconstruction, not additional compiled functions/states,
audible-device/visual subtitle behavior, campaign completion or VM removal.

## Native state execution (partial retail migration)

`hp2-core/src/script_state.rs` owns each Core persistent state-frame allocation:
the unchanged raw `FStateFrame` is its first field, followed by the native sidecar.
Leases retain detached storage across synchronous callbacks; epochs cancel stale
cursor/local restoration. `script_state_runtime` roots both the receiver/code owner
and active typed payload through the existing compiled-script root chain. Suspended
payload references participate in the ordinary object collector.

State preemption is deliberately corrected in both backends: finish the current
original statement's arguments and effects, then honor a replacement state/label.
The interpreted owner uses a stack `FFrame` parser prefix, not a fabricated
function activation; real latent/state mutations still address the persistent
frame. Callback boundaries publish original source positions only while its
leased epoch remains current. Native caller attribution retains the original
statement's node/offset after preemption. State iterators stop between body
statements or before another selection/control-target write; ordinary callee
function iterators are not canceled by a change to their caller's state.

`CoreAccess::execute_discarded_script_state_step` owns ignored state results.
The VM selects initialized, correctly sized storage at the actual property,
resolved callee or native writer, then destroys managed values on scope exit.
Standalone state `Case` and foreach bodies use the same lexical discard routing;
an ordinary callee's parser is not mistaken for its caller's state. Native bodies
retain ordinary Rust-owned temporaries. This is an approved shared correction,
not parity with the old uninitialized or leaking scratch; raw saved offsets,
argument/effect order and explicit-result callers retain their contracts.
Raw `VmNativeSpec` registrations now declare `VmNativeResult` ownership and
`register_vm_natives` is unsafe: the descriptor must match every handler write.

Production remote calls are frame-free end to end: Core `ClassOps` admits the
already evaluated reflected parameter buffer; Actor routing sends that buffer to
the channel serializer for both demo and network sends. No Engine RPC parameter
stepper or demo bytecode-cursor save/restore service remains. Exact
`native_script_call_contracts` and `actor_remote_function_contracts` pass after
the API/caller migration (`V02-rpc-frame-removal-01/qualification.json`).
 Core's bytecode evaluator and frame argument adapters are available in unit
 tests and through the `script-reference` feature, which the player requests via
 Engine's `retail-bytecode` feature. In the compiled comparison backend, events
 dispatch compiled functions or frame-free natives, nested calls
require compiled bindings, replication requires compiled predicates, and active
states require semantic continuations. Missing bindings fail explicitly rather
than evaluating the package bytecode. Reflected roots, local lifetime, callback
order, error contexts and parameter copyback remain owned by the call runtime.
`retail_script_no_vm` runs Core without the reference feature against authenticated
retail Core.u; reference-based Core/Engine CTests explicitly enable the feature.
The workspace test invocation unifies `script-reference` through test
dependencies. Run the no-VM contract as a second, strict invocation with
`cargo test --locked -p hp2-core --no-default-features --features retail-no-vm-contract --test retail_script_no_vm`
under the verified retail fixture environment (`HP2_CORE_DATA_ROOT` and
`HP2_ARTIFACT_DIR`), or run the dedicated `retail_script_no_vm` CTest. The
selector only enrolls that test target; its compile-time check still rejects
any invocation that also enables `script-reference`.
`core_script_let_snapshot_contracts` exercises the real VM using fixture-owned
bytecode and a test-local byte RHS. The old lesson-style callback had no
tracked owner, so the test compares Core assignment behavior against its stock
VM path without depending on a retail UI policy or package.
The compiled-only cutover still requires its recorded behavioral and linked-product
qualification; earlier native-event contracts alone do not prove that cutover.
The default desktop build runs the original retail UnrealScript. Build
`hp2-game` with `--no-default-features --features compiled-scripts` for a
standalone compiled comparison, including custom Flipendo tuning. Adding
`compiled-scripts` without disabling default features links both backends
and lets `HP2_SCRIPT_MODE=compiled-rust` select the comparison. The interpreter uses the retail owner
and the same frozen package admission, so it does not admit demo or unknown
script builds. The browser defaults to the interpreter too.
`Build/build_web_rust.sh --compiled` stages a comparison in `public-compiled/`.
The exact boot selection contracts are
`game_script_mode_contracts` and `game_script_interpreter_mode_contracts`.
Selected Canvas VM argument scopes exist only in test baselines; shipping tile
handlers consume typed `NativeCall` parameters. The final linked no-VM game/UCC
graph and rebuilt retail map/save smoke remain separate qualification gates.
Core's libc-facing character buffers use platform `Tchar` and `libc::c_char`,
not assumed signed integers: Linux arm64 has unsigned `wchar_t` and `char`.
The fixed-string archive callback retains its existing 32-bit ABI; its pointer is
cast only at the platform string-storage boundary. `object_config_reset_contracts`
and `ucc_registry_tuple_contracts` exercise the existing reset/registry consumers.
`output_device_file_contracts` and `core_parse_integer` cover UTF-16 replacement
and integer conversions with the matching platform character type; test fixtures
retain invalid-character bit patterns and bounded ASCII digits on either signedness.
Matching-platform product builds remain required.
Standalone smoke tools validate Linux ELF images against the running arm64/x64
host and share the replay harness's platform-specific User-directory policy.
The macOS image contract remains arm64 Mach-O.
Replay launches reuse `game_test._isolated_environment`, including private
`XDG_DATA_HOME`; an inherited controller data directory must not redirect replay
lookup or fresh saves outside the staged User directory.

Default `EngineOwner` construction installs
`hp2_script_aot::STATE_BINDINGS`.
`script_state_binding` selects reviewed semantic continuations by original package
digest, **zero-based linker export row**, and accepted original byte offset.
These are not one-based package object references. Unconverted code owners remain
explicitly unbound; shipping dispatch fails rather than interpreting their bytecode.
State descriptors also declare the receiver fields used by their native bodies.
Binding validates each field's type/layout and declaring ancestry before active
or stopped resume. `native_script_state_receiver_contracts` covers inherited Actor
fields and rejects mismatched offsets or unrelated-class fields before execution.

Canonical state/label policy keeps `Node` separate from `StateNode`.
Production `actor_tick_owner::process_state` retains its existing scheduling
position and dispatch gates, polls through `latent_poll`'s ten direct typed owners,
then runs native or pending statements with the original fifth-transition cutoff.

`native_script_state_ownership_contracts`, `native_script_state_latent_contracts`
and `native_script_state_contracts` cover ownership/GC, the poll algorithms, and
actual frozen reference/default Basilisk Idle and HPawn BeingThrown root programs:
both mixed handoffs, inherited/Auto/class-fallback/missing labels, `Pawn.StopWaiting`,
and the real `tick_core` Tick → state → Timer → lifespan → physics order.
The retail comparison requires zero interpreted state-body steps in the default
owner; state event functions are independently migrated declarations.
A native event without bytecode reaches the shared argument finalizer with a null
cursor; `vm_frame::finish_arguments{,_with}` treat that as no arguments.
Legacy state stacks keep their wire order (Node, StateNode, u64 probes, i32 latent,
compact offset relative to Node, `-1` stopped). Saving a native frame derives the
offset from its published marker; `script_state::verify_published_marker` makes a
marker/`code` disagreement an explicit save error. Loading first validates the exact
offset against the bounded original runtime grammar, before backend selection:
both owners reject operand/header and LabelTable data, without rounding or changing
the save bytes. The native catalog then maps valid instruction offsets through its
accepted resumes (`bind_state_resume`); an unmapped instruction is an explicit
native error, never interpreted. `native_script_legacy_save_contracts` compares
VM/native bytes and continuations and rejects the retail Carcass.Dead header cursor66
in both owners.
The macOS arm64 Release candidate installs the complete generated5,562-function/
712-state catalog through `EngineOwner`. All42frozen retail maps loaded their
requested level, ran101real-time ticks at10Hz and exited cleanly; all42strict
harness checks passed. Current-candidate save/load and two fresh-process
load/resave/reload consumers also passed, using only newly created isolated slots.
Legacy save compatibility is not an acceptance requirement. Evidence and exact
commands: `out/task-script-rust/20261114T225236Z/G10-production-catalog-01/qualification.json`.
Interpreter/fallback/reference APIs still exist; this is not final no-VM or Linux
qualification and does not claim a full playthrough or UI visual acceptance.

The complete candidate can also be emitted with
`Build/script_aot.py generate --all --states semantic --workspace-root <members-dir>`.
The destination is a Cargo workspace's members directory; that workspace supplies
the existing package metadata and `hp2-core`/`hp2-abi` dependencies. This mode keeps
whole classes in compilation units of at most4MiB/64classes, rejects oversized
classes and blocked/deferred programs, and preserves the flat public function/state
catalogs through compile-time module re-exports. `--check` covers generated Rust,
manifests and stale outputs; unowned files and symlinks stop regeneration.
The isolated20-crate consumer type-checks all5562functions/712states with581class
source files and both registries byte-identical to flat generation
(`G10-reproducible-workspace-01`); this is compiler/build evidence, not installation
or retail/no-VM acceptance. Existing flat/pilot generation remains supported.

`Build/script_aot.py generate --states semantic --out <private-output>` adds
candidate continuations, including real latent-action suspension and inline foreach,
to the function/state output tree. Reachability starts at entry and real labels,
then closes over exact control targets, callback positions and token-end
successors; unreachable trailing tokens are not invented executable continuations.
The private generation-10 produces all712 candidates, zero blockers and no deferred
programs; deterministic regeneration and private library compilation pass. Foreach
runs its original inline selection/body loop, checking state replacement between
selections and original body statements, without cross-yield iterator storage.
Raw operand cursors remain exact publishable save markers, but their native entries
explicitly reject fresh execution; bytes are not reinterpreted as instructions.
Generation-06's private retail Carcass.Dying Sleep/poll/resume VM/native witness
passes (`G9-state-semantic-01/runtime-01`). Generation-10's private real
Dispatcher.Dispatch foreach comparison passes six VM/native scenarios: empty and
complete enumeration, selection/body preemption and selection/body errors. It
compares actual Counter.Trigger effects, original cursors and full error history,
canonicalizing only the verified Trigger function's process-local address.
The first full-history comparison exposed an extra fresh-step context inside inline
foreach; body dispatch now retains only its original enclosing step context.
Genuine Dispatcher saves at Sleep61, selection88, Trigger109 and stopped
cross-replay in both backends with exact headers, complete subject/Counter wires
and full errors (`runtime-06`); fresh IteratorNext109 correctly has no iterator host.
The other five actual foreach state routes also reach their real loops in both
backends, including both HGame.HPawn.patrol sites (`runtime-07`). These witnesses
compare target, selected-object and LevelInfo effects, not the whole world.
The private canonical loader matrix passes all15,205 mapped markers on710 real
frozen receivers:14,421 opcode cursors load,784 operand/header cursors reject at
their exact original offsets, and complete reference/native serialized streams
match byte-for-byte (`runtime-03`). The two abstract Pickup states have no legal
frozen concrete receiver and are not given substitute objects.
The private offset0 one-statement matrix also passes all710 real receivers with
selected source/native backend observations, target serialization, RNG and original
frame fields (`runtime-04`); its world uses the real empty root-outside Model
constructor. These are constructed entries, not naturally reached save paths.
The compiled-object footprint covers all712 states/15,207 continuation symbols.
Subsequent intraprocedural CFG analysis resolves all8,902 previously conditional
functions and all1,142 remaining branch/fallthrough gaps. The latter are exact
restored-SP direct tail transfers or impossible normal returns from panic functions
whose diverging signatures are retained at the actual compiler commit. All37,416
attributed functions have decoded local maxima;896bytes/root and2,480bytes/helper
are not complete mixed call-chain or dynamic-stack bounds (`stack-03`).
Joint canonical generation/check and actual opt1/debug0 object compilation also
pass for the full5,562 source functions plus712 states across590 Rust files;
six-family projections match every original body hash and state export index
(`G9-family-waves-01`). This is source/build accounting, not family behavior acceptance.
The first complete-function-closure W6 differential covered46 functions/276 cases
and failed114 cases on a generic missing-native diagnostic mismatch. After the
shared dispatch correction, all276 cases pass,46/46 functions covered,0 unavailable;
the original failure remains retained. The exact enabled retail
`native_script_call_contracts` CTest also passes after extending full diagnostic
and rejection-before-argument side-effect coverage.
W1 and W2 first full-closure runs fail with worker stack overflows; W2 also reports
a temporary-memory cleanup assertion. A focused W1 debugger witness reaches229
compiled script frames in the real DemoRecSpectator/PlaybackActor recursive pair
before exhausting the approximately2MB libtest stack. This is neither a native-only
recursion witness nor shipping-stack qualification; the failures are not waived.
A focused W2 collision witness identifies an omitted early `IteratorNext` dispatch
arm. The generic lowering correction handles every own-level next marker, without
altering native error-side-effect cleanup. Six private all-function modules change;
the default47-function output is byte-identical and its configured regeneration
test passes. BaseCam's original six-seed full-outcome differential now passes,
including ordinary world teardown, at measured8,335,360-byte worker capacity.
Private probes observe all15,207 original state bodies without replacing published
pointers. All six fresh-resume shards pass:14,421 opcode entries and784 exact
operand-data rejections across710 legal receivers; two abstract Pickup states
remain unavailable. Exactly seven frozen iterator-marker prefixes align with
their following VM expression; setup load warnings are retained separately.
These are not naturally reached full-state/save paths or loader-warning timing acceptance.
The bounded W1 recursive pair completes125 target entries per backend and finds
a missing compiled guard-rejection context. Both compiled entry routes now preserve
`entering Core VM event`; the exact enabled retail `native_script_call_contracts`
CTest passes, including existing depth/reset/reentry/partial-effect contracts.
The corrected W1 whole-outcome consumer passes all five selected functions and
30 cases, including the real recursive error and ordinary teardown; this is not
a full W1 pass. The corrected full W2 run passes all 841 functions and 5,046
cases with zero mismatches; its first 61-mismatch failure remains retained.
The fixes cover generic early `IteratorPop`, function-foreach error history,
and an observer using actual `FMipmap` storage with the existing verification
clock. Generation/check pass for all 5,562 functions and 712 states. The existing
47-function pilot retains its catalog and signatures; only five generated
modules' foreach error histories change, and the exact regeneration test passes.
All 15,207 state body definitions remain byte-identical.
Fresh-process natural state comparisons and four checkpoint backend pairings
pass scoped W1, W3, W4, W5 and W6 checks. Requested-body coverage is respectively
26/97, 10/40, 230/258, 155/212 and 7/7; unavailable, non-Actor and unentered cases remain
explicit limitations, not acceptance. Checkpoints restore real UTF-32 constructor
names rather than scrubbing diagnostic names. Backend-specific repeated dispatch
counts are retained as raw witnesses; logical actor/state transitions are compared.
Full W4 fails in both backends while `GNOME.ShrinkActor` receives the generic
synthetic coefficient 100,000: native collision-hash fragment accounting overflows.
The failure is retained, not waived by wrapping the counter or narrowing inputs.
Full behavior, save and mixed/native stack qualification remain open.
The production Core owner takes the complete generated script catalog directly,
including Core and Engine identities; it no longer builds a merged startup Vec.
Custom catalogs are not implicitly prepended with Core again, and strict duplicate
identity/profile validation remains enabled. Canonical generation must use
`--all --states semantic --workspace-root crates`; flat/pilot generation requires
an explicit private `--out` and cannot overwrite the canonical catalog.

A private all-5,562-function/712-state build boots the genuine retail menu and
completes the authored New Game-to-Whomping-Willow opening. Against the same
binary's VM reference, all 821,156 RNG calls, actor/state surfaces, lifecycle
ledger, two save files and seven exact RGBA captures match; all seven authored
witnesses pass in each backend. Verification audio advances after replay chooses
the effective tick delta, and renderer start/end timestamps use that clock.
Ordinary mode retains its wall-clock fallback and inert verification audio.
Evidence: `out/task-script-rust/20261114T225236Z/full-native-retail-tuibkitq/opening-clock-qualification-01.json`.
The original manifest's ungated-surface blocker and historical frozen-baseline
drift remain explicit; the stronger current-binary comparison has no coverage
gaps. This is not full campaign, encounter, restart/load, all-body execution,
zero-VM or whole-wave acceptance.

Campaign replay fixtures distinguish absolute menu cursor `mouse x y` from
relative camera events `axis MouseX delta` and `axis MouseY delta`. Both use the
real `FReplay` input pipeline; relative axes do not teleport actors or bypass
gameplay/tutorial controls.

Campaign map observations retain full saved-package paths, including spaces and
URL options; the parser does not rewrite isolated home paths. The data-none
`retail_script_campaign_contract` CTest runs the harness contracts independently
of the retail pair. Its image checks require Pillow; a user-site installation
needs its existing module directory on `PYTHONPATH` under CTest's isolated HOME.

Saved-slot witnesses retain the ordered `Loading game slot N` phase before the
full saved-package `LoadMap`, restored player state, completed load and new save.
The parser's saved-path contract covers that sequence on macOS and Windows paths.

The private GC-corrected full-corpus game also completes all four actual old-save
VM/native load/continue/asynchronous-Save2 pairings: exact Save2 bytes, all seven
comparison surfaces and five captures agree. Isolated physical save paths remain
in the raw evidence; comparison binds each immutable profile member to its content
hash and preserves URL options. The initial omitted-phase witness failure is
retained; corrected-parser replay of those logs passes without rerunning games.
This is scoped reload acceptance, not frozen-reference, campaign or no-VM acceptance.

No full-corpus candidate is production-installed or accepted. Function-only
generation remains the default; `--states stop-only` retains the strict Stop-only
candidate mode. The existing pilot and only two accepted retail states remain unchanged.

Native calls retain their actual code owner in `NativeCaller.node: *mut UStruct`;
state and class callers are not function activations. Diagnostics and RNG attribution
use that node. Actor audio preserves the legacy caller-word test at the
`UFunction.function_flags` offset (the overlapping probe-mask word for state/class
nodes), rather than silently changing simulated playback policy.

`script_aot::Frame` shares expression and call lowering through statically selected
`FunctionScope` / `StateScope` contexts. Only function scopes expose locals, return
storage and function-root accounting. A state scope borrows the real `StateContext`
and uses exact continuation references for source positions; it does not create a
function activation. The state owner publishes lvalue storage for the call chain.
Argument-time state/label preemption cannot restore an old cursor. Native
caller attribution retains the original statement's node and exact call position,
including after argument evaluation replaces the state.
Latent completion tests the actual latent action; an unarmed call continues.
These helpers have synthetic call/ownership and existing retail function/save
contract coverage, not acceptance of the remaining state programs or saved positions.

## Core garbage-collection reference slots

`object_gc::mark_object_with` clears a visited reference to an
`RF_ELIMINATE_OBJECT` target, including unaligned reference slots. The target
remains unreachable and is not traversed, so purge may release it without leaving
that edge dangling. Root-table traversal archives a local pointer copy, not the
canonical identity slot. `object_gc_contracts` covers validation, clearing,
non-traversal and the unchanged unreachable flag.

Real save/reload witnesses in `Tests/RetailScriptCampaign.py` retain the ordered
`Loading game slot N`, full `LoadMap`/`Load time` paths, restored player state and
new-save log event. Paths containing spaces and Windows separators remain intact;
the witness matcher uses its existing map-name regex normalization. The saved-slot
contract covers this order as well as the exact raw path and URL-option values.

## Core shutdown allocation lifetime

`CoreOwner::pre_exit` retires canonical identities in the existing destruction/
finalization order but retains their allocations until every finalizer finishes,
including reentrant deletion. This keeps metaclass operation metadata and peer
allocations available to later finalizers. Physical release then follows retirement
order. Ordinary deletion and GC still release allocations immediately; retention
does not permit normal dispatch or reflection against retired identities.

## Documentation drift

The earlier Rust rewrite was removed; the present `crates/` is the in-place port. Historical references to `hp2-ffi`, `hp2rs`, or `dist/macos-arm64-rs` must not be treated as current products. `Docs/OPERATIONS.md` contains historical build and platform descriptions; the current `AGENTS.md` points at this map. The native-text gate descriptions also disagree: `Build/feature-gates.json` says the overall gate is experimental and default-disabled, while historical guidance retained in `Docs/OPERATIONS.md` describes it as runtime-verified and default-enabled. This document does not resolve that disagreement or change any default or gate policy. Check the relevant source, configuration and evidence, and report the conflict.
