# hp2-fire: procedural fire, water, ice and wave textures

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

Port of `UnFractal.cpp`: the algorithm bodies for fire, sparks, water, wet, ice and wave
textures, plus their tables, palette and process-global RNG. It owns algorithms and the
fractal lifecycle policy, not the texture objects: `hp2-engine/src/fractal_owner.rs` and
`fractal_water_owner.rs` own the engine objects and call in. Module comments that mention
C++ shells or `hp2-ffi` exports describe removed code.

## Where things are

- `abi.rs`: shared `#[repr(C)]` types and the trace hook table.
- `globals.rs`, `tables.rs`, `palette.rs`: RNG, phase tables, `InitTables`, palette.
- `fire.rs`, `sparks.rs`, `sparks/redraw.rs`: fire diffusion and spark editor/redraw.
- `water.rs`, `wet.rs`, `wave.rs`, `ice.rs`: water, bump and ice effects.
- `lifecycle.rs`: fractal object lifecycle, source locking and backing ownership.

## Check your change

No CTest runs this crate's own unit tests; the engine owner tests exercise it.

```sh
cargo xtask check hp2-fire  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^fractal_owner_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^fractal_ice_alias_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^oracle_fire_texture_harness_contracts$'
```

`fractal_owner_contracts` is labelled `data-prototype`.

## Do not break

- `abi.rs` layouts are ABI. Texture bytes, RNG consumption and update order match the
  original for the same seed (`Build/rng_equiv.py`, `Build/frame_equiv.py`).
- Spark state round-trips through the texture (`store_spark_state_to_texture` /
  `spark_state_from_texture`).
