# Authored gameplay and explicit retail mods

Start with [ARCHITECTURE.md](ARCHITECTURE.md), then use the smallest owner below.
All first-party implementation is Rust. Generated compatibility crates are not
an authoring surface; no runtime script interpreter or native plugin loader is
introduced by this workflow.

## Task-to-owner map

| Task | Edit here | Starting verification |
|---|---|---|
| Target-side Flipendo policy | `crates/hp2-engine/src/gameplay/flipendo.rs` | `native_script_flipendo_contracts` |
| Retail ABI/native-call adapter | `crates/hp2-engine/src/gameplay/retail/flipendo.rs` | Same differential contract; preserve reentry and partial errors |
| Another authored function cutover | `Build/script_gameplay_ownership.json`, generator, authored policy/adapter and production binding composition | Ownership, regeneration and declaration-specific differential contracts |
| Mod admission and semantic identity | `crates/hp2-engine/src/content_profile.rs` | `content_mod_contracts` |
| Package lookup/retained bytes | `crates/hp2-core/src/content_profile.rs`, `core_loader.rs`, `core_loader_objects.rs` | `content_package_override_contracts`, `content_texture_gpu_contracts` |
| Save namespace and admission | `crates/hp2-core/src/content_profile_save.rs`, `saved_package_admission.rs` | `content_save_profile_contracts`, `content_saved_package_admission_contracts` |
| Gamepad inversion | `hp2-platform` controller/options owner; engine `input_options.rs`, `ui_pages.rs` | `game_controller_options_contracts`, `game_controller_sdl_inversion_contracts` |
| Bloom strength | Engine `render_device_owner/live_graphics.rs`, `ui_pages.rs`; `hp2-wgpu` world post owner | `modern_camera_visual_options_contracts`, `wgpu_world_scale_gpu` |

### Authoring a behavior

Keep ordinary policy in `gameplay/`; keep packed fields, frozen offsets, native
IDs, call roots and descriptor validation in `gameplay/retail/`. The production
Flipendo policy calls its parent, checks pushability, enters falling physics,
pushes away from Harry and applies vertical force. The adapter intentionally
reads fields after their preceding synchronous callbacks. Do not hoist those
reads, replace native arithmetic, change RNG consumption, or turn partial errors
into transactional behavior.

To move another function out of generated compatibility code:

1. Identify the exact **declaring-class** function, its frozen descriptor and
   production callers. Inherited lookup alone is not declaration identity.
2. Add readable policy and its bounded retail adapter. Keep the existing ABI,
   parameter/local storage, signature/hash, diagnostics and native-call order.
3. Add that exact declaration to `Build/script_gameplay_ownership.json`; extend
   the generator's validated metadata/ownership handling and static production
   composition. Omit its generated executable body. There must be exactly one
   production descriptor/entry, not a filtered duplicate or fallback.
4. Add a consumer differential contract using the test-only retail reference:
   normal and error paths, subclass `Super`, synchronous reentry, field-read
   timing, side effects and numerical/RNG equivalence. Shipping must not enable
   `script-reference` or gain a VM fallback.
5. Regenerate, run ownership and declaration-specific contracts, then prove the
   real production caller. Keep a new input refresh separate from a behavior edit.

The first cutover is `HGame.HChar.HandleSpellFlipendo`: 5,561 generated function
bindings plus one authored binding retain the original 5,562 descriptors. The
state catalog remains generated. The small policy is readable; its compatibility
adapter is deliberately explicit rather than pretending the ABI disappeared.

## Complete tuning example

`Examples/Mods/strong-flipendo/mod.ini` is ready to select:

```ini
[Mod]
schema_version=1
id=strong-flipendo
version=1

[Flipendo]
horizontal_scale=2
vertical_scale=1.5
```

Each omitted scale stays 1. Both scales must be finite numbers in 0–10. These
multiply the target's existing force fields; they do not invent a fixed force
or a new spell/encounter. Unmodded scale1 avoids an extra floating-point multiply.

Select mods explicitly with repeatable **`--mod=PATH`**, for example:

```sh
cargo build --locked --release -p hp2-game --no-default-features \
  --features compiled-scripts --target-dir out/compiled-comparison
EXE="$PWD/out/compiled-comparison/release/hp2_game_rust"
python3 -B Tests/CurrentSaveSmoke.py --engine-bin "$EXE" --data-root "$RETAIL" \
  --inventory "$INVENTORY" --mod="$PWD/Examples/Mods/strong-flipendo" \
  --artifact-dir "$HP2_ARTIFACT_DIR/flipendo-authoring"
```

Custom Flipendo tuning requires the compiled comparison build. The standard
interpreter build uses the original spell behavior; texture-only mods do not
require the compiled backend.

`RETAIL` must name an imported, verified retail-only overlay. Import missing or
invalid data with `hp2_import`; do not substitute prototype data. Use a private
HOME/configuration when developing, not personal saves or the installed app.
The example runs three isolated warm/resave/cold witnesses.
`-wgpu` is not a renderer-selection substitute for the configured system INI.

The manifest requires schema1, an ID matching `[a-z0-9][a-z0-9._-]*`, a nonempty
printable version and at least one supported contribution. Unknown sections or
keys, duplicates, malformed values and conflicting field/package owners fail.
No mod directories are auto-discovered; bare `--mod` and empty `--mod=` fail.
IDs are sorted: argument order does not establish override precedence.
Startup prints selected IDs/versions, base identity and semantic fingerprint.

## Prebuilt texture packages only

A texture contribution names an existing indexed package stem, not a filesystem
search override. A complete texture-only manifest has this form:

```ini
[Mod]
schema_version=1
id=example-textures
version=1

[TexturePackage.GenFX]
file=Textures/GenFX.utx
```

Provide the actual prebuilt file at that relative path. It must retain the base
package GUID and exact export paths/classes, and contain only `Core.Package`,
`Engine.Texture` and `Engine.Palette` exports. Scripted/procedural texture classes,
script/map replacement and unknown package stems are rejected. There is no PNG,
glTF, general map editor or asset-conversion importer behind this manifest.

Mod roots cannot overlap retail/user roots. Relative files require exact case,
no traversal, empty/dot components, backslashes, symlinks or case collisions.
Conflicting package claims fail even when their bytes are identical. Admission
reads/parses the replacement once and retains those package parts for the first
linker. Reopening a released linker revalidates source path and digest. Mutation,
GUID mismatch or decode failure never silently falls back to retail bytes.

## Save contexts

Unmodded saves keep their existing root. Selected mods use
`<save-root>/Profiles/<fingerprint>/`, with a validated `content.ini` record.
Fingerprint inputs are schema versions, verified base data identity, sorted mod
IDs/versions, effective scale bits and admitted asset identities. Executable/path
relocation and comments do not change it; a changed version, tuning or asset does.
Input/display preferences do not become content identity.

Cold loads, slots and hub caches use the one active `Core.System.SavePath`.
Foreign contexts remain invisible to numbered loads; explicit foreign `.usa`
paths and symlink escapes are rejected with requested/active paths. No legacy
save migration, copying into a new namespace, or deletion is performed. Preserve
asynchronous saving; success notifications occur only after actual completion.
Canonical URL parsing treats rooted file paths as local, including dotted
directories such as Linux's `.local`; explicit network URLs retain host parsing.
`canonical_engine_package_load` covers this distinction and option inheritance.

## Reproducible verification

Offline regeneration needs only the pinned inputs and this checkout:

```sh
python3 -B Build/script_aot.py generate --all --states semantic --workspace-root crates --check
```

`--workspace-root` means the **members directory** `crates`, not the repository
root. See [Build/ScriptInputs/README.md](../Build/ScriptInputs/README.md) for a
separately reviewed input refresh. Never derive ordinary builds from old `out/`
reports, edit generated bodies, refresh goldens, or change toolchain/dependency
pins as a gameplay cleanup.

Use the matching configured retail preset, build `hp2_verification_binaries`,
and inspect `ctest --show-only=json-v1`. Every required named test must exist and
be enabled; execute exact names with `--no-tests=error --output-on-failure`.
Library compilation is not gameplay or retail acceptance.

The maintained runners require explicit current executable, disposable retail
root, **JSON** inventory and fresh artifact directory. Inventory shape:
`{"manifest_sha256":"…","files":[{"path":"Maps/…","size":123,"sha256":"…"}]}`;
it covers every indexed file plus the two overlay records. `root`, if present,
is informational so identical verified copies can share an inventory.

```sh
python3 -B Tests/CurrentSaveSmoke.py --engine-bin "$EXE" --data-root "$RETAIL" \
  --inventory "$INVENTORY" --artifact-dir "$HP2_ARTIFACT_DIR/save-retail"
python3 -B Tests/CurrentSaveSmoke.py --engine-bin "$EXE" --data-root "$RETAIL" \
  --inventory "$INVENTORY" --mod="$PWD/Examples/Mods/strong-flipendo" \
  --check-profile-isolation --artifact-dir "$HP2_ARTIFACT_DIR/save-modded"
python3 -B Tests/RetailSurvivalSmoke.py --engine-bin "$EXE" --data-root "$RETAIL" \
  --inventory "$INVENTORY" --seconds 10 --artifact-dir "$HP2_ARTIFACT_DIR/maps-retail"
```

Optional `--build-provenance PATH` records the producer report's hash. Plain or
selected save mode runs three warm/resave/cold processes; isolation mode runs
both contexts and four negative cases (ten processes). Survival launches all 42
indexed maps with fresh homes and a native 10Hz cap, without replay/fixed delta
or screenshots. It requires at least 101 successful engine ticks and at least
10 actual post-load loop seconds, conservatively checked from buffered monotonic
interval summaries; two extra ticks provide rounding margin. It stops at the
first failure, including timeout/orphan/marker failure. Both runners retain
partial results and recheck read-only inputs; integrity is not original-media
authentication or native-renderer parity.

Run final survival once after integration, not for each edit. Qualify macOS
arm64, Linux x64 and Linux arm64 independently with actual supported shipping
features. Actual UI captures and quantitative GPU strength checks remain
separate from survival. Do not install, replace the protected oracle, publish,
or claim controller feel/performance from these witnesses.
