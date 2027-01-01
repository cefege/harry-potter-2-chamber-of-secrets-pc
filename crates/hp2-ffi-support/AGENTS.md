# hp2-ffi-support agent card

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

`hp2-ffi-support` is a small leaf library for `extern "C"` boundaries: a panic guard, a
`log` bridge to a C log sink, and `strerror` text that matches C++ `strerror(3)` /
`std::error_code::message()`. It depends only on `log` and `parking_lot`. It does NOT own
ABI layouts (`hp2-abi`), engine logging/output devices (`hp2-core` `output_device_file.rs`)
or any exported symbol itself; each consumer owns its own exports.

## Where things are

- `src/lib.rs` is the whole crate:
  - `guard(export, on_panic, body)`: runs `body` under `catch_unwind`, logs
    `HP2Rust: panic in <export>: <msg>` and returns `on_panic`.
  - `install_log_sink(Option<LogSink>)`: routes `log` records to a C callback as UTF-8
    lines prefixed `LOG_PREFIX` (`"HP2Rust: "`); repeat calls only swap the sink.
  - `strerror(code)`: OS error text without Rust's `" (os error N)"` suffix.
  - unit tests at the bottom of the file.

## Entry points

- `hp2-audio` `file_stream.rs` wraps its `extern "C"` stream callbacks in `guard`.
- `hp2-ini` `lib.rs` and `hp2-import` `util.rs` call `strerror` for error text.
- `hp2-launcher` declares the dependency but has no call site in its sources.
- No current caller of `install_log_sink` was found outside this crate.

## Check your change

```sh
cargo xtask check hp2-ffi-support  # Clippy, unit tests, then the CTests below
cargo test --locked -p hp2-ffi-support
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^file_stream_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^audio_lifecycle$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_library_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_path_safety_contracts$'
```

No CTest runs this crate's own tests; the CTests above cover its consumers.

## Do not break

- A panic never unwinds across an `extern "C"` boundary; the guard returns the caller's
  error value and logs once.
- Log line format: `HP2Rust: ` prefix, UTF-8, passed as (pointer, length), not NUL-terminated.
- `strerror` text must byte-match the C++ side, with no `(os error N)` suffix, and must stay
  thread-safe (do not switch to plain `libc::strerror`).
- The `LogSink` signature `unsafe extern "C" fn(*const u8, usize)` is an ABI contract.
