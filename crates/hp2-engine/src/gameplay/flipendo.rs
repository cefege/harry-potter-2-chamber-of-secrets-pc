//! Target-side Flipendo behavior, independent of retail object offsets and native IDs.

#[cfg(feature = "compiled-script-catalog")]
use super::retail::flipendo::Target;
#[cfg(feature = "compiled-script-catalog")]
use hp2_core::core_access::RuntimeResult;

/// Immutable force multipliers admitted before class/default construction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlipendoTuning {
    pub horizontal_scale: f32,
    pub vertical_scale: f32,
}

impl Default for FlipendoTuning {
    fn default() -> Self {
        Self { horizontal_scale: 1.0, vertical_scale: 1.0 }
    }
}

#[cfg(feature = "compiled-script-catalog")]
pub(crate) fn handle(target: &mut Target<'_, '_>) -> RuntimeResult<bool> {
    target.notify_parent()?;
    if target.is_pushable()? {
        target.enter_falling_physics()?;
        target.push_away_from_harry()?;
        target.apply_vertical_force()?;
    }
    Ok(true)
}
