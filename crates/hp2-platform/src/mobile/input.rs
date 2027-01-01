//! Keyboard translation helpers that winit provides only on desktop backends.

use winit::event::KeyEvent;
use winit::keyboard::Key;

/// Stand-in for `winit::platform::modifier_supplement::KeyEventExtModifierSupplement`,
/// which winit 0.30 does not implement for iOS or Android.
pub(crate) trait KeyEventExtModifierSupplement {
    fn key_without_modifiers(&self) -> Key;
}

impl KeyEventExtModifierSupplement for KeyEvent {
    // MOBILE: phones have no modifier-free key lookup, so a hardware keyboard's
    // character keys report the logical key (the caller lower-cases it; other
    // modifiers such as Option/AltGr still apply). Touch and the on-screen keyboard
    // are not mapped at all: a real port needs touch-to-pointer/look translation
    // in `input_pump` and an IME-driven text path for the console and save names.
    fn key_without_modifiers(&self) -> Key {
        self.logical_key.clone()
    }
}
