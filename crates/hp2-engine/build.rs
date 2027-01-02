//! OS seam for `#[cfg]`: turns the target and features into named capabilities.
//!
//! hp2-engine code does not test the operating system (Docs/RUST_STYLE.md, "OS
//! conditionals"). Where a capability decides which code is compiled, this script names
//! it, and the code tests the name; runtime values live in `src/sys.rs`.
//!
//! - `hp2_text_coretext`: the CoreText text provider (`text-coretext` on macOS).
//! - `hp2_text_freetype`: the FreeType text provider (`text-freetype` without CoreText).
//! - `hp2_native_text`: either text provider.
//! - `hp2_metal_view`: the window exposes a Metal view (`native-window` on macOS).
//! - `hp2_browser_host`: the browser host owns the canvas, input and pointer lock
//!   (Emscripten).
//! - `hp2_has_fork`: `fork` exists, so the forked background save is compiled (Unix).

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    for name in [
        "hp2_text_coretext",
        "hp2_text_freetype",
        "hp2_native_text",
        "hp2_metal_view",
        "hp2_browser_host",
        "hp2_has_fork",
    ] {
        println!("cargo::rustc-check-cfg=cfg({name})");
    }

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_family = std::env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    let feature = |name: &str| std::env::var_os(format!("CARGO_FEATURE_{name}")).is_some();
    let macos = target_os == "macos";
    let unix = target_family.split(',').any(|family| family == "unix");

    let coretext = feature("TEXT_CORETEXT") && macos;
    let freetype = feature("TEXT_FREETYPE");
    let capabilities = [
        ("hp2_text_coretext", coretext),
        ("hp2_text_freetype", freetype && !coretext),
        ("hp2_native_text", coretext || freetype),
        ("hp2_metal_view", feature("NATIVE_WINDOW") && macos),
        ("hp2_browser_host", target_os == "emscripten"),
        ("hp2_has_fork", unix),
    ];
    for (name, enabled) in capabilities {
        if enabled {
            println!("cargo::rustc-cfg={name}");
        }
    }
}
