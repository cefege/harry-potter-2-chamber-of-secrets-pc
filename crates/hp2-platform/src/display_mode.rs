//! Desktop display characteristics from the native monitor.

#[cfg(feature = "native-window")]
pub fn desktop_color_bits() -> Option<i32> {
    let monitors = crate::native_window::monitors();
    let monitor = monitors.first()?;
    let desktop = monitor.size();
    monitor
        .video_modes()
        .filter(|mode| mode.size() == desktop)
        .max_by_key(|mode| mode.refresh_rate_millihertz())
        .map(|mode| i32::from(mode.bit_depth()))
}
