//! Player-facing sensitivity, gamepad inversion, and raw mouse preferences.
//!
//! Values are persisted in `[SDLDrv.SDLClient]` and published here by the
//! engine. Unit multipliers preserve the stock input scaling.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Smallest accepted sensitivity multiplier.
pub const MIN_SENSITIVITY: f32 = 0.1;
/// Largest accepted sensitivity multiplier.
pub const MAX_SENSITIVITY: f32 = 10.0;
/// Default of every multiplier: the original behaviour.
pub const DEFAULT_SENSITIVITY: f32 = 1.0;

static MOUSE_SENSITIVITY_X: AtomicU32 = AtomicU32::new(DEFAULT_SENSITIVITY.to_bits());
static MOUSE_SENSITIVITY_Y: AtomicU32 = AtomicU32::new(DEFAULT_SENSITIVITY.to_bits());
static GAMEPAD_LOOK_SENSITIVITY: AtomicU32 = AtomicU32::new(DEFAULT_SENSITIVITY.to_bits());
static GAMEPAD_INVERT_Y: AtomicBool = AtomicBool::new(false);
static RAW_MOUSE: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) static GAMEPAD_OPTIONS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Clamps a requested multiplier into the accepted range; non-finite input
/// falls back to the default.
pub fn clamp_sensitivity(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
    } else {
        DEFAULT_SENSITIVITY
    }
}

/// Current horizontal mouse multiplier.
pub fn mouse_sensitivity_x() -> f32 {
    f32::from_bits(MOUSE_SENSITIVITY_X.load(Ordering::Relaxed))
}

/// Current vertical mouse multiplier.
pub fn mouse_sensitivity_y() -> f32 {
    f32::from_bits(MOUSE_SENSITIVITY_Y.load(Ordering::Relaxed))
}

/// Current right-stick look multiplier.
pub fn gamepad_look_sensitivity() -> f32 {
    f32::from_bits(GAMEPAD_LOOK_SENSITIVITY.load(Ordering::Relaxed))
}

/// Whether recognized game controllers invert their vertical look axis.
pub fn gamepad_invert_y() -> bool {
    GAMEPAD_INVERT_Y.load(Ordering::Relaxed)
}

/// Publishes the recognized game controller vertical look direction.
pub fn set_gamepad_invert_y(enabled: bool) {
    GAMEPAD_INVERT_Y.store(enabled, Ordering::Relaxed);
}

/// Publishes the horizontal mouse multiplier (clamped); returns the stored value.
pub fn set_mouse_sensitivity_x(value: f32) -> f32 {
    let value = clamp_sensitivity(value);
    MOUSE_SENSITIVITY_X.store(value.to_bits(), Ordering::Relaxed);
    value
}

/// Publishes the vertical mouse multiplier (clamped); returns the stored value.
pub fn set_mouse_sensitivity_y(value: f32) -> f32 {
    let value = clamp_sensitivity(value);
    MOUSE_SENSITIVITY_Y.store(value.to_bits(), Ordering::Relaxed);
    value
}

/// Publishes the right-stick look multiplier (clamped); returns the stored value.
pub fn set_gamepad_look_sensitivity(value: f32) -> f32 {
    let value = clamp_sensitivity(value);
    GAMEPAD_LOOK_SENSITIVITY.store(value.to_bits(), Ordering::Relaxed);
    value
}

/// Whether raw mouse input is requested.
pub fn raw_mouse() -> bool {
    RAW_MOUSE.load(Ordering::Relaxed)
}

/// Publishes the raw mouse preference. Native relative motion is supplied by
/// winit device events, rather than an SDL hint.
pub fn set_raw_mouse(enabled: bool) {
    let previous = RAW_MOUSE.swap(enabled, Ordering::Relaxed);
    #[cfg(feature = "native-window")]
    if previous != enabled {
        crate::mouse_state::raw_mouse_changed();
    }
    #[cfg(not(feature = "native-window"))]
    let _ = previous;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitivity_is_clamped_and_defaults_are_identity() {
        assert_eq!(DEFAULT_SENSITIVITY, 1.0);
        assert_eq!(clamp_sensitivity(0.0), MIN_SENSITIVITY);
        assert_eq!(clamp_sensitivity(99.0), MAX_SENSITIVITY);
        assert_eq!(clamp_sensitivity(f32::NAN), DEFAULT_SENSITIVITY);
        assert_eq!(clamp_sensitivity(f32::INFINITY), DEFAULT_SENSITIVITY);
        assert_eq!(clamp_sensitivity(2.5), 2.5);
    }
}
