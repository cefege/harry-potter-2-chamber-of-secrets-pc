//! Raw joystick enumeration and event sampling through gilrs-core.
//!
//! The engine retains an opaque handle for the selected device; the actual
//! device and event manager remain on the window thread.

#[cfg(feature = "native-window")]
pub struct Joystick {
    id: gilrs::GamepadId,
    axes: Vec<gilrs_core::EvCode>,
    buttons: Vec<gilrs_core::EvCode>,
    hats: Vec<gilrs_core::EvCode>,
    hat_x: i32,
    hat_y: i32,
    fields: (i32, i32, i32, bool),
}

#[cfg(feature = "native-window")]
thread_local! {
    static OPEN: std::cell::Cell<*mut Joystick> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}
#[cfg(all(feature = "native-window", target_os = "linux"))]
fn is_hat(code: gilrs_core::EvCode) -> bool {
    (0x0003_0010..=0x0003_0017).contains(&code.into_u32())
}

#[cfg(all(feature = "native-window", target_os = "macos"))]
fn is_hat(code: gilrs_core::EvCode) -> bool {
    matches!(code.into_u32(), 0x0001_0039 | 0x0001_003a)
}

#[cfg(all(feature = "native-window", not(any(target_os = "linux", target_os = "macos"))))]
fn is_hat(_: gilrs_core::EvCode) -> bool {
    false
}

/// `MaxJoystickAxes` (`SDLDrv.h:31`).
const MAX_JOYSTICK_AXES: i32 = 8;
/// The engine's `IK_Joy1..IK_Joy16` range (`SDLClient.cpp:249`'s
/// comment).
const MAX_JOYSTICK_BUTTONS: i32 = 16;
/// Hats fold onto buttons starting at `IK_Joy13`, displacing buttons
/// 13-16 -- only possible once there are more than twelve real
/// buttons to begin with (`SDLClient.cpp:253-256`'s comment).
const HAT_FOLD_BUTTON_THRESHOLD: i32 = 12;

/// Replaces `USDLClient::OpenJoystick`'s derived-field computation
/// (`SDLClient.cpp:249-256`), the pure part once the raw SDL counts
/// are known. Pure logic, no FFI dependency, independently
/// unit-testable without the `sdl` feature. `buttons` deliberately
/// has no lower bound, matching the real C++'s `Min(SDL_
/// JoystickNumButtons(Joystick), 16)` exactly -- `Min` is a plain
/// `(A<=B) ? A : B` (`UnTemplate.h:115-118`), so SDL's own -1 error
/// sentinel for "couldn't determine the count" passes through
/// unmodified as `-1`, not floored to 0. `hats` and `axes` do have a
/// floor/clamp in the real C++ (`Max`/`Clamp`), matched here the same
/// way.
pub fn derive_joystick_fields(
    physical_buttons: i32,
    physical_hats: i32,
    physical_axes: i32,
    ignore_hat: bool,
) -> (i32, i32, i32, bool) {
    let buttons = physical_buttons.min(MAX_JOYSTICK_BUTTONS);
    let hats = physical_hats.max(0);
    let axes = physical_axes.clamp(0, MAX_JOYSTICK_AXES);
    let physical_buttons = physical_buttons.max(0);
    let hat_folds_to_buttons = physical_buttons > HAT_FOLD_BUTTON_THRESHOLD && hats > 0 && !ignore_hat;
    (buttons, hats, axes, hat_folds_to_buttons)
}

/// Replaces `USDLClient::OpenJoystick` (`SDLClient.cpp:234-258`),
/// minus the `CloseJoystick()` call at its start -- the real C++
/// still makes that call itself, against its own `Joystick` field,
/// before calling this. Returns `None` on any failure (matching the
/// real C++'s `return 0`), or `Some((handle, buttons, hats, axes,
/// hat_folds_to_buttons))` on success.
///
/// # Safety
/// The returned handle must be closed on this thread before opening another.
#[cfg(feature = "native-window")]
pub unsafe fn open_joystick(
    joystick_number: i32,
    ignore_hat: bool,
) -> Option<(*mut Joystick, i32, i32, i32, bool)> {
    let index = usize::try_from(joystick_number).ok()?;
    let (id, axes, buttons, hats) = crate::game_controller::with_gilrs(|gilrs| {
        let (id, _) = gilrs.gamepads().nth(index)?;
        let pad = gilrs.core_gamepad(id)?;
        let (hats, axes): (Vec<_>, Vec<_>) = pad.axes().iter().copied().partition(|code| is_hat(*code));
        Some((id, axes, pad.buttons().to_vec(), hats))
    })?;
    let fields =
        derive_joystick_fields(buttons.len() as i32, (hats.len() / 2) as i32, axes.len() as i32, ignore_hat);
    let handle = Box::into_raw(Box::new(Joystick { id, axes, buttons, hats, hat_x: 0, hat_y: 0, fields }));
    OPEN.with(|open| open.set(handle));
    crate::game_controller::open_configured(joystick_number);
    Some((handle, fields.0, fields.1, fields.2, fields.3))
}

/// Returns capability fields for the currently selected mode.
#[cfg(feature = "native-window")]
pub fn current_fields() -> Option<(i32, i32, i32, bool)> {
    let pointer = OPEN.with(std::cell::Cell::get);
    if pointer.is_null() {
        return None;
    }
    // SAFETY: OPEN retains the allocation on this thread until close.
    Some(unsafe { (*pointer).fields })
}

#[cfg(feature = "native-window")]
pub(crate) enum PolledEvent {
    Input(crate::input_pump::SdlEvent),
    Disconnected,
}

/// Retrieves one raw device event without holding a core borrow across dispatch.
#[cfg(feature = "native-window")]
pub(crate) fn poll_event() -> Option<PolledEvent> {
    use crate::input_pump::{SdlEvent, sdl_event};
    while let Some((event, axis_info)) = crate::game_controller::next_raw_event() {
        let pointer = OPEN.with(std::cell::Cell::get);
        if pointer.is_null() {
            continue;
        }
        // SAFETY: OPEN is set on open and cleared before its allocation is freed.
        let open = unsafe { &mut *pointer };
        if event.id != usize::from(open.id) {
            continue;
        }
        let mut out = SdlEvent::default();
        match event.event {
            gilrs_core::EventType::Disconnected => return Some(PolledEvent::Disconnected),
            gilrs_core::EventType::ButtonPressed(code) | gilrs_core::EventType::ButtonReleased(code) => {
                let Some(index) = open.buttons.iter().position(|item| *item == code) else { continue };
                if index >= 16 {
                    continue;
                }
                out.kind = if matches!(event.event, gilrs_core::EventType::ButtonPressed(_)) {
                    sdl_event::JOYBUTTONDOWN
                } else {
                    sdl_event::JOYBUTTONUP
                };
                out.joy_button = index as u8;
            }
            gilrs_core::EventType::AxisValueChanged(value, code) => {
                if let Some(index) = open.axes.iter().position(|item| *item == code) {
                    if index >= 8 {
                        continue;
                    }
                    let Some(info) = axis_info else { continue };
                    if info.max == info.min {
                        continue;
                    }
                    out.kind = sdl_event::JOYAXISMOTION;
                    out.joy_axis = index as u8;
                    out.joy_axis_value = (((value as i64 - info.min as i64) * 65535
                        / (info.max as i64 - info.min as i64))
                        - 32768)
                        .clamp(-32768, 32767) as i32;
                } else if let Some(index) = open.hats.iter().position(|item| *item == code) {
                    if index >= 2 {
                        continue;
                    }
                    if index == 0 {
                        open.hat_x = value.signum();
                    } else {
                        open.hat_y = value.signum();
                    }
                    out.kind = sdl_event::JOYHATMOTION;
                    out.joy_hat = u8::from(open.hat_y < 0)
                        | (u8::from(open.hat_x > 0) << 1)
                        | (u8::from(open.hat_y > 0) << 2)
                        | (u8::from(open.hat_x < 0) << 3);
                } else {
                    continue;
                }
            }
            _ => continue,
        }
        return Some(PolledEvent::Input(out));
    }
    None
}

#[cfg(feature = "native-window")]
pub(crate) fn selected_id() -> Option<gilrs::GamepadId> {
    let pointer = OPEN.with(std::cell::Cell::get);
    if pointer.is_null() {
        return None;
    }
    // SAFETY: OPEN retains the allocation until close.
    Some(unsafe { (*pointer).id })
}

/// Closes a selected raw joystick handle.
///
/// # Safety
/// A non-null handle must be live, owned by this thread, and returned by
/// `open_joystick`; it must not be closed more than once.
#[cfg(feature = "native-window")]
pub unsafe fn close_joystick(joystick: *mut Joystick) {
    if joystick.is_null() {
        return;
    }
    OPEN.with(|open| {
        if open.get() == joystick {
            open.set(std::ptr::null_mut());
        }
    });
    crate::game_controller::close();
    // SAFETY: the caller returns an allocation obtained from open exactly once.
    drop(unsafe { Box::from_raw(joystick) });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors `SDLClient.cpp:249-256`'s comments precisely: button
    /// clamp to 16, hat floor at 0, axis clamp to `MaxJoystickAxes`
    /// (8), and the fold-to-buttons threshold (>12 real buttons, at
    /// least one hat, `IgnoreHat` off).
    #[test]
    fn derive_joystick_fields_matches_the_real_cpp_clamps() {
        // Plain clamps, no folding (no hats, or <=12 buttons).
        assert_eq!(derive_joystick_fields(20, 0, 10, false), (16, 0, 8, false));
        assert_eq!(derive_joystick_fields(12, 1, 4, false), (12, 1, 4, false));
        assert_eq!(derive_joystick_fields(14, 0, 4, false), (14, 0, 4, false));
        assert_eq!(derive_joystick_fields(0, 0, 0, false), (0, 0, 0, false));

        // Folding: >12 buttons, >=1 hat, IgnoreHat off. Also exercises
        // the button clamp (20 -> 16) happening independently of the
        // fold decision, which reads the pre-clamp physical count.
        assert_eq!(derive_joystick_fields(14, 1, 4, false), (14, 1, 4, true));
        assert_eq!(derive_joystick_fields(20, 2, 10, false), (16, 2, 8, true));

        // IgnoreHat suppresses folding even when the shape otherwise
        // qualifies.
        assert_eq!(derive_joystick_fields(14, 1, 4, true), (14, 1, 4, false));

        // SDL's own "unknown"/error sentinel is -1. buttons passes it
        // through unmodified (Min has no floor); hats/axes floor to 0
        // (Max(...,0)/Clamp(...,0,N) do); the fold check reads the
        // floored-to-0 value, so it never folds on an error read.
        assert_eq!(derive_joystick_fields(-1, -1, -1, false), (-1, 0, 0, false));
    }
}
