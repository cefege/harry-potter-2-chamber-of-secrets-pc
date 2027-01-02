//! Window lifecycle operations over the main-thread native window registry.

#[cfg(feature = "native-window")]
use crate::native_window;
#[cfg(feature = "native-window")]
use winit::dpi::{LogicalSize, PhysicalPosition};

/// Opaque identity stored in the native viewport; it is never dereferenced.
#[repr(C)]
pub struct NativeWindow {
    _private: [u8; 0],
}

pub const fn clamp_display(display: i32, count: i32) -> i32 {
    let last = if count < 1 { 0 } else { count - 1 };
    if display < 0 {
        0
    } else if display > last {
        last
    } else {
        display
    }
}

#[cfg(feature = "native-window")]
pub fn display_count() -> i32 {
    native_window::monitors().len().max(1) as i32
}

#[cfg(feature = "native-window")]
fn create(title: &str, width: i32, height: i32, flags: u32, display: i32) -> *mut NativeWindow {
    if width <= 0 || height <= 0 {
        native_window::set_error("window dimensions must be positive");
        return std::ptr::null_mut();
    }
    if let Err(error) = native_window::initialize() {
        native_window::set_error(&error);
        return std::ptr::null_mut();
    }
    let mut attrs = winit::window::Window::default_attributes()
        .with_title(title)
        .with_inner_size(LogicalSize::new(width as u32, height as u32))
        .with_visible(flags & 0x8 == 0 && !crate::background_mode())
        .with_resizable(flags & 0x20 != 0)
        .with_decorations(flags & 0x10 == 0)
        .with_active(!crate::background_mode());
    let monitors = native_window::monitors();
    if let Some(monitor) = monitors.get(clamp_display(display, monitors.len() as i32) as usize) {
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let position = monitor.position();
        attrs = attrs.with_position(PhysicalPosition::new(
            position.x + (size.width as i32 - (width as f64 * scale) as i32) / 2,
            position.y + (size.height as i32 - (height as f64 * scale) as i32) / 2,
        ));
    }
    let flags = if crate::background_mode() { flags | 0x8 } else { flags };
    match native_window::create(attrs, flags) {
        Ok(window) => window.cast(),
        Err(error) => {
            native_window::set_error(&error);
            std::ptr::null_mut()
        }
    }
}

#[cfg(feature = "native-window")]
pub fn create_window(width: i32, height: i32, flags: u32) -> *mut NativeWindow {
    create_window_on_display(width, height, flags, 0)
}
#[cfg(feature = "native-window")]
pub fn create_window_on_display(width: i32, height: i32, flags: u32, display: i32) -> *mut NativeWindow {
    create("Harry Potter 2", width, height, flags, display)
}
#[cfg(feature = "native-window")]
pub fn create_launcher_window(title: &std::ffi::CStr, width: i32, height: i32) -> *mut NativeWindow {
    create(&title.to_string_lossy(), width, height, 0x20, 0)
}

/// Centers a registered window on the given display.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced,
/// so an unknown handle is ignored. The function stays `unsafe` for compatibility with its
/// raw-handle callers; call it on the thread that owns the window registry.
#[cfg(feature = "native-window")]
pub unsafe fn center_window_on_display(window: *mut NativeWindow, display: i32) {
    let Some(window) = native_window::window(window.cast()) else { return };
    let monitors = native_window::monitors();
    if let Some(monitor) = monitors.get(clamp_display(display, monitors.len() as i32) as usize) {
        let position = monitor.position();
        let size = monitor.size();
        let outer = window.outer_size();
        window.set_outer_position(PhysicalPosition::new(
            position.x + (size.width as i32 - outer.width as i32) / 2,
            position.y + (size.height as i32 - outer.height as i32) / 2,
        ));
    }
}

/// Removes a window from the registry and closes it.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers; `window` must
/// not be used again afterwards.
#[cfg(feature = "native-window")]
pub unsafe fn destroy_window(window: *mut NativeWindow) {
    native_window::remove(window.cast());
}
/// Request a logical client size. `None` means the window system will report
/// the applied size asynchronously in a resize event.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced,
/// so an unknown handle returns an error. The function stays `unsafe` for compatibility with
/// its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn request_window_size(
    window: *mut NativeWindow,
    width: i32,
    height: i32,
) -> Result<Option<(i32, i32)>, &'static str> {
    if width <= 0 || height <= 0 {
        return Err("invalid window size");
    }
    let window = native_window::window(window.cast()).ok_or("window unavailable")?;
    Ok(window.request_inner_size(LogicalSize::new(width as u32, height as u32)).map(|size| {
        let logical: LogicalSize<f64> = size.to_logical(window.scale_factor());
        (logical.width.round() as i32, logical.height.round() as i32)
    }))
}
/// Requests a logical client size, ignoring invalid sizes and unknown windows.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn set_window_size(window: *mut NativeWindow, width: i32, height: i32) {
    if width > 0
        && height > 0
        && let Some(window) = native_window::window(window.cast())
    {
        let _ = window.request_inner_size(LogicalSize::new(width as u32, height as u32));
    }
}
/// Switches between windowed and borderless fullscreen.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn set_window_fullscreen(window: *mut NativeWindow, fullscreen: bool) {
    let mode = if fullscreen {
        crate::live_display_mode::DisplayMode::BorderlessFullscreen
    } else {
        crate::live_display_mode::DisplayMode::Windowed
    };
    let _ = unsafe { crate::live_display_mode::set_mode(window, mode) };
}
/// Enters borderless fullscreen.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn start_fullscreen(window: *mut NativeWindow) {
    unsafe { set_window_fullscreen(window, true) };
}
/// Returns the logical client size, or `(0, 0)` for an unknown window.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn get_window_size(window: *mut NativeWindow) -> (i32, i32) {
    native_window::window(window.cast()).map_or((0, 0), |window| {
        let size: LogicalSize<f64> = window.inner_size().to_logical(window.scale_factor());
        (size.width.round() as i32, size.height.round() as i32)
    })
}
/// Drawable resolution honoring the viewport's legacy high-DPI flag.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn get_window_drawable_size(window: *mut NativeWindow) -> (i32, i32) {
    if native_window::stored_flags(window.cast()) & 0x2000 == 0 {
        return unsafe { get_window_size(window) };
    }
    native_window::window(window.cast()).map_or((0, 0), |window| {
        let size = window.inner_size();
        (size.width.min(i32::MAX as u32) as i32, size.height.min(i32::MAX as u32) as i32)
    })
}

/// Returns the logical and physical client sizes.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn launcher_window_sizes(window: *mut NativeWindow) -> ((i32, i32), (i32, i32)) {
    let logical = unsafe { get_window_size(window) };
    let physical = native_window::window(window.cast()).map_or((0, 0), |window| {
        let size = window.inner_size();
        (size.width as i32, size.height as i32)
    });
    (logical, physical)
}
/// Returns the stored window flags refreshed with visibility, focus and fullscreen state.
///
/// # Safety
/// No memory-safety precondition: `handle` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn get_window_flags(handle: *mut NativeWindow) -> u32 {
    let Some(window) = native_window::window(handle.cast()) else { return 0 };
    let mut flags = native_window::stored_flags(handle.cast());
    let visible = window.is_visible().unwrap_or(flags & 0x8 == 0);
    flags &= !(0x4 | 0x8 | 0x40 | 0x200 | 0x1001);
    if visible {
        flags |= 0x4;
    } else {
        flags |= 0x8;
    }
    if window.is_minimized().unwrap_or(false) {
        flags |= 0x40;
    }
    if window.has_focus() {
        flags |= 0x200;
    }
    match window.fullscreen() {
        Some(winit::window::Fullscreen::Borderless(_)) => flags |= 0x1001,
        Some(winit::window::Fullscreen::Exclusive(_)) => flags |= 1,
        None => {}
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowExtMacOS;
        if window.simple_fullscreen() {
            flags |= 0x1001;
        }
    }
    flags
}
/// Returns the window flags; see `get_window_flags`.
///
/// # Safety
/// No memory-safety precondition: `window` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn launcher_window_flags(window: *mut NativeWindow) -> u32 {
    unsafe { get_window_flags(window) }
}

/// Returns the window's outer position.
///
/// # Safety
/// No memory-safety precondition: `handle` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn get_window_position(handle: *mut NativeWindow) -> Result<(i32, i32), String> {
    let window = native_window::window(handle.cast()).ok_or("native window unavailable")?;
    let position = window.outer_position().map_err(|error| error.to_string())?;
    Ok((position.x, position.y))
}

/// Moves the window's outer position.
///
/// # Safety
/// No memory-safety precondition: `handle` is only a registry key and is never dereferenced.
/// The function stays `unsafe` for compatibility with its raw-handle callers.
#[cfg(feature = "native-window")]
pub unsafe fn set_window_position(handle: *mut NativeWindow, x: i32, y: i32) -> Result<(), String> {
    let window = native_window::window(handle.cast()).ok_or("native window unavailable")?;
    window.outer_position().map_err(|error| error.to_string())?;
    window.set_outer_position(PhysicalPosition::new(x, y));
    Ok(())
}
