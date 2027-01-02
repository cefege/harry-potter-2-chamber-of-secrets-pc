//! System cursor identities and application to native windows.

#[repr(C)]
pub struct NativeCursor {
    _private: [u8; 0],
}

#[cfg(feature = "native-window")]
pub fn create_system_cursor(slot: i32) -> *mut NativeCursor {
    use winit::window::CursorIcon;
    let icon = match slot {
        0 => CursorIcon::Default,
        1 => CursorIcon::Move,
        2 => CursorIcon::NeswResize,
        3 => CursorIcon::NsResize,
        4 => CursorIcon::NwseResize,
        5 => CursorIcon::EwResize,
        6 => CursorIcon::Wait,
        _ => return std::ptr::null_mut(),
    };
    Box::into_raw(Box::new(icon)).cast()
}

/// Frees a cursor returned by `create_system_cursor`.
///
/// # Safety
/// `cursor` must be null or a pointer returned by `create_system_cursor` that has not been
/// freed; it must not be used afterwards.
#[cfg(feature = "native-window")]
pub unsafe fn free_cursor(cursor: *mut NativeCursor) {
    if !cursor.is_null() {
        // SAFETY: the caller passes a cursor returned by create_system_cursor once.
        drop(unsafe { Box::from_raw(cursor.cast::<winit::window::CursorIcon>()) });
    }
}

/// Applies a system cursor to every registered window.
///
/// # Safety
/// `cursor` must be null or a live pointer returned by `create_system_cursor`.
#[cfg(feature = "native-window")]
pub unsafe fn set_cursor(cursor: *mut NativeCursor) {
    if cursor.is_null() {
        return;
    }
    // SAFETY: the caller supplies a live cursor returned by create_system_cursor.
    let icon = unsafe { *cursor.cast::<winit::window::CursorIcon>() };
    for window in crate::native_window::windows() {
        window.set_cursor(icon);
    }
}
