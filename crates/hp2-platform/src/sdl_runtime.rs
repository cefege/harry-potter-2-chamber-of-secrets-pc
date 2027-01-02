//! Native window runtime preferences and error reporting.

use std::sync::atomic::{AtomicBool, Ordering};

static NATIVE_SPACES: AtomicBool = AtomicBool::new(false);

pub fn request_native_spaces(enabled: bool) {
    NATIVE_SPACES.store(enabled, Ordering::Relaxed);
}
pub fn native_spaces_requested() -> bool {
    NATIVE_SPACES.load(Ordering::Relaxed)
}

#[cfg(feature = "native-window")]
pub fn last_error() -> *const std::ffi::c_char {
    crate::native_window::last_error()
}
