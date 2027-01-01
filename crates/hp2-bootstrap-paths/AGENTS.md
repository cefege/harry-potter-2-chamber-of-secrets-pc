# hp2-bootstrap-paths: data-root selection and overlay verification

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

Pre-`appInit` path policy: picks the game data root, reads the overlay manifest and
checksums with the original bootstrap's permissive JSON grammar, verifies indexed bytes,
and hands back a `VerifiedRetail` index. It does not write the overlay (`hp2-import`),
own runtime save/cache paths (`hp2-core`) or decide boot order (`hp2-launcher`,
`hp2-game`). OS-specific storage locations belong in `hp2-platform`; do not add new
`cfg(target_os)` branches here.

## Where things are

- `bootstrap_paths.rs`: `VerifiedRetail`, `validate`, `run`, `retail_install_dir`,
  `runtime_configuration_paths`, the manifest/checksum verifier.
- `bootstrap_paths/runtime_configuration_contracts.rs`: config-path tests.

## Entry points

`hp2-game/src/boot_services.rs` and `first_run.rs`; also `hp2-engine/src/content_profile.rs`
and `hp2-core/src/core_ucc.rs`.

## Check your change

```sh
cargo xtask check hp2-bootstrap-paths  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^paths_bootstrap_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^data_identity_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^game_first_run_contracts$'
```

## Do not break

- `VerifiedRetail` exists only after manifest, checksum and indexed-byte verification.
  Accepting a legacy root is not a verified retail profile.
- Never select prototype or non-retail roots as a fallback.
- The permissive JSON rules (first duplicate wins, saturated integers, raw bytes).
