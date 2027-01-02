# hp2-render: scene, lighting, particles and text layout

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

This crate holds the ported `UnRender`/`URender` algorithms: scene traversal, lighting,
mesh and sprite setup, particle systems, the software-line path, render statistics and
native text layout. It owns policy and math, not resources. `hp2-engine` owns the
renderer graph and every engine object it reads (`render_owner.rs`, `render_*_owner.rs`,
`game_draw_owner.rs`); `hp2-wgpu` owns the GPU device and draw submission; Canvas and
bitmap fonts live in `hp2-engine`.

## Where things are

- `scene_pipeline.rs`: BSP occlusion over pinned native layouts; `scene_pipeline/`: helper
  core, geometry and frames, and the draw walk (`draw.rs`).
- `lifecycle.rs`, `pre_render.rs`, `post_render.rs`, `precache.rs`: render phase policies.
- `light*.rs`, `light_manager.rs`: light tables, surface/actor lighting, light manager.
- `mesh*.rs`, `sprite*.rs`, `actor_sprite.rs`, `dynamic_items.rs`: mesh, LOD and sprite setup.
- `particle*.rs`: particle system, clip, shard and tube emitters.
- `softln*.rs`, `span.rs`: software line and span drawing.
- `services*.rs`, `state.rs`: `#[repr(C)]` callback tables and URender statics.
- `native_text_layout*.rs`: CoreText/FreeType layout (only with `coretext` / `freetype`).
- `console.rs`, `stats*.rs`: console and stat overlays.

## Entry points

`hp2-engine/src/render_owner.rs` calls lifecycle, pre-render, post-render and precache;
`game_draw_owner.rs` is its game-draw caller. The `render_*_owner.rs` / `*_provider.rs`
files in `hp2-engine` supply the service leaves this crate calls back into.

## Check your change

```sh
cargo xtask check hp2-render  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^scene_lighting_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^render_lumos_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^render_console_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^native_typography_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^render_lifecycle_failure_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^renderer_light_manager_contracts$'
```

`render_*_failure_contracts` are registered on macOS only. Visible changes also need
captured frames (see the root handbook).

## Do not break

- `services*.rs` field order and `#[repr(C)]` layouts are ABI.
- No reference into an engine array is held across a fallible native leaf; reread headers
  and list successors after each call. The first leaf failure stops the phase.
- Lighting and particle math, RNG consumption (`random.rs`) and iteration order are
  behavior; the `tests/*_replay.rs` / `*_reference.rs` fixtures pin them.
- `[Display] NativeText=False` bitmap text stays supported; do not route compatibility
  glyphs through `native_text_layout`.
- `coretext` / `freetype` stay off by default; bare `cargo test` must not need those SDKs.
