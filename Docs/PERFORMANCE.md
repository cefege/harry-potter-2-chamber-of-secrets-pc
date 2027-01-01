# Runtime performance program

Goal: every retail map at 60 fps or better on Apple Silicon, measured uncapped. Rule 14 of
`AGENTS.md` applies: every claim below has a measurement behind it and says what it does not cover.

## Method

* `HP2_FRAME_TIMING=1` makes the engine log per-tick `frame_ms` and a `<HP2_PERF>` summary
  (tick cost = wall time of `game_engine_owner::tick`, which includes rendering CPU work and any GPU
  waits inside the tick). Opt-in; off by default.
* `Build/perf_baseline.py` runs maps for a fixed number of ticks, several repeats, one fresh process
  per sample, and reports median and min/max of p50/p95/p99/max tick time, load time, peak RSS.
  Every sample is forced uncapped: engine ini `FrameRateLimit=1000` (a 1000 fps ceiling, never
  reached), `UseVSync=Off`, and `--fixed-dt` so the unfocused-window 10 fps clamp cannot engage.
  A sample fails if more than 25% of the frame lies outside the tick (a cap detector); this caught
  that clamp (102 ms frames around a 22 ms tick) on the first attempt.
* `Build/perf_profile.py` + `Build/sample_summary.py`: macOS `sample` stack profile of one map
  (isolated HOME), summarized to main-thread inclusive/self time and subtrees.
* `Build/frame_equiv.py`: captures PNG frames at fixed indices and compares decoded pixels between
  two builds. Baseline run-to-run noise is up to about 16 pixels on a few frames.
* Machine: Apple M1 Max, macOS, retail overlay copy (see `history/NO_LAUNCHER_CUTOVER.md`), 800x600 window,
  `-nosound`. Not measured: other hardware, physical display pacing, audio, input latency.

## Results

Median of 5 runs x 600 ticks, M1 Max, uncapped. All 10 maps meet 60 fps (p95 tick <= 16.67 ms); before, 8 of 10 missed it by up to 2.7x.

| Map | before p50 ms | now p50 ms | speedup | fps@p50 now | p95 ms now |
|---|---:|---:|---:|---:|---:|
| PrivetDr | 9.31 | 3.40 | 2.7x | 294 | 7.36 |
| Entry | 3.28 | 2.71 | 1.2x | 368 | 8.27 |
| Ch2Skurge | 22.77 | 6.37 | 3.6x | 157 | 7.84 |
| Adv1Willow | 22.42 | 6.88 | 3.3x | 145 | 8.26 |
| Entryhall_hub | 28.48 | 7.29 | 3.9x | 137 | 9.42 |
| Grandstaircase_hub | 31.60 | 8.21 | 3.8x | 122 | 10.85 |
| Grounds_hub | 35.02 | 9.15 | 3.8x | 109 | 10.26 |
| GreatHall_G | 34.28 | 12.57 | 2.7x | 80 | 13.95 |
| Quidditch | 20.30 | 6.37 | 3.2x | 157 | 8.89 |
| Duel01 | 18.00 | 7.12 | 2.5x | 140 | 9.40 |

The first profile of GreatHall_G showed about half of main-thread time inside wgpu command recording
(one render pass, two new GPU buffers, three bind groups and a 12-28 KB zero-padded uniform upload per
batch). After that was fixed, the profile of Grounds_hub showed about 60% of the frame in four engine
hot spots: name interning (23%), clearing references to deleted actors (14%), and two reflected
property lookups (22%).

## Change 1: `draw::DrawArena` (hp2-wgpu)

`dispatch_batches` now collects a flush's draws and replays them in one render pass with vertex and
draw-parameter data packed into two buffers created per flush. Two hazards found by pixel comparison
and fixed: reusing one buffer pair across back-to-back flushes let a later write overtake the earlier
submission on Metal, and overlapping draw-parameter windows changed frames. Output is not bit-identical
to the old path: blending that used to round through an 8-bit store between passes now stays in tile
memory. Against the pre-change build, 20 of 27 captured frames are pixel-identical, the other 7 differ in
at most 321 pixels (0.07%), with a few edge pixels differing by up to 81/255. Treat it as a visual
tolerance change that needs your sign-off, not as a proven-identical refactor.

## Change 2: engine caches (hp2-core, hp2-engine)

* `CoreAccess::native_class` memoizes successful lookups (it did three name interns and three object
  lookups per call); cleared in `pre_exit`.
* `property_value` no longer interns None/Vector/Rotator/Plane on every call.
* `CoreAccess::property_slot` caches reflected property offsets per class; the dynamic-actor render
  path used to walk the class hierarchy by name for two properties of every actor every frame.
* `cleanup_destroyed_direct` computes each class's object-reference slot offsets once, in exactly the
  order the old field walk visited them, instead of walking every field of every actor on every tick
  while any actor is pending deletion.

Evidence this changed no simulation logic: `Build/rng_equiv.py` compares the full RNG-consumption trace of
two builds on fixed-step runs. The trace is byte-identical between the draw-arena build and this one on
Entry (29 MB), Grounds_hub (33 MB) and Adv1Willow (56 MB). Pixels at one captured frame (Grounds_hub 240)
differ in 0.45% of pixels by at most 20/255 against the previous build while identical to itself across runs;
rendering that depends on wall-clock time is the likely reason (frames got faster), not verified further.
Also run: all 222 `fast` CTests (pass) and the 42-map retail sweep (42/42 clean). Final build: 42/42 clean again, 220 of 223 fast CTests plus the three `native_free_*` audits pass after the LTO revert.

## Change 3: startup and small wins

* Overlay verification hashed every file of the retail overlay (455 MB, software SHA-256) on one thread
  at every launch, about a second. It now hashes on up to 8 threads and reports the first failure in the
  same entry order, so errors are unchanged. Launch-to-exit of a 5-tick run: Entry 2.97 -> 1.91 s,
  Grounds_hub 3.48 -> 2.41 s.
* `core_native_catalog::by_opcode` is a table lookup instead of a scan of the whole native catalog on every
  VM native call (small measured gain).
* Fat LTO + one codegen unit: 2-6% faster and 23% smaller, but it breaks the `native_free_*` audits
  (Apple `nm` cannot read the LLVM bitcode), so it is not enabled; see the note in `Cargo.toml`.

## Change 4: save, load and level switching

Measured with `Build/saveload_bench.py` (Adv1Willow retail map, replay `input_script_save_reload.txt`:
F5 = `SAVEGAME 9`, F9 = `LOADGAME 9`; stall = worst `frame_ms` in the tick window; median of 3 runs,
macOS arm64, wgpu, retail data copy). Frame-time logging is `HP2_FRAME_TIMING=1`, which now also
prints a per-operation breakdown of every `LoadMap` (`<HP2_PERF> load_phase`).

| Operation | Before | After |
| --- | --- | --- |
| Save game (game stall) | 336 ms | 18 ms |
| Save game (blocking, `HP2_SYNC_SAVE=1`) | 336 ms | 263 ms |
| Load saved game | 826 ms | 420 ms |
| First map load at startup (`LoadMap`) | 390 ms | 293 ms |

* **Background save.** `SAVEGAME` `fork`s. The child is a copy-on-write snapshot of the process and
  runs the unchanged blocking `save_game_with` (no GPU, no progress screen, no logging, stdout and
  stderr to /dev/null, `_exit`). The parent applies the live-state updates the blocking save made
  after writing (brush tracker, destroyed-actor cleanup, mover positions, `LEVACT_NONE`, cache flush)
  and returns. The next save, `LOADGAME`/`Browse`, `LoadMap`, the `RestartSounds`/cache-copy exec path
  and shutdown first wait for the child (`finish_pending_save`); a child that fails or exceeds
  30 s is replaced by a blocking save. `HP2_SYNC_SAVE=1` restores the blocking path.
  Risks: forking a multithreaded process is only safe because the child touches no GPU/SDL state and
  allocates; a lock held by another thread at fork time could hang the child (the timeout then
  falls back). Stress runs (repeated saves 3 ticks apart, save followed by load 2 ticks later, on two
  maps) passed with no stalls. `Tests/SaveAsyncEquivalence.py` (`save_async_equivalence`) proves the
  slot files equal the blocking save's except the 16-byte random package GUID (also different between
  two blocking runs) and that the stall is under half the blocking stall.
* **Hashing.** `hp2_core::fast_hash` (FxHash-style) replaces SipHash in the save tables and class/
  access maps; name comparison in the property archive no longer allocates. Blocking save 336 -> 263 ms.
* **Load sort.** `sort_loaded_from` read three dependent pointers per comparison. Keys are now read once
  per object and sorted with the same quicksort and the same decisions. Load/startup 390 -> 293 ms.
  RNG traces on Entry, Grounds_hub, Adv1Willow and Quidditch are byte-identical to the build before it.
* **Fade-out shortened (visible change).** Before a level is replaced, `LoadMap` draws a fade-out for
  `Console.FadeoutTime` seconds of wall time (~0.5 s in retail), it is now 25% of
  that (`HP2_LOAD_FADE_SCALE=1` restores the original; any value in (0, inf) is accepted).
* **Cutscene skip.** Not a load operation: holding Space during a cutscene (debug mode only, `HPConsole`)
  calls `SloMo(8.0)` and fast-forwards the cutscene threads, i.e. it runs game time at 8x. It is as fast
  as the per-frame cost allows; the map-load speedups above apply when a cutscene ends in a level change.
  Not changed.
* Remaining load cost (Adv1Willow load, 420 ms): EndLoad ~140 ms (package preload), garbage collection
  ~128 ms, fade ~125 ms.

## Change 5: constant-time object liveness (hp2-core, hp2-engine)

The Rust menus/HUD and the stock settings adapters checked that an object pointer was still alive by
scanning the whole object table (`(0..object_count()).any(..)`), many times per frame; 45% of
main-thread time in Entry was `CoreAccess::object_at`. `ObjectStorage` now keeps a pointer -> slot map,
updated when a slot is published or removed, and `CoreAccess::contains_object` answers the same
question without dereferencing the pointer. Uncapped, `-wgpu`, retail data copy, 400-600 ticks:

| Scene | Before | After |
| --- | --- | --- |
| Main menu (Startup, frontend on) | 10.70 ms (~93 fps) | 3.64 ms (~275 fps) |
| Entry, Rust HUD | 10.2 ms | 3.25 ms |
| Grandstaircase_hub, Rust HUD | 18.4 ms | 8.5 ms |

With the fix, the Rust HUD costs the same as `HP2_STOCK_HUD=1` (Entry 2.9-3.4 ms, Grandstaircase_hub 8.5 ms).

## Change 6: map-load garbage collection (hp2-core, hp2-engine)

Garbage collection is the largest part of a level switch (PrivetDr: 88-98 ms of ~135 ms). Two costs in it
were pure waste:

* `ArchiveRoot::new` re-interned the class names `StringProperty`, `StrProperty` and `StructProperty`
  (and `ObjectProperty` per class property) for every object it marked. `CoreAccess::property_type_names`
  now interns them once per run.
* The mark pass built a full-name `Vec<u32>` for every reference edge and every destroyed object only
  to hand it to a trace sink that `LoadMap` discards. `DirectGc` now skips that when nothing is
  listening; `HP2_GC_TRACE` still turns the trace on, and object order, destruction order and RNG use
  are unchanged.

Interleaved A/B, same machine, retail data copy, wgpu, `HP2_FRAME_TIMING=1`, `--ticks 60`, 3 runs each,
median `LoadMap` wall time to the first drawn frame:

| Map | Before | After | Change |
| --- | --- | --- | --- |
| PrivetDr | 134 ms | 104 ms | -22% |
| Adv1Willow | 190 ms | 141 ms | -26% |
| GreatHall_G | 126 ms | 91 ms | -28% |
| Grounds_hub | 251 ms | 208 ms | -17% |
| Quidditch | 222 ms | 188 ms | -15% |
| Duel01 | 121 ms | 92 ms | -24% |

The startup `Entry` load is 350 ms -> 310 ms. PrivetDr's `Gc` phase went 97.7 ms -> 57.0 ms. What is left is
the per-object property walk (`property_archive::load_one` scans the class property list linearly for
every tag, as the original does) and `EndLoad`; neither was changed.

## Image-quality features (Options > Graphics; render scale in Display)

| Setting | Ini key `[WgpuDrv.WgpuRenderDevice]` | What it does |
| --- | --- | --- |
| Mipmaps | `Mipmaps` | Full mip chains for uncompressed textures (the port uploaded only mip 0, so distant surfaces shimmered). Linear-light box filter, alpha-weighted colour, masked coverage preserved per level (`hp2-wgpu/src/mipmaps.rs`). |
| Edge AA | `AlphaToCoverage` | With MSAA, masked surfaces (foliage, fences, hair) use alpha-to-coverage with sharpened alpha: antialiased cut-out edges. Only on multisampled, unblended pipelines. |
| Light filter | `SmoothLightmaps` | Cubic B-spline lightmap filtering from four bilinear taps; removes bilinear diamond patterns on low-resolution lightmaps. |
| 3D Scale 125-200% | `RenderScale` up to 2.0 | Supersampling: the world renders larger and the composite filters it down. |

Measured (macOS arm64, wgpu, retail, uncapped, 4x MSAA, 2 runs each): Grounds_hub p50 10.9 -> 11.1 ms
with all three on, GreatHall_G 6.1 -> 6.0 ms (noise); map loads unchanged (textures upload lazily).
200% scale on Grounds_hub: 11.3 ms p50. High-frequency noise in a distant wall/fence crop (mean
horizontal gradient) 18.7 -> 14.3 with the features on. With all three off the output matches the
previous build except 2 pixels in one Grounds_hub frame (shader compilation with override constants).
Animation smoothing needed nothing: vertex meshes already interpolate between keyframes every frame.

## Game speed

Normal play is real time: the loop uses the measured frame time, capped at 0.1 s per tick, times the
level's `TimeDilation`. `--fixed-dt`/`-testticks` exist only for tests. `HP2_FRAME_TIMING=1` now also prints
`game_speed` (game seconds per wall second). `Build/speed_probe.py` on PrivetDr with a focused window:
1.00 at frame limits 30, 60, 144 and 1000. `Build/dt_probe.py`: Quidditch, Entryhall_hub and the title scene
look the same at equal game time at 30 and 144 fps. Frames over 100 ms run in slow motion (clamp), and an
unfocused window is capped to 10 fps by the engine.

## Disclosure

A profiling run on 10 Nov used the real HOME for about ten minutes before `perf_profile.py` was fixed
to isolate it; the game rewrote `~/Library/Application Support/Harry Potter 2/User/HarryPotter2.log`
(a log file; no ini or save changed by timestamp). The previous log content was not preserved.

## Uncapped menu investigation (13 November 2026)

The GPU-load report is not resolved by reducing the frame limit or image quality.
These measurements retained 1000 FPS, VSync off, 100% render scale, 4x MSAA, 16x
anisotropy and the default quality features. macOS arm64, Apple M1 Max, wgpu,
800×600, bitmap text; isolated homes and verified `retail-only` data. Fixed-step,
570-tick replay measurements are development evidence, not real-time gameplay or
an exclusive GPU-utilization/power measurement.

`HP2_GPU_TIMING=1` opts into renderer timestamp queries when supported. It requests
no query feature/resources when unset. Three bounded asynchronous readback slots
sample every eighth frame without waiting. The timestamps bracket the real clear
and final presentation render passes; discard samples containing intermediate
flushes when interpreting this span as GPU render work. The span includes any
CPU-induced gap between those passes, not just GPU busy time.

After frame 128, 56 zero-flush samples per scene from the retained build-7 producer:

| Scene | Mean span (ms) | Median (ms) | p95 (ms) |
| --- | ---: | ---: | ---: |
| Options | 0.778 | 0.658 | 0.751 |
| Entry | 0.542 | 0.547 | 0.586 |

Evidence root: `out/task-20261113/Artifacts/settings-gpu-01/`.
`gpu-timing-real-passes/report.json` records executable SHA-256
`a4f8e4167dc5fa44ebe2cb3f7404cc2c125078a41e75b9620de3339dc67d2c63`,
configuration, per-frame samples and retail manifest SHA-256
`fdfac0cb271379c9d0b61fd72a43cbdeb879125be547eca662c804559bf924eb`.
`uncapped-before/report.json` and `uncapped-after8/report.json` retain three
processes per scene, complete CPU frame distributions and binary identities.
They do not establish a general gameplay speedup or a fix for the reported GPU
load. Global GPU counters included other running applications; Xcode GPU tracing
was unavailable with the installed Command Line Tools.

Standalone PrivetDr4/Grounds_hub probes emitted `CutError` diagnostics and are
retained as failures, not valid campaign/performance qualification. A normal
campaign started through New Game, high-resolution/high-DPI presentation and
exclusive GPU/power attribution remain necessary to explain the reported load.

Final menu build `276f42ab6b31762c5584a977ad4fef69de8925e3c5cf2997c895c0b630e49c81`
was measured with the same settings/Entry inputs in `uncapped-after10/report.json`.

| Scene | Before: per-run p50 (ms) | Final: per-run p50 (ms) |
| --- | --- | --- |
| Options | 5.455, 5.091, 5.392 | 5.215, 5.345, 5.647 |
| Entry | 2.807, 3.086, 2.858 | 2.867, 3.009, 2.891 |

The third final Options run had a 29.560 ms mean and 158.137 ms p95 despite a
5.647 ms median. That outlier remains in the evidence; no rerun replaced it.
These overlapping medians and noisy tails do not qualify a performance improvement.
No frame cap or quality option was lowered to make the result look better.

## State binding and texture submission fixes

The current macOS arm64 retail build caches successful compiled-state receiver
layout checks by owned-object lifetime, reflection epoch, catalog epoch and
descriptor identity. Profile/state checks and semantic resume selection still
run. Metadata loading/linking and reflected-field destruction invalidate layouts.

Texture overwrites now submit only when the same cache resource has pending or
already-encoded readers. ClearZ and world-scope dispatch retain reader identities
until submission; native text/cache-clear synchronization remains conservative.
`HP2_TEXTURE_TRACE=1` records bounded resource/update/submission diagnostics
(default start frame 120; `HP2_TEXTURE_TRACE_START` overrides it).

Evidence: `out/fps-fixes/`, including expanded per-process commands in
`focused/*/plan.json`, `comparison.json`, `texture-trace.log`, native menu
captures, behavioral logs and `final-invariants.json`. The before executable is
`ac11d5ae0b36fa3623228316e0d64116d9be9542d58ec8e227371fbee990e522`;
the measured after executable is
`8ac4953358899c4f49c8e56e25e66aaed9d198e9792ed9d32859eef6d987d059`.

Three interleaved before/after repeats, 600 fixed 1/60-second ticks, 800×600,
offscreen Metal, no sound, RNG seed 1234, 1000 FPS ceiling and identical factory
quality settings produced these medians of per-run interval percentiles:

| Workload | Before p50/p95/p99 (ms) | After p50/p95/p99 (ms) | Warm flushes before/after |
| --- | --- | --- | --- |
| Adv6Goyle | 15.696 / 21.380 / 23.678 | 9.247 / 10.307 / 11.323 | 0 / 0 |
| Copied campaign save | 8.902 / 9.956 / 11.077 | 6.795 / 7.527 / 8.075 | 18 / 0 |

These are combined-change workload results, not native presentation FPS or
isolated per-change gains. Test recompilation overlapped the interactive runs.
The retained old-save second run has p95 25.337 ms; old-Goyle first-run maximum
is 1259.289 ms. No noisy run was replaced. First-frame hitches remain.

Goyle's frame-180 pixels and 44,696,877-byte RNG traces match exactly. The save's
frame differs at five pixels (green channel, maximum delta 3); an additional
untouched-before run independently varies at the same five pixels (maximum
delta 2). Save captures are not claimed pixel-identical. GPU readback regressions
cover overwriting tile, light and fog resources with pending/ClearZ-encoded
readers and are selected by the maintained `wgpu_draw_arena_gpu` CTest.

State ownership, receiver rejection, sleep/stop/loop, source admission and legacy
save tests passed. First failures exposed stale mixed-VM routing assumptions and
an outdated partial resume catalog in tests; those failures remain in the logs.
The migrated save test preserves operand/out-of-range rejection, cross-backend
wire bytes and resumed effects against the production catalog. Personal files,
retail data and the installed application remained unchanged. Native menu
rendering was inspected; Linux, campaign-wide gains and native pacing are not
qualified by this change.

An additional visual-clock-controlled comparison used the existing
`--sound offline --capture` mode (sets `HP2_DETERMINISTIC_VERIFICATION=1`).
It still differs at the same five pixels, maximum delta 5:
`out/fps-fixes/deterministic-pixels.json`. Fixing the clock did not establish
pixel parity or prove the cause. Viewport-time texture animation and
pointer-indexed light flicker are source candidates, not established attribution.
No golden was refreshed and no frame cap or image-quality option was lowered.

Changed production paths are `crates/hp2-core/src/script_state_binding.rs`,
`script_runtime.rs`, `object_owner.rs`, `object_storage.rs`, `core_lifetime.rs`
and `core_metadata.rs`; and `crates/hp2-wgpu/src/lib.rs`, `native_text.rs` and
`world_scale.rs`. Contract migration is in
`crates/hp2-engine/src/script_state_profile_tests.rs` and
`script_state_save_profile_tests.rs`; this performance document records evidence.
No installed app or personal save was replaced. The per-owned-object cache adds
32 bytes; allocation/latency effects were not independently measured.

Exact configured behavioral selections, each observed by its own CTest result:

```sh
cmake --build --preset macos-arm64 --target hp2_game_rust
for name in native_script_state_ownership_contracts \
  native_script_state_receiver_contracts native_script_state_contracts \
  native_script_state_source_contracts native_script_legacy_save_contracts \
  wgpu_draw_arena_gpu wgpu_surface_round_trip wgpu_lumos_readback \
  texture_p8_upload_round_trip; do
  ctest --preset macos-arm64 --output-on-failure --no-tests=error -R "^${name}$"
done
```

Reproduction for the combined-change workloads uses the retained private-input
runner (all game subprocesses have isolated HOME/CFFIXED_USER_HOME/XDG/TMP):

```sh
PY=/Users/mike/Code/hp2/out/game-rust-runtime.ITZblnvI/python/bin/python
for n in 1 2 3; do
  for phase in before after; do
    BIN="$PWD/out/macos-arm64/hp2_game_rust"
    test "$phase" = after || BIN="$PWD/out/fps-fixes/hp2_game_rust.before"
    "$PY" -B out/fps-fixes/measure.py "paired-fixed-$phase-goyle-$n" --engine-bin "$BIN" --kind cold
    "$PY" -B out/fps-fixes/measure.py "paired-fixed-$phase-save-$n" --engine-bin "$BIN"
  done
done
HP2_BACKGROUND=1 HP2_HIGHDPI=0 HP2_RNG_SEED=1234 \
HP2_ARTIFACT_DIR="$PWD/out/fps-fixes/rng" \
"$PY" -B Build/rng_equiv.py \
  --a "$PWD/out/fps-fixes/hp2_game_rust.before" \
  --b "$PWD/out/macos-arm64/hp2_game_rust" \
  --data-root "$HOME/Library/Application Support/Harry Potter 2/Data/Retail" \
  --out "$PWD/out/fps-fixes/rng" --maps Adv6Goyle --ticks 600
```

Use new case names for additional measurements; do not overwrite retained first
failures or treat diagnostic/capture runs as throughput samples. Status:
implemented, reviewed, integrated and behaviorally verified for the named
macOS retail paths; save-scene exact pixel parity remains unresolved. This is not
a release, Linux qualification, installation or completion of the remaining
menu/pacing/first-frame/cutscene performance work.

## Menu and render follow-through

The follow-through uses `out/fps-complete/` and retains the preceding executable
(`8ac4953358899c4f49c8e56e25e66aaed9d198e9792ed9d32859eef6d987d059`)
as `hp2_game_rust.before`. All launches use the canonical private-home
`Build/game_test.py` owner and the same verified retail overlay. No installed
application, personal settings, save, retail package or golden is replaced.

Menu observer selections are owned by `EngineState` and invalidated by the
reflection epoch; invocation-local guards retain the original outer event-pump
lifetime. Resolution-page membership additionally uses the canonical object
storage revision, including removal and slot replacement. Cached slot indices
are checked before use. Display queries remain live when pages exist, rather
than caching a window mode or assuming that unchanged object count means
unchanged membership. Unrelated object churn can conservatively rebuild the list.
Text metric lookups borrow string keys and retain font-map capacities on clear.

Invisible CoreText measurements have a provider-owned, bounded idle-layout
cache. Its key includes the request, font inputs and the system font registry
epoch; hits compare borrowed strings before allocating an owned key on a miss.
Subtitle views retain layout only when the model and freshly measured metrics
are unchanged. Script/native measurement calls, order and errors remain live.
Bitmap Canvas compatibility is not routed through CoreText.

### Saved-scene lightmap padding

The previous five-pixel nondeterminism is attributed, not waived. Two fixed-clock
pre-fix runs have identical logical texels but seven different source bytes in
the padding of the same 32×32 RGBA7 lightmap, whose valid clamp is 20×20.
Every differing byte is below the valid rows (rows 21 or 23). The producer
allocates rows only through `VClamp` and initializes columns only through
`UClamp`; reading a full `USize × VSize` upload was therefore invalid.

The upload now borrows only initialized row spans, edge-extends into reusable
owner scratch storage, then generates mips from defined pixels. It does not
initialize or read across the producer's unused row gaps. Two independent fixed
runs have identical bytes for all 18 frame-180 uploads and pixel-identical saved
frames. Evidence: `prefixed-input-byte-differences.json` and
`fixed-padding-pixel-proof.json`. The defined mip edges intentionally change
64,191 pixels relative to the undefined pre-fix rendering (maximum channel
delta 32); `padding-visual-change.json` records that change. This is a bounds
and image-correctness fix, not a bit-parity claim or a golden refresh.

### Native pacing attribution

`HP2_NATIVE_PACING=1` buffers bounded, monotonic-clock event-loop and renderer
spans. The native retail-menu diagnostic acquired 599 drawables with requested
and configured `Immediate` presentation and actual Metal
`displaySyncEnabled=false`. Each of 480 warm scopes delivered exactly one
redraw callback; there was no zero-callback retry loop. Median callback tick
time was 3.869 ms, acquire 0.019 ms, submit 0.326 ms and present 0.014 ms.
The 8.349 ms median native interval includes the measured AppKit/run-loop
envelope. No VSync fallback or application sleep cap was demonstrated, so this
work does not bypass winit redraw/transaction rules or claim a native pacing
speedup. See `native-pacing-attribution.json`.

Cold traces distinguish actual engine ticks from renderer-frame indices.
The measured direct-save startup's 509 ms tick spends 505.6 ms in server
travel, while the direct-map first tick spends 140.7 ms in client drawing.
Texture/mip/pipeline counters alone do not explain those hitches. Disabling
the optional GPU timing probe still measures 138.9 ms for the direct-map
first tick and 512.0 ms for the direct-save startup; the probe is not the
dominant cause. These are retained diagnostics, not qualified throughput runs.

An owned-process launch barrier (`measure.py --sample --sample-delay 0
--sample-launch-barrier`) attaches the sampler before the short first tick.
The retained `diagnostic5-goyle-barrier-sample/cpu.sample.txt` stack captures
`HPConsole.RenderUWindow → UWindowWindow.CreateWindow → FE_Book.Created`,
including input-page construction and localization. The approximately 100 ms
console span is real retail UI initialization, not CoreText glyph shaping.
Constructors and their synchronous side effects are not skipped or deferred.
The profiled config comparator now avoids calling locale-aware `towlower`
when the two scalar values are already identical; differing scalars still use
the original folding semantics. This does not claim to eliminate page creation,
synchronous map loading or GC. `cold-attribution.txt` retains the phase evidence.

Renderer housekeeping borrows initialized RGBA inputs and mip level zero,
reuses the encoded-texture-read map capacity across submissions, and uses an
exact-formula, lazy sRGB decode table. These are bounded reductions; texture
quality, simulation delta, draw distance and presentation policy are unchanged.

### Cutscene preservation and limits

The bounded `HP2_CUTSCENE_TRACE=1` observer runs around the actual engine tick,
not only paint. `cutscene-cue-attribution.json` records observed asynchronous
animation overlaps and completions in the retail Privet intro. Both executables
retain 12 `CutError` log entries; none is suppressed. The first parser errors
follow the shipped block-comment delimiter, and later warnings accompany
authored asynchronous commands. The trace does not establish original-retail
animation-duration parity. Reference VM mode is unsupported by this executable.
Consequently these intro runs are not clean throughput qualifications.

At fixed frames 400, 800, 1200 and 1700, the lower 800×75 caption regions are
pixel-identical before and after the layout/cache changes.
`subtitle-pixel-equivalence.json` records the exact images and crop. Scene
padding changes are accounted for separately above; no golden was refreshed.

The configured `renderer_host_contracts` target still forces prototype data;
it is not run as retail evidence. The isolated odd-clamp regression and actual
retail save captures exercise the changed upload path instead. The configured
`canonical_save_reload_smoke` and `canonical_renderer_smoke_maps` commands use
the verified retail root despite stale `data-prototype` labels. Those labels
are not data provenance.

### Regression coverage

`runtime_performance_cache_contracts` is permanent, data-free CTest coverage:
object-slot destruction/reuse, fresh subtitle metrics and invalidation, initialized
RGBA7 clamp expansion, and (on macOS with `text-coretext`) native measurement-key
invalidation. The registration requires all four exact cases on macOS, three on
Linux; this run verifies only macOS. It uses the existing optimized test profile
and shared Cargo cache, not a second unoptimized dependency graph.

The first 29-target pass retained two native-click blocks and two GC-fixture
failures. The GC witnesses watched interpreter `FunctionEnter` only, missing
production `CompiledCall { phase: FunctionEnter }`; they now recognize both
real entry forms, with all lifetime/error assertions unchanged. Both exact GC
targets then passed. The new slot-reuse fixture initially attempted to construct
abstract `Core.Object`; its replacement object is now the existing concrete
`Core.TextBuffer` fixture, preserving the different-class/same-slot assertions.
All four cache/clamp regressions pass, including their combined permanent CTest.

The first direct-check attempt failed linking with `ENOSPC`, before executing
any case. Only this run's duplicate dependency artifacts and failed-link objects
were removed (311,648,174 bytes; `duplicate-build-cleanup.json`); user files and
unrelated caches were not purged. Reusing the configured optimized profile
resolved that resource failure. Original failure logs remain retained.

Native-click qualification was initially blocked by
`CGSSessionScreenIsLocked=true`. Neither first HiDPI attempt launched a game;
neither was a pass. No desktop guard was bypassed and no offscreen result was
relabeled as visible-surface acceptance. The original block remains in
`native-qualification-blocked.json`; acceptance after manual unlock is below.

Changed runtime owners in this follow-through are
`hp2-core/src/{core_access,object_storage,core_config}.rs`,
`hp2-engine/src/{core_owner,stock_resolution_display,ui_mirror,ui_host,ui_hud,ui_cutscene,render_device_owner,game_engine_owner,game_tick_owner,game_draw_owner,console_owner,ui_console_views}.rs`,
`hp2-wgpu/src/{lib,mipmaps,texture}.rs`, and
`hp2-game/src/main_loop_services.rs` (all under `crates/`).
`Build/CMake/HP2Targets.cmake` registers the new regressions. The GC witness
changes are test-only; no runtime error or callback was suppressed.

### Controlled offscreen comparison and initial verification

Initial status: implemented and integrated; offscreen retail verification
complete, native interaction/throughput blocked by the desktop lock. That
native gate was subsequently cleared; see the acceptance record below.
macOS 27.2.1 arm64, Apple M1 Max, Metal; release features
`native-audio,native-window,renderer-wgpu,text-coretext`.
No Linux/Vulkan qualification is implied.

Final executable: `out/macos-arm64/hp2_game_rust`,
SHA-256 `64196c3cb5ba1bd7e305253fda3d55a8d5e5fe8cd7f1a9437b3668282871c15e`.
The comparison baseline is the follow-through baseline recorded above, not
the earlier binary preceding the state-validation/submission fixes.

Three interleaved pairs per workload, AB/BA/AB, 800x600, factory 4x MSAA,
VSync off and the same fixed simulation clock. Menu/save/Goyle use no sound;
intro uses offline audio. No capture, CPU sampler, GPU timestamp probe,
diagnostic trace or compilation overlaps these throughput runs. Values below
are medians of three per-run p50 frame intervals; brackets show the range of
those three p50s. They are not visible-window FPS.

|Workload|Before, ms [range]|After, ms [range]|Interval reduction|
|---|---|---|---|
|Menu, offscreen|3.329 [3.323–3.376]|2.904 [2.873–2.912]|12.8%|
|Saved scene|5.975 [5.957–5.995]|5.556 [5.550–5.559]|7.0%|
|Adv6Goyle|8.232 [8.165–8.328]|7.688 [7.679–7.740]|6.6%|
|Intro, diagnostic only|5.375 [5.342–5.382]|4.694 [4.644–4.734]|12.7%|

All six intro samples retain the same twelve `CutError` entries; that row
is explicitly **not** clean playback or throughput qualification. No asset,
parser, warning policy, playback timing or golden was changed to green it.
Cold stalls are not eliminated: final runs still have roughly 140 ms first
draws and 500 ms synchronous save-world replacement. The retained profiles
attribute those to required script/menu construction and loading phases,
not a remaining large mipmap/pipeline stall. No skip, deferred callback,
lower quality, or shifted/prewarmed script execution disguises them.

The first comparison stopped during the third saved-scene pair with `ENOSPC`.
Its failure log and nineteen completed runs remain intact. Byte-identical
save files in completed, task-owned private homes were converted to independent
APFS copy-on-write clones: 122 files, 241,720,512 logical duplicate bytes.
Content hashes were verified unchanged; no personal file was linked, removed
or rewritten. The interrupted saved pair and remaining Goyle/intro pairs ran
under fresh names after this investigated resource correction. The unmatched
original third saved baseline is retained but excluded from the complete-pair
summary. See `private-input-storage-clones.json` and
`controlled-comparison-final.json` for selection, noise, p95/p99 and raw commands.

Final evidence under `out/fps-complete/`:

- `qualification-final.json`: 28 named CTests passed, two native-menu targets
  blocked; original failures and subsequent investigated corrections retained.
  `runtime_performance_cache_contracts` permanently covers the four new cases.
- `rng-current/`: the two 600-tick `Adv6Goyle` RNG streams are byte-identical,
  44,866,353 bytes each.
- `final-visual-equivalence.json`: final-binary saved-scene frame 180 is
  pixel-identical across two fresh processes; subtitle regions at frames
  400/800/1200/1700 are pixel-identical to baseline. Final saved-scene and
  intro frame 800 captures were opened and inspected. These are offscreen
  pictures, not native-click acceptance.
- `final-invariants.json`: verified retail manifest/index identity still
  matches the retained inventory; all 25 personal files and the installed
  application executable are unchanged. This is overlay integrity, not
  independent original-media authentication. The performance build is **not
  installed**, and no release, commit, oracle or personal save was modified.

Executed commands (all from the repository root; full per-target commands
and logs are retained in the qualification ledger):

```sh
cmake --preset macos-arm64
ctest --preset macos-arm64 --output-on-failure --no-tests=error -R '^runtime_performance_cache_contracts$'
cmake --build --preset macos-arm64 --target hp2_game_rust

PY=/Users/mike/Code/hp2/out/game-rust-runtime.ITZblnvI/python/bin/python
"$PY" -B out/fps-complete/paired_measurements.py --workloads menu-offscreen saved goyle intro --result-prefix paired-offscreen
# First attempt stopped with ENOSPC; resource correction is recorded above.
"$PY" -B out/fps-complete/paired_measurements.py --workloads saved goyle intro --repeat-start 3 --case-prefix paired-resumed --result-prefix paired-resumed
"$PY" -B out/fps-complete/summarize_measurements.py
"$PY" -B Build/rng_equiv.py --a out/fps-complete/hp2_game_rust.before --b out/macos-arm64/hp2_game_rust --data-root '/Users/mike/Library/Application Support/Harry Potter 2/Data/Retail' --out out/fps-complete/rng-current --maps Adv6Goyle --ticks 600
"$PY" -B out/fps-complete/verify_invariants.py
```

The retained output directories are exclusive: do not overwrite them to rerun.
The original native gate required manual desktop unlock before both exact
HiDPI targets and controlled visible-window measurements could run. The next
section records completion of that gate. A full 42-map release sweep, other
platforms, elimination of mandatory loading cost, and clean original-intro
playback parity have not been established by this work.

### Native menu acceptance after manual unlock

The desktop prerequisite cleared after the user manually unlocked macOS.
Both exact `retail_native_menu_hidpi_0` and `retail_native_menu_hidpi_1` CTests
passed on the same final executable SHA-256 recorded above. Each executed
24 visible page transitions: Options categories, repeated Input → Key bindings
→ Input navigation, Credits, New/Load slot pages, Quit cancellation and normal
shutdown. They reported 4,992 and 5,020 real window presentations respectively,
no outdated/other presentation failures, exit status zero and no forced
process-group cleanup. Main, Display and Key bindings captures were opened
and visually inspected for both HiDPI settings. No development level selector
or staging room appeared.

Final named-domain result: **30 CTests passed, zero blocked**.
`out/fps-complete/qualification-native-final.json` retains the initial blocks
and investigated failures alongside the successful native attempts.
`native-capture-review.json` links the actual own-application-window captures
and full reports under the two CTest artifact roots.

Three interleaved visible-window menu pairs completed with the same factory
800x600/4x MSAA workload and uncapped settings. Values are medians of three
per-run p50s; brackets show their range:

|Native menu metric|Before, ms [range]|After, ms [range]|
|---|---|---|
|CPU tick|4.110 [3.845–4.193]|3.771 [3.496–3.805]|
|Frame interval|8.337 [8.326–8.344]|8.329 [8.329–8.330]|

CPU tick cost falls 8.2%; visible cadence is effectively unchanged within
the run-to-run range, near an 8.33 ms interval. This is **not** a visible-menu
FPS gain claim. The native event-loop/presentation envelope still matters;
the offscreen improvements must not be substituted for native throughput.

The first native pair completed, but the second attempt hit `ENOSPC` writing
its report. Its failure was retained. Three task-owned historical diagnostic
binaries were losslessly gzip-archived with decompressed SHA-256 verification;
the two identical RNG pairs became independent APFS copy-on-write clones.
`native-storage-correction.json` records 373,345,480 logical bytes reclaimed,
all original hashes, modes and archive paths. The remaining two pairs used
fresh names after that resource correction. An owned `caffeinate -d -i`
lease prevented idle sleep during those pairs and was stopped/reaped afterward;
the desktop prerequisite was clear at their start and end. No compilation,
capture, profiler or GPU timestamp probe overlapped the timing runs.
`native-comparison-final.json` retains the six runs, selection and percentiles.

`native-final-invariants.json` verifies retail inventory identity, all
25 personal files, the installed app, the production executable and the
archived diagnostic identity after all native processes finished. The
performance build remains **not installed**; no commit or release was made.
The initial-draw/loading costs and original-intro qualification limits above
remain explicit, not silently promoted to passes.

Additional executed commands:

```sh
ctest --preset macos-arm64 --output-on-failure --no-tests=error -R '^retail_native_menu_hidpi_0$'
ctest --preset macos-arm64 --output-on-failure --no-tests=error -R '^retail_native_menu_hidpi_1$'
"$PY" -B out/fps-complete/paired_measurements.py --workloads menu-native --result-prefix paired-native
# First pair retained; the second attempt stopped with ENOSPC.
"$PY" -B out/fps-complete/paired_measurements.py --workloads menu-native --repeat-start 2 --case-prefix paired-native-resumed --result-prefix paired-native-resumed
"$PY" -B out/fps-complete/verify_invariants.py --report out/fps-complete/native-final-invariants.json
```

### Unskipped retail intro follow-through

The next investigation used the same macOS arm64 production executable,
Metal renderer and verified retail overlay. Its native-window/audio/CoreText
features remained unchanged; playback used hidden 800x600 rendering, offline
deterministic audio, fixed 30 Hz simulation and isolated factory user homes.
This is behavioral evidence, not audible-device or visible-window acceptance.

The initial 6,000-frame run reached the flying-car scene, not gameplay.
A distinct 12,000-frame scenario then ran without Enter/skip input through
`00001PrivetIntro`, Parts 2 and 3, `00020FlyingFordIntro`,
`00020FlyingFordEnd` and `00030WhompCrash`, reaching playable `Adv1Willow`.
Actual before/after captures show ordinary W input moving Harry and the
follow camera along the path toward the ivy-covered wall. Cinematic bars
are gone and the gameplay health HUD is visible.

The preserved task-start Rust executable ran the same longer fixture.
Both processes exited zero after 12,000 frames, with the same six scene
starts and the same ordered **42 CutError log lines / 21 reported
conditions**. Each condition prints a context line and a message line.
These diagnostics therefore predate the FPS changes; they are not newly
introduced by those changes. Both qualification commands still exit 1
with `clean_sample=false` and `throughput_eligible=false`.

The diagnostics include malformed comment text, unfinished cues, cross-thread
camera ownership, unmatched release aliases, an unsupported BaseCam Message
and a missing CutMark30. The pinned retail parser emits pending-cue warnings
and continues dispatch; it does not reject those commands. This does not
establish that every warning is harmless or that native-original animation
timing matches. Current playback emitted 853 bounded trace events; the
task-start executable emitted none, so exact command/cue timing comparison
is unavailable. No runtime, generated script, retail asset, warning gate or
golden was changed. No FPS claim comes from these diagnostic runs.

`out/retail-intro.3cozsj6s/` retains preflight provenance, fixtures, exact
invocations (`command.json`, `extended-command.json`, `taskstart-command.json`),
all qualification failures, ordered diagnostic comparison, visual
review and final invariants. Raw process logs and captures are under
`out/fps-complete/focused/retail-intro-{complete,gameplay,taskstart}-20261129/`.
All 25 personal files, retail inventory, production and baseline binaries,
and the installed app's retained identity remain unchanged. The performance
build is still not installed. F5 was issued as a probe, but an additional
manual save was not established; this is not save/load acceptance.

Gameplay handoff and movement are observed. Clean intro qualification and
independent original-native parity remain unresolved; no speculative runtime
patch was justified by this comparison.
