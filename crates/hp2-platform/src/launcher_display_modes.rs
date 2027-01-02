//! Display modes from the monitor associated with the shared native event loop.

/// Initialize the shared event loop if needed. Its lifetime is process-wide.
#[cfg(feature = "native-window")]
pub fn ensure_video_initialized() -> bool {
    let was_initialized = crate::native_window::is_initialized();
    crate::native_window::initialize().is_ok() && !was_initialized
}

/// Number of modes on the first monitor, or a negative value when unavailable.
#[cfg(feature = "native-window")]
pub fn mode_count() -> i32 {
    crate::native_window::monitors()
        .first()
        .map_or(-1, |monitor| monitor.video_modes().count().min(i32::MAX as usize) as i32)
}

/// Dimensions of a mode on the first monitor.
#[cfg(feature = "native-window")]
pub fn mode_dimensions(index: i32) -> Option<(i32, i32)> {
    let index = usize::try_from(index).ok()?;
    let mode = crate::native_window::monitors().first()?.video_modes().nth(index)?;
    let size = mode.size();
    Some((i32::try_from(size.width).ok()?, i32::try_from(size.height).ok()?))
}
