//! The game as a library for the phone shells in `crates/hp2-mobile`, which need a
//! `cdylib` (Android `android_main`) or `staticlib` (iOS) rather than an executable.
//!
//! It compiles the same module tree as the `hp2_game_rust` executable (`main.rs`),
//! and only for iOS and Android: on every other target this library is empty, so the
//! desktop executable, its unit tests (CTest selects them with `--bin`) and the
//! CMake/Corrosion products are unchanged.
#![cfg(any(target_os = "ios", target_os = "android"))]

#[cfg(not(any(feature = "compiled-scripts", feature = "script-interpreter")))]
compile_error!("Enable either compiled-scripts or script-interpreter to build the game");

mod first_run;
mod boot_services;
mod fire_probe;
mod gate_reporters;
mod reporters;
mod runtime_trace;
#[cfg(test)]
mod windows_dialogs;

mod main_loop_services;
mod entry;
#[cfg(target_os = "ios")]
mod ios_app;

/// The iOS process: boots on the first `resumed` and steps the main loop from
/// winit's `run_app`. Never returns.
#[cfg(target_os = "ios")]
pub fn ios_main() -> ! {
    ios_app::run()
}

#[cfg(target_os = "android")]
pub use hp2_platform::native_window::AndroidApp;

/// The Android process: the desktop process with the event loop built for `app`
/// (winit keeps `pump_events` on Android, so the blocking main loop runs unchanged).
/// Never returns: like the desktop `main`, it ends in `std::process::exit`.
// MOBILE: exiting the process from `android_main` skips NativeActivity's own finish;
// a shipping build should call `app`'s finish/`ANativeActivity_finish` first.
#[cfg(target_os = "android")]
pub fn android_main(app: AndroidApp) -> ! {
    hp2_platform::native_window::set_android_app(app);
    entry::run()
}
