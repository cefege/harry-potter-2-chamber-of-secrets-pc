//! iOS and Android branches of the native window layer (`native-window`).
//!
//! Compile-only milestone: each submodule gives a phone target the same API as the
//! desktop code it stands in for, returning the existing "unavailable" results (as
//! the browser build does by not having them at all). Desktop files only choose
//! between their own code and these modules at the `use`/`fn` boundary.
//! Items marked `// MOBILE:` are stubs; their comments say what a real port needs.
//! `ios_event_loop.rs` in this directory is a child of `native_window` (it needs that
//! module's private loop state) and is declared there, not here.

pub(crate) mod input;
pub(crate) mod message_box;
