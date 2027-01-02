//! Native monitor bounds for resolution selection.

use std::ffi::c_void;

/// Whether the bounds exclude desktop panels or cover the full output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundsSource {
    WorkArea,
    Output,
}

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
    if width <= 0 || height <= 0 {
        return Err("monitor output bounds are invalid".into());
    }
    Ok(((width, height), BoundsSource::Output))
}

/// One physical output mode: `(width, height, bit depth, refresh rate in Hz)`.
pub type PhysicalMode = (i32, i32, i32, i32);

/// Enumerate physical output modes of the monitor containing a live window.
/// Returns the monitor's display index and its modes.
pub fn physical_modes(handle: *mut c_void) -> Result<(i32, Vec<PhysicalMode>), String> {
    let window = crate::native_window::window(handle).ok_or("window is unavailable")?;
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    #[cfg(target_os = "macos")]
    let index = online_display_index(&monitor)?;
    #[cfg(not(target_os = "macos"))]
    let index = window
        .available_monitors()
        .position(|candidate| candidate == monitor)
        .ok_or("window monitor is not enumerated")?;
    let modes = monitor
        .video_modes()
        .map(|mode| {
            let size = mode.size();
            (
                size.width as i32,
                size.height as i32,
                i32::from(mode.bit_depth()),
                (mode.refresh_rate_millihertz() / 1000) as i32,
            )
        })
        .collect();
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
    if status != 0 {
        return Err(format!("online display count failed: {status}"));
    }
    let mut displays = vec![0; count as usize];
    // SAFETY: the vector holds exactly the requested number of display IDs.
    let status = unsafe { CGGetOnlineDisplayList(count, displays.as_mut_ptr(), &mut count) };
    if status != 0 {
        return Err(format!("online display enumeration failed: {status}"));
    }
    displays.truncate(count as usize);
    displays
        .iter()
        .position(|&id| id == monitor.native_id())
        .ok_or_else(|| "window monitor is not online".into())
}

/// Returns the bit depth advertised for the current physical monitor mode.
pub fn current_depth(handle: *mut c_void) -> Result<i32, String> {
    let window = crate::native_window::window(handle).ok_or("window is unavailable")?;
    // Windows reports the live mode directly. Adapters such as the Basic Display Adapter list
    // 8, 16 and 32 bpp modes at the same size and rate, which the match below cannot tell apart.
    #[cfg(windows)]
    if let Ok(depth) = win32::current_depth(&window) {
        return Ok(depth);
    }
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    let size = monitor.size();
    let refresh = monitor.refresh_rate_millihertz();
    let depth = monitor
        .video_modes()
        .filter(|mode| mode.size() == size)
        .min_by_key(|mode| refresh.map_or(0, |rate| mode.refresh_rate_millihertz().abs_diff(rate)))
        .map(|mode| i32::from(mode.bit_depth()));
    depth.ok_or_else(|| "current physical display mode is unavailable".into())
}

#[cfg(target_os = "macos")]
fn platform_usable_size(window: &winit::window::Window) -> Result<(i32, i32), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    use crate::objc_runtime::{msg_send_fn, sel_registerName};
    let RawWindowHandle::AppKit(handle) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
        return Err("window does not have an AppKit view".into());
    };
    // SAFETY: These AppKit selectors have the declared signatures; winit owns
    // the live view, and all window operations run on the main thread.
    let rect = unsafe {
        let send_object: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void = msg_send_fn();
        let send_rect: unsafe extern "C" fn(*mut c_void, *const c_void) -> Rect = msg_send_fn();
        let ns_window = send_object(handle.ns_view.as_ptr(), sel_registerName(c"window".as_ptr()));
        if ns_window.is_null() {
            return Err("AppKit window is unavailable".into());
        }
        let screen = send_object(ns_window, sel_registerName(c"screen".as_ptr()));
        if screen.is_null() {
            return Err("AppKit screen is unavailable".into());
        }
        send_rect(screen, sel_registerName(c"visibleFrame".as_ptr()))
    };
    if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
        return Err("AppKit returned an invalid usable screen area".into());
    }
    Ok((
        rect.size.width.floor().min(i32::MAX as f64) as i32,
        rect.size.height.floor().min(i32::MAX as f64) as i32,
    ))
}

#[cfg(target_os = "linux")]
fn platform_usable_size(window: &winit::window::Window) -> Result<(i32, i32), String> {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    use std::ffi::{c_int, c_long, c_ulong};
    #[link(name = "X11")]
    unsafe extern "C" {
        fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
        fn XInternAtom(display: *mut c_void, name: *const libc::c_char, only_if_exists: c_int) -> c_ulong;
        fn XGetWindowProperty(
            display: *mut c_void,
            window: c_ulong,
            property: c_ulong,
            offset: c_long,
            length: c_long,
            delete: c_int,
            requested_type: c_ulong,
            actual_type: *mut c_ulong,
            actual_format: *mut c_int,
            count: *mut c_ulong,
            bytes_after: *mut c_ulong,
            data: *mut *mut u8,
        ) -> c_int;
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
            if atom == 0 {
                return Err(format!("X11 property {} is unavailable", name.to_string_lossy()));
            }
            let (mut kind, mut format, mut count, mut remaining, mut data) =
                (0, 0, 0, 0, std::ptr::null_mut());
            let status = XGetWindowProperty(
                display,
                root,
                atom,
                0,
                4096,
                0,
                0,
                &mut kind,
                &mut format,
                &mut count,
                &mut remaining,
                &mut data,
            );
            if status != 0 || data.is_null() {
                return Err("X11 desktop property is unavailable".into());
            }
            let result = if format == 32 && remaining == 0 {
                Ok(std::slice::from_raw_parts(data.cast::<c_ulong>(), count as usize).to_vec())
            } else {
                Err("X11 desktop property has invalid format".into())
            };
            XFree(data.cast());
            result
        }
    }
    // SAFETY: winit retains the live X11 display throughout this call.
    let root = unsafe { XDefaultRootWindow(display) };
    let desktop = property(display, root, c"_NET_CURRENT_DESKTOP")?;
    let areas = property(display, root, c"_NET_WORKAREA")?;
    let index = usize::try_from(*desktop.first().ok_or("X11 current desktop is empty")?)
        .map_err(|_| "invalid X11 desktop index")?
        .checked_mul(4)
        .ok_or("invalid X11 desktop index")?;
    let area = areas.get(index..index + 4).ok_or("X11 work area is missing")?;
    let monitor = window.current_monitor().ok_or("window monitor is unavailable")?;
    let position = monitor.position();
    let size = monitor.size();
    let left = (area[0] as i32 as i64).max(i64::from(position.x));
    let top = (area[1] as i32 as i64).max(i64::from(position.y));
    let right = (area[0] as i32 as i64 + area[2] as i64).min(i64::from(position.x) + i64::from(size.width));
    let bottom = (area[1] as i32 as i64 + area[3] as i64).min(i64::from(position.y) + i64::from(size.height));
    if right <= left || bottom <= top {
        return Err("X11 work area does not overlap the monitor".into());
    }
    let scale = window.scale_factor();
    Ok((
        ((right - left) as f64 / scale).floor().min(i32::MAX as f64) as i32,
        ((bottom - top) as f64 / scale).floor().min(i32::MAX as f64) as i32,
    ))
}

#[cfg(windows)]
fn platform_usable_size(window: &winit::window::Window) -> Result<(i32, i32), String> {
    win32::usable_size(window)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn platform_usable_size(_: &winit::window::Window) -> Result<(i32, i32), String> {
    Err("usable desktop bounds are unsupported on this platform".into())
}

/// Logical size of a physical-pixel rectangle (left, top, right, bottom) at `scale`.
#[cfg(any(windows, test))]
fn logical_size((left, top, right, bottom): (i32, i32, i32, i32), scale: f64) -> Result<(i32, i32), String> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err("window scale factor is invalid".into());
    }
    let width = i64::from(right) - i64::from(left);
    let height = i64::from(bottom) - i64::from(top);
    if width <= 0 || height <= 0 {
        return Err("the monitor work area is empty".into());
    }
    Ok((
        (width as f64 / scale).floor().min(i32::MAX as f64) as i32,
        (height as f64 / scale).floor().min(i32::MAX as f64) as i32,
    ))
}

/// The window's monitor through user32: its work area (the desktop without the taskbar and
/// docked toolbars) and its live display mode.
#[cfg(windows)]
mod win32 {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
    };
    use windows::core::PCWSTR;

    /// The monitor's name and rectangles. Its work area is in physical pixels: the process is
    /// per-monitor DPI aware (winit and the executable manifest).
    fn monitor_info(window: &winit::window::Window) -> Result<MONITORINFOEXW, String> {
        let RawWindowHandle::Win32(handle) = window.window_handle().map_err(|e| e.to_string())?.as_raw()
        else {
            return Err("window does not have a Win32 handle".into());
        };
        let hwnd = HWND(handle.hwnd.get() as *mut std::ffi::c_void);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `hwnd` is winit's live window; `info` is a MONITORINFOEXW whose cbSize says so.
        let found = unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>())
        };
        if found.as_bool() { Ok(info) } else { Err("the window's monitor is unavailable".into()) }
    }

    pub(super) fn usable_size(window: &winit::window::Window) -> Result<(i32, i32), String> {
        let work = monitor_info(window)?.monitorInfo.rcWork;
        super::logical_size((work.left, work.top, work.right, work.bottom), window.scale_factor())
    }

    pub(super) fn current_depth(window: &winit::window::Window) -> Result<i32, String> {
        let info = monitor_info(window)?;
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `szDevice` is the NUL-terminated device name GetMonitorInfoW wrote; `mode`
        // is a DEVMODEW whose dmSize says so.
        let found =
            unsafe { EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) };
        match i32::try_from(mode.dmBitsPerPel) {
            Ok(depth) if found.as_bool() && depth > 0 => Ok(depth),
            _ => Err("the current display mode is unavailable".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::logical_size;

    #[test]
    fn work_areas_are_reported_in_logical_pixels() {
        // 1920x1080 at 150% with a 72-pixel taskbar along the bottom.
        assert_eq!(logical_size((0, 0, 1920, 1008), 1.5), Ok((1280, 672)));
        // A second monitor left of the primary one has negative coordinates.
        assert_eq!(logical_size((-2560, 0, 0, 1400), 1.0), Ok((2560, 1400)));
        assert!(logical_size((0, 0, 0, 1080), 1.0).is_err());
        assert!(logical_size((0, 0, 800, 600), 0.0).is_err());
    }
}
