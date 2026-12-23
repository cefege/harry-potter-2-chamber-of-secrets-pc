//! Process-wide native keyboard focus.

#[cfg(feature = "native-window")]
pub fn keyboard_focus_absent() -> bool {
    !crate::native_window::windows().iter().any(|window| window.has_focus())
}
