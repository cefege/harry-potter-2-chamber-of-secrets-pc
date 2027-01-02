# Rust style and port constraints

Use the BeautifulRust best-practices, review and port skills as guidance, subject to repository rules and observable compatibility. [AGENTS.md](../AGENTS.md) governs the task; [ARCHITECTURE.md](ARCHITECTURE.md) maps the current products. Prefer simple Rust ownership, narrow visibility, explicit domain types, useful errors, and tests of behavior. Avoid speculative abstractions and clones added only to satisfy borrowing. Separate safe policy from unsafe or SDK-facing adapters where the actual ownership boundary permits it.

For a port, read the original implementation, its callers and tests first. Characterize observable ordering, limits, failures and quirks. Map original behavior to Rust tests and keep unexplained behavior until a change is explicitly approved. Review soundness and correctness before style. Cite concrete source and consequences in review findings.

## Compatibility exceptions

These are reasons not to apply a generic BeautifulRust rule mechanically. They do not excuse undocumented unsafe code or a behavioral regression.

- **ABI and packing:** Preserve externally visible layouts, calling conventions, fixed-width fields, alignment, packing, status codes and required out-parameters. `repr(C)` alone does not prove a match. Check size, offsets, ownership and the matching native declarations and tests. Keep unsafe blocks small; state the invariants in `SAFETY` comments and document caller obligations.
- **`TCHAR`:** The engine's platform conventions include UTF-32 `TCHAR` assumptions. Do not replace this boundary with UTF-8 `&str` or `CString` merely for style; preserve encoding, termination, invalid input and length semantics. When comparing historical Apple C++ boundaries, preserve the meaning of its `MACOSX` guards. Rust uses the actual `target_os` and feature conditions; do not copy a C++ guard into Rust.
- **Reentry:** Native callbacks can synchronously reenter Rust. Do not hold an incompatible mutable borrow or lock across a callback; preserve callback ordering and state visibility. Test reentry and failure paths rather than assuming a callback is a leaf.
- **Drop order:** SDK objects, callbacks, guards and engine resources can require a specific teardown order and thread. RAII is useful only if its destruction order preserves that contract. Do not move cleanup across an observable callback or destroy an owner before its dependents.
- **Numerical behavior:** Preserve required integer widths, overflow, rounding, floating-point operation order, wire bytes and deterministic ordering. An idiomatic algorithm or mathematically equivalent expression can change results; characterize against the applicable reference before replacing it.
- **Exact dependency pins:** `Cargo.toml` deliberately uses exact versions. Do not replace them with version ranges solely because the generic skill recommends ranges. Dependency or lockfile changes need their own scope and verification.

Use `Result` for expected failure where the boundary permits it; do not silently alter a legacy error contract or unwind through FFI. Do not assume `catch_unwind` handles aborting panics or makes reentry safe. Preserve allocation/free ownership across a boundary. Use documented, narrow lint exceptions only when necessary, with a reason.

## Verification

Choose tests by the touched domain and production feature set, not by style alone. Check formatting with `cargo xtask fmt` (see Formatting below). A generic `--all-features` Cargo invocation may require platform SDKs or incompatible linkage; select supported combinations and report what was not checked. CTest registration, data profiles, artifacts and required behavioral evidence are described in [WORKER_CONTRACTS.md](WORKER_CONTRACTS.md). A compile, clippy run or component test alone is not runtime or retail verification.

## Formatting

Every hand-written crate is rustfmt-clean with the root [`rustfmt.toml`](../rustfmt.toml)
(edition 2024, `max_width = 110`, `use_small_heuristics = "Max"`) and the pinned stable
rustfmt. `cargo xtask fmt` checks it (it prints the diff and fails; CI's Linux x64 job runs
it) and `cargo xtask fmt --write` applies it. Format the code you touch in the same change.

Generated code is never formatted: the `hp2-script-aot*` crates are not selected, and a
generated module inside a hand-written crate (first line `// @generated ...`, such as
`hp2-abi`'s `engine/generated.rs` and the `compiled_script/generated_*.rs` files) is
declared with `#[rustfmt::skip]` on its `mod` line. rustfmt's `ignore` option would be
simpler but is nightly-only, and the stable rustfmt ignores it. `cargo xtask fmt` refuses
to run if a generated module lacks the attribute. A bare `cargo fmt --all` also reformats
the generated crates, so do not use it.

Keep a `// SAFETY:` comment directly above the `unsafe` block it justifies: when
formatting moves the block onto its own line (a wrapped argument, a match arm gaining
braces), move the comment with it. Prefer changing a test that reads Rust source as text
to be layout-insensitive over `#[rustfmt::skip]`; use a skip only where the formatted code
is genuinely worse, narrowly placed and with a comment saying why.

The formatting commits are listed in [`.git-blame-ignore-revs`](../.git-blame-ignore-revs);
`git config blame.ignoreRevsFile .git-blame-ignore-revs` makes `git blame` skip them.

## Lints

Every hand-written crate is Clippy-clean with `-D warnings` on macOS, Linux and Windows;
the generated `hp2-script-aot*` crates are not linted. Workspace lint levels live in
`[workspace.lints]` in the root `Cargo.toml`. Every CI job runs the workspace Clippy gate;
locally, `cargo xtask lint` runs it (plus the `renderer-wgpu` and, on Linux, `freetype`
configurations) and `cargo xtask check <crate>` checks one crate. Keep it clean: fix new
findings, and do not suppress them with blanket `allow` attributes.

## OS conditionals

Operating-system differences live behind a few named seams, so a new platform touches
those and not every crate. An *OS conditional* is a `cfg`, `cfg!` or `cfg_attr` predicate
on `target_os`, `target_family`, `target_vendor`, `target_env`, `windows` or `unix`, or a
build script reading `CARGO_CFG_TARGET_{OS,FAMILY,VENDOR,ENV}`.

- **hp2-core:** only in its platform modules: `sys.rs` (OS-neutral capabilities and small
  services such as `sys::HAS_THREADS`, `sys::UNC_PATHS`, `sys::dll_extension`,
  `sys::close_file`), `build.rs` (cfg capabilities such as `hp2_small_stack`), `ansi.rs`,
  `ansi_windows.rs`, `unix_*.rs`, `windows_*.rs`, and the module declarations in `lib.rs`.
  `hp2_core::ansi::Tchar` keeps its per-target definition in `ansi.rs`.
- **hp2-engine:** only in `build.rs`, which names compile-time capabilities
  (`hp2_text_coretext`, `hp2_text_freetype`, `hp2_native_text`, `hp2_metal_view`,
  `hp2_browser_host`, `hp2_has_fork`), and `src/sys.rs` (runtime OS facts).
- **hp2-audio:** only in its OS output files (`output.rs`, `output_route.rs`,
  `linux_output.rs`, `mac_output_route.rs`); other modules ask `hp2_core::sys`.
- **Platform code** may test the OS anywhere: `hp2-platform`, `hp2-game`, `hp2-mobile`,
  `hp2-bootstrap-paths`, `xtask`, `hp2-import`'s `archive.rs`, `hp2-wgpu`'s `lib.rs`
  (surface and backend creation) and `frame.rs` (frame acquire and present), and
  `hp2-render`'s `coretext_sys.rs`.
- Every other hand-written crate and file tests no OS.

The use site reads a capability, not the OS: add or extend a named predicate, constant,
function or `build.rs` cfg in the crate's seam (or a service in `hp2-platform`, which Core
cannot depend on) and call it. A move is structural: the same calls in the same order with
the same values on every platform, the same set of OSes for an OS-only function, and no
change to ABI layouts, `repr`, field types or discriminants. `cfg(feature = ...)` alone is
out of scope. Test-only code (`tests/`, `#[cfg(test)]` modules, `*_tests.rs`) may pick OS
fixtures and is reported but not checked.

[`Build/os_cfg_allowlist.toml`](../Build/os_cfg_allowlist.toml) lists the seams and
platform code, and, temporarily, the legacy files that still test the OS with their current
counts. `cargo xtask os-cfg` (CI's Linux x64 job) fails when a conditional appears in an
unlisted file, when a legacy count rises, and when it falls (lower the recorded number in
the same change). `cargo xtask os-cfg --inventory` (`Build/os_cfg_inventory.py`) prints the
per-crate and per-file table with a heuristic category for each conditional.

## Internal calls

The engine is Rust on both sides of every internal call, but the port kept the C++ ABI
between modules: `#[repr(C)]` service/ops tables of `unsafe extern "C" fn` fields, the
`extern "C" fn`s assigned to them, and other C-ABI fn pointers (continuations, visitors,
leaf callbacks). Rust calling Rust does not need `extern "C"`. New code does not add it, and
existing uses move to these shapes, one table (or one tight group) per change:

- **A table that lets generic code be driven by a fake in tests** becomes a trait, following
  the existing `*Ops` traits (`LoadMapOps`, `ScreenActorsOps`, `SaveGameOps`): `&self`
  methods, `unsafe fn` when the caller must uphold pointer validity, `type Error` when the
  C status is a failure channel, a generic `run_with<O: XOps>` policy, the production owner
  as one implementation and the test fake as another. The fake asserts the same call
  sequence as before.
- **A table that is only indirection between modules of one crate** becomes direct calls.
- **A fn pointer that is only stored and called in Rust** becomes a Rust-ABI pointer:
  `unsafe fn(...)`, or `fn(...)` when the function body needs no `unsafe`.
- **Keep `extern "C"`** for: the UnrealScript VM native table (`GNatives`, dispatched by
  index: order and signature are a contract); callbacks handed to C libraries or the OS
  (`qsort`, `atexit`, signal handlers, PulseAudio, Core Foundation, `objc_msgSend` casts);
  exported symbols (`#[no_mangle]`, `#[export_name]`); and tables whose type the generated
  compiled-script crates or `hp2-abi`'s generated layouts name (changing them needs
  regeneration).

A conversion is structural and keeps behaviour identical: the same functions in the same
order with the same arguments; the same eager or lazy evaluation; the same status codes,
first-error retention and partial side effects. A `*mut c_void` context becomes `&self` or
`&mut self` only when no callback can reenter another through the same context; where one
can (reentrant RNG hooks, relocating arenas), keep the raw pointer and say so, and never
create aliasing `&mut`. Do not change `#[repr(C)]` structs that are part of saved, network
or package bytes or of `hp2-abi`; a table's own `#[repr]` attribute stays unless removing it
is argued separately.

One observable difference is inherent and must be checked per conversion: the workspace
unwinds on panic, and a panic cannot leave an `extern "C" fn`, so today it aborts the process
there. Through a Rust-ABI call it unwinds instead: into the Rust caller, running its drops,
until the next remaining `extern "C"` frame aborts or the nearest `catch_unwind` (the boot
host's guard in `hp2-game`, which reports the panic and exits with status 1) stops it.
Convert only callbacks whose bodies cannot panic on the paths they run (no indexing, `unwrap`
or `expect` that the original guards did not already make unreachable), or record why the
unwinding path is acceptable (for example, it drops no lock or guard whose state matters).

`cargo xtask extern-c` (CI's Linux x64 job) fails when a crate's count of Rust-to-Rust
`extern "C" fn` occurrences (families a, b and g of `Build/extern_c_inventory.py`) differs
from [`Build/extern_c_baseline.toml`](../Build/extern_c_baseline.toml): a new use fails, and a
conversion lowers the record in the same change. `cargo xtask extern-c --inventory` prints the
per-crate family table and, per table, its definition, fields, construction and call sites,
crate boundary, static/raw-pointer storage and generated-code references; `--list` adds every
occurrence with the reason for its family.
