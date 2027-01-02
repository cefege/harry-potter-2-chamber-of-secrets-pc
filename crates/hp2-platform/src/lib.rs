//! Platform policy and native window, input, and device services for HP2.
//!
//! SDK objects remain owned by native code; checked callbacks preserve their
//! exception boundaries and are invoked without holding registry borrows.

#[cfg(target_os = "android")]
pub mod android_log;
pub mod client_policy;
pub mod clipboard;
#[cfg(all(unix, not(target_family = "wasm")))]
pub mod crash_reporter;
#[cfg(windows)]
#[path = "crash_reporter_windows.rs"]
pub mod crash_reporter;
pub mod cursor;
pub mod display_mode;
#[cfg(feature = "native-window")]
pub mod display_workarea;
#[cfg(windows)]
pub mod file_dialog;
pub mod game_controller;
pub mod input_event;
pub mod input_options;
pub mod input_pump;
pub mod joystick;
pub mod joystick_input;
pub mod keyboard_focus;
pub mod launcher_boot_video;
pub mod launcher_delay;
pub mod launcher_display_modes;
pub mod launcher_splash;
pub mod live_display_mode;
pub mod message_box;
#[cfg(all(feature = "native-window", any(target_os = "ios", target_os = "android")))]
mod mobile;
pub mod mouse_capture;
pub mod mouse_state;
#[cfg(all(feature = "native-window", target_os = "macos"))]
mod native_mouse_macos;
#[cfg(all(feature = "native-window", target_os = "linux"))]
mod native_mouse_wayland;
#[cfg(all(feature = "native-window", target_os = "linux"))]
mod native_mouse_x11;
#[path = "sdl_runtime.rs"]
pub mod native_runtime;
#[cfg(feature = "native-window")]
pub mod native_window;
#[cfg(target_os = "macos")]
mod objc_runtime;
pub mod reveal;
pub mod speech;
#[cfg(windows)]
pub mod task_dialog;
pub mod viewport;
pub mod viewport_policy;
pub mod window_chrome;
pub mod window_lifecycle;
#[cfg(windows)]
pub mod windows_console;

/// Whether the app may `fork` itself for a copy-on-write background save. iOS apps may not
/// (the sandbox denies `fork`) and forking an Android app process with live runtime threads is
/// unsafe, so both save synchronously like Windows and the browser.
pub const fn background_save_fork_allowed() -> bool {
    cfg!(all(unix, not(any(target_os = "ios", target_os = "android"))))
}

/// `HP2_BACKGROUND=1`: run without activating the app or touching the desktop.
/// Boot skips native video and splash initialization, and the viewport uses an
/// offscreen renderer without a native window or mouse capture.
pub fn background_mode() -> bool {
    std::env::var_os("HP2_BACKGROUND").is_some_and(|v| v == "1")
}
