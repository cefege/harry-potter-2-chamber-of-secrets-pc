//! OS seam for `#[cfg]`: turns the target into named capabilities.
//!
//! Core code does not test the operating system outside its platform modules
//! (Docs/RUST_STYLE.md, "OS conditionals"). Where a capability decides which code is
//! compiled, this script names it and the code tests the name; runtime values live in
//! `src/sys.rs`.
//!
//! - `hp2_small_stack`: the native stack is too small for the garbage collector's
//!   recursive marking (wasm), so deep marks are deferred to an explicit work list.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(hp2_small_stack)");
    let target_family = std::env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    if target_family.split(',').any(|family| family == "wasm") {
        println!("cargo::rustc-cfg=hp2_small_stack");
    }
}
