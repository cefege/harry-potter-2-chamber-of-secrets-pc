//! Native window title and decoration operations.

/// Shows or hides the window decorations.
///
/// # Safety
/// No memory-safety precondition: `handle` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn update_window_frame(handle: *mut crate::window_lifecycle::NativeWindow, borderless: bool) {
    if let Some(window) = crate::native_window::window(handle.cast()) {
        window.set_decorations(!borderless);
        crate::native_window::update_flags(handle.cast(), 0x10, if borderless { 0x10 } else { 0 });
    }
}

/// Sets the window title, stopping at the first NUL.
///
/// # Safety
/// No memory-safety precondition: `handle` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn set_title_bar(handle: *mut crate::window_lifecycle::NativeWindow, title: &str) {
    if let Some(window) = crate::native_window::window(handle.cast()) {
        window.set_title(title.split('\0').next().unwrap_or(""));
    }
}
