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

mod boot_services;
mod fire_probe;
mod first_run;
mod gate_reporters;
mod reporters;
mod runtime_trace;
#[cfg(test)]
mod windows_dialogs;

mod entry;
#[cfg(target_os = "ios")]
mod ios_app;
mod main_loop_services;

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
/// Never returns: it ends in `native_window::exit_process`, which finishes the activity
/// and then exits (engine globals are not re-entrant, so the process is never reused).
#[cfg(target_os = "android")]
pub fn android_main(app: AndroidApp) -> ! {
    // Android points stdout and stderr at /dev/null: diagnostics, import guidance and
    // panics go to logcat (tag `hp2`) instead.
    hp2_platform::android_log::redirect_stdio_to_logcat();
    if let Some(internal) = app.internal_data_path() {
        // The system's temporary directory (`/data/local/tmp`) is not writable by apps.
        let tmp = internal.join("tmp");
        if std::fs::create_dir_all(&tmp).is_ok() {
            // SAFETY: `android_main` runs before the game starts any thread that reads
            // the environment (the logcat forwarders do not).
            unsafe { std::env::set_var("TMPDIR", &tmp) };
        }
        // The activity starts in `/`; relative outputs (the crash reporter's
        // `crash-report.json`) need a writable working directory.
        if let Err(error) = std::env::set_current_dir(&internal) {
            eprintln!("hp2: could not enter {}: {error}", internal.display());
        }
        hp2_bootstrap_paths::bootstrap_paths::set_android_storage(internal, app.external_data_path());
    } else {
        eprintln!("hp2: the activity reported no internal data directory");
    }
    hp2_platform::native_window::set_android_app(app);
    entry::run()
}
