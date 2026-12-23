//! Native monitor bounds for resolution selection.

use std::ffi::c_void;

/// Whether the bounds exclude desktop panels or cover the full output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundsSource { WorkArea, Output }

/// Returns logical monitor bounds and their source. Like SDL's
/// GetDisplayUsableBounds, fall back to the actual output bounds if the
/// window system cannot report a usable work area.
pub fn window_bounds(handle: *mut c_void) -> Result<((i32, i32), BoundsSource), String> {
    let window = crate::native_window::window(handle).ok_or("window is unavailable")?;
    if let Ok(size) = platform_usable_size(&window) {
        return Ok((size, BoundsSource::WorkArea));
    }
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    let size = monitor.size();
    let scale = monitor.scale_factor();
    if !scale.is_finite() || scale <= 0.0 {
        return Err("monitor scale factor is invalid".into());
    }
    let width = (f64::from(size.width) / scale).floor().min(i32::MAX as f64) as i32;
    let height = (f64::from(size.height) / scale).floor().min(i32::MAX as f64) as i32;
    if width <= 0 || height <= 0 { return Err("monitor output bounds are invalid".into()); }
    Ok(((width, height), BoundsSource::Output))
}

/// Enumerate physical output modes of the monitor containing a live window.
pub fn physical_modes(handle: *mut c_void) -> Result<(i32, Vec<(i32, i32, i32, i32)>), String> {
    let window = crate::native_window::window(handle).ok_or("window is unavailable")?;
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    #[cfg(target_os = "macos")]
    let index = online_display_index(&monitor)?;
    #[cfg(not(target_os = "macos"))]
    let index = window.available_monitors().position(|candidate| candidate == monitor)
        .ok_or("window monitor is not enumerated")?;
    let modes = monitor.video_modes().map(|mode| {
        let size = mode.size();
        (size.width as i32, size.height as i32, i32::from(mode.bit_depth()),
         (mode.refresh_rate_millihertz() / 1000) as i32)
    }).collect();
    Ok((index as i32, modes))
}

// Winit enumerates active displays on macOS. A sleeping display remains online
// and can still own a window, so active-only enumeration loses its real index.
#[cfg(target_os = "macos")]
fn online_display_index(monitor: &winit::monitor::MonitorHandle) -> Result<usize, String> {
    use winit::platform::macos::MonitorHandleExtMacOS;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    }
    let mut count = 0;
    // SAFETY: count is writable; a zero-capacity query permits a null list.
    let status = unsafe { CGGetOnlineDisplayList(0, std::ptr::null_mut(), &mut count) };
    if status != 0 { return Err(format!("online display count failed: {status}")); }
    let mut displays = vec![0; count as usize];
    // SAFETY: the vector holds exactly the requested number of display IDs.
    let status = unsafe { CGGetOnlineDisplayList(count, displays.as_mut_ptr(), &mut count) };
    if status != 0 { return Err(format!("online display enumeration failed: {status}")); }
    displays.truncate(count as usize);
    displays.iter().position(|&id| id == monitor.native_id())
        .ok_or_else(|| "window monitor is not online".into())
}

/// Returns the bit depth advertised for the current physical monitor mode.
pub fn current_depth(handle: *mut c_void) -> Result<i32, String> {
    let window = crate::native_window::window(handle).ok_or("window is unavailable")?;
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    let size = monitor.size();
    let refresh = monitor.refresh_rate_millihertz();
    let depth = monitor.video_modes()
        .filter(|mode| mode.size() == size)
        .min_by_key(|mode| refresh.map_or(0, |rate| mode.refresh_rate_millihertz().abs_diff(rate)))
        .map(|mode| i32::from(mode.bit_depth()));
    depth.ok_or_else(|| "current physical display mode is unavailable".into())
}

#[cfg(target_os = "macos")]
fn platform_usable_size(window: &winit::window::Window) -> Result<(i32, i32), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[repr(C)]
    struct Point { x: f64, y: f64 }
    #[repr(C)]
    struct Size { width: f64, height: f64 }
    #[repr(C)]
    struct Rect { origin: Point, size: Size }
    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const libc::c_char) -> *const c_void;
        #[link_name = "objc_msgSend"]
        fn send_object(object: *mut c_void, selector: *const c_void) -> *mut c_void;
        #[link_name = "objc_msgSend"]
        fn send_rect(object: *mut c_void, selector: *const c_void) -> Rect;
    }
    let RawWindowHandle::AppKit(handle) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
        return Err("window does not have an AppKit view".into());
    };
    // SAFETY: These AppKit selectors have the declared signatures; winit owns
    // the live view, and all window operations run on the main thread.
    let rect = unsafe {
        let ns_window = send_object(handle.ns_view.as_ptr(), sel_registerName(c"window".as_ptr()));
        if ns_window.is_null() { return Err("AppKit window is unavailable".into()); }
        let screen = send_object(ns_window, sel_registerName(c"screen".as_ptr()));
        if screen.is_null() { return Err("AppKit screen is unavailable".into()); }
        send_rect(screen, sel_registerName(c"visibleFrame".as_ptr()))
    };
    if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
        return Err("AppKit returned an invalid usable screen area".into());
    }
    Ok((rect.size.width.floor().min(i32::MAX as f64) as i32,
        rect.size.height.floor().min(i32::MAX as f64) as i32))
}

#[cfg(target_os = "linux")]
fn platform_usable_size(window: &winit::window::Window) -> Result<(i32, i32), String> {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    use std::ffi::{c_int, c_long, c_ulong};
    #[link(name = "X11")]
    unsafe extern "C" {
        fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
        fn XInternAtom(display: *mut c_void, name: *const libc::c_char, only_if_exists: c_int) -> c_ulong;
        fn XGetWindowProperty(display: *mut c_void, window: c_ulong, property: c_ulong,
            offset: c_long, length: c_long, delete: c_int, requested_type: c_ulong,
            actual_type: *mut c_ulong, actual_format: *mut c_int, count: *mut c_ulong,
            bytes_after: *mut c_ulong, data: *mut *mut u8) -> c_int;
        fn XFree(data: *mut c_void) -> c_int;
    }
    let RawDisplayHandle::Xlib(display) = window.display_handle().map_err(|e| e.to_string())?.as_raw() else {
        return Err("the window system does not expose usable desktop bounds".into());
    };
    let display = display.display.ok_or("X11 display is unavailable")?.as_ptr();
    // Xlib returns 32-bit properties in unsigned-long slots on 64-bit hosts.
    fn property(display: *mut c_void, root: c_ulong, name: &std::ffi::CStr) -> Result<Vec<c_ulong>, String> {
        // SAFETY: display and root are the live winit X11 connection and root;
        // returned property storage is released exactly once with XFree.
        unsafe {
            let atom = XInternAtom(display, name.as_ptr(), 1);
            if atom == 0 { return Err(format!("X11 property {} is unavailable", name.to_string_lossy())); }
            let (mut kind, mut format, mut count, mut remaining, mut data) = (0, 0, 0, 0, std::ptr::null_mut());
            let status = XGetWindowProperty(display, root, atom, 0, 4096, 0, 0,
                &mut kind, &mut format, &mut count, &mut remaining, &mut data);
            if status != 0 || data.is_null() { return Err("X11 desktop property is unavailable".into()); }
            let result = if format == 32 && remaining == 0 {
                Ok(std::slice::from_raw_parts(data.cast::<c_ulong>(), count as usize).to_vec())
            } else { Err("X11 desktop property has invalid format".into()) };
            XFree(data.cast());
            result
        }
    }
    // SAFETY: winit retains the live X11 display throughout this call.
    let root = unsafe { XDefaultRootWindow(display) };
    let desktop = property(display, root, c"_NET_CURRENT_DESKTOP")?;
    let areas = property(display, root, c"_NET_WORKAREA")?;
    let index = usize::try_from(*desktop.first().ok_or("X11 current desktop is empty")?)
        .map_err(|_| "invalid X11 desktop index")?.checked_mul(4).ok_or("invalid X11 desktop index")?;
    let area = areas.get(index..index + 4).ok_or("X11 work area is missing")?;
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    let position = monitor.position();
    let size = monitor.size();
    let left = (area[0] as i32 as i64).max(i64::from(position.x));
    let top = (area[1] as i32 as i64).max(i64::from(position.y));
    let right = (area[0] as i32 as i64 + area[2] as i64).min(i64::from(position.x) + i64::from(size.width));
    let bottom = (area[1] as i32 as i64 + area[3] as i64).min(i64::from(position.y) + i64::from(size.height));
    if right <= left || bottom <= top { return Err("X11 work area does not overlap the monitor".into()); }
    let scale = window.scale_factor();
    Ok((((right - left) as f64 / scale).floor().min(i32::MAX as f64) as i32,
        ((bottom - top) as f64 / scale).floor().min(i32::MAX as f64) as i32))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform_usable_size(_: &winit::window::Window) -> Result<(i32, i32), String> {
    Err("usable desktop bounds are unsupported on this platform".into())
}
