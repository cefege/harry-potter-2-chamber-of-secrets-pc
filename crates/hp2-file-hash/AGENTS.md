# hp2-file-hash: SHA-256 of files and bytes

Read the root [handbook](../../AGENTS.md) first.

Two functions: `hash(path)` returns the byte count and lowercase-hex SHA-256 of a file;
`hash_bytes(bytes)` returns the hex digest of a buffer. Used by `hp2-import` (checksums)
and `hp2-bootstrap-paths` (verification). It owns nothing else.

## Check your change

```sh
cargo xtask check hp2-file-hash  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^file_hash_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^paths_bootstrap_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_library_contracts$'
```

## Do not break

- Lowercase hex output and exact byte counts; both are written into overlay checksums.
- Interrupted reads (EINTR) are retried through `io::copy`, not reported as errors.
