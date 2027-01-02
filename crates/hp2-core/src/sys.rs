//! Core's operating-system seam (Docs/RUST_STYLE.md, "OS conditionals").
//!
//! Core code outside the platform modules (`ansi`, `ansi_windows`, `unix_*`,
//! `windows_files` and this one) does not test the target: it calls the OS-neutral
//! functions and reads the capability constants here. Crates above Core (`hp2-audio`,
//! `hp2-engine`, ...) use the same constants for the same questions. OS services with
//! their own owner (windows, input, dialogs, crash logs) belong in `hp2-platform`, which
//! Core does not depend on.

/// Whether the target can start OS threads. The browser (wasm) build has none, so work
/// that would run on a worker completes on the calling thread instead.
pub const HAS_THREADS: bool = !cfg!(target_family = "wasm");
