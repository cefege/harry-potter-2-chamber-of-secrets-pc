# hp2-import: retail data importer

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

This crate turns a player's retail installation or archive into the overlay the game
reads: it collects and classifies files, plans the assets, materializes them (copy or
hard link), and writes `overlay-manifest.json` and `overlay-checksums.txt`. It is a
library plus the `hp2_import` CLI (the binary needs the `archive` feature, which links
libarchive through CMake). It does not generate the ini text (`hp2-ini`), hash files
(`hp2-file-hash`) or verify the overlay at boot (`hp2-bootstrap-paths`).

The importer is planned to become a library used in-app on mobile; `hp2_import` stays a
thin CLI over it, and its arguments are a pinned contract (the macOS first-run flow runs
`--profile retail-only --output <data dir>`). Keep logic in the library, not `main.rs`.

## Where things are

- `main.rs`: argument parsing only (`--retail-root`|`--archive`, `--output`,
  `--profile safe|full|retail-only`, `--link-mode auto|copy|hardlink`, `--check`).
- `output.rs`: `Options`, `run_import`, output validation, staging and commit.
- `plan.rs`: asset plan, link-mode resolution, plan validation.
- `collect.rs`, `classify.rs`, `files.rs`: source walking, debris/prohibited paths.
- `manifest.rs`: manifest and checksum writers. `archive.rs`: libarchive extraction.
- `lower.rs`, `fold_table.rs`: case folding pinned to utf8proc. `util.rs`.

## Entry points

`hp2_import::output::run_import(&Options, None)`, called by `main.rs`. The game runs the
bundled binary from `hp2-game/src/first_run.rs`.

## Check your change

```sh
cargo xtask check hp2-import  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_library_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_path_safety_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_cli_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_path_process_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^importer_parity$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^native_free_import$'
```

## Do not break

- CLI flags, error texts and exit code 2 on failure are a contract.
- Manifest JSON bytes match `Build/prepare_retail_data.py`'s output.
- Archive member paths are validated; no path escapes the output directory.
- Known divergence: any hard-link probe failure falls back to copy (see `lib.rs`).
- `cargo test -p hp2-import` must work without libarchive (`archive` off).
