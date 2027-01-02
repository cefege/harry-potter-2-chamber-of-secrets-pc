//! Gilrs gamepad mapping onto the engine's existing joystick input keys.
//!
//! Recognized controllers take precedence over raw joystick events.
//! | Controller input | UE1 key |
//! |---|---|
//! | left stick X / Y | `JoyX` / `JoyY` (scaled by `ScaleJBX`/`ScaleJBY`) |
//! | right stick X / Y | `JoyU` / `JoyV` (times `GamepadLookSensitivity`) |
//! | left / right trigger | `JoyZ` / `JoyR` axes, and `Joy11` / `Joy12` past half pull |
//! | X, A, B, Y | `Joy1` (Fire), `Joy2` (Jump), `Joy3` (AltFire), `Joy4` (Duck) |
//! | left / right shoulder | `Joy5` / `Joy6` |
//! | Back | `Joy7` |
//! | Start | `Escape` (pause menu) |
//! | left / right stick click | `Joy9` / `Joy10` |
//! | D-pad | `JoyPovUp` / `JoyPovDown` / `JoyPovLeft` / `JoyPovRight` |
//! In menus, the left stick and D-pad move the pointer, A clicks, and B
//! sends Escape; stick and D-pad joystick events continue to reach the game.

//!
//! Dead zone is the existing `JoystickDeadZone`. Opening honours the
//! original joystick selection (`JoystickNumber`) at start-up and hot-plugs
//! the first recognized controller afterwards.

use crate::input_event::{ik, ist};
use crate::joystick_input::map_joystick_axis;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// `SDL_GameControllerAxis`.
pub mod axis {
    pub const LEFT_X: i32 = 0;
    pub const LEFT_Y: i32 = 1;
    pub const RIGHT_X: i32 = 2;
    pub const RIGHT_Y: i32 = 3;
    pub const TRIGGER_LEFT: i32 = 4;
    pub const TRIGGER_RIGHT: i32 = 5;
}

/// `SDL_GameControllerButton`.
pub mod button {
    pub const A: i32 = 0;
    pub const B: i32 = 1;
    pub const X: i32 = 2;
    pub const Y: i32 = 3;
    pub const BACK: i32 = 4;
    pub const GUIDE: i32 = 5;
    pub const START: i32 = 6;
    pub const LEFT_STICK: i32 = 7;
    pub const RIGHT_STICK: i32 = 8;
    pub const LEFT_SHOULDER: i32 = 9;
    pub const RIGHT_SHOULDER: i32 = 10;
    pub const DPAD_UP: i32 = 11;
    pub const DPAD_DOWN: i32 = 12;
    pub const DPAD_LEFT: i32 = 13;
    pub const DPAD_RIGHT: i32 = 14;
}

/// `SDL_EventType` values of the controller events.
pub mod event {
    pub const AXISMOTION: u32 = 0x650;
    pub const BUTTONDOWN: u32 = 0x651;
    pub const BUTTONUP: u32 = 0x652;
    pub const DEVICEADDED: u32 = 0x653;
    pub const DEVICEREMOVED: u32 = 0x654;
}

/// `IK_JoyPovUp..IK_JoyPovRight` (`Actor.uc`, 0xF0..0xF3).
pub const JOY_POV_UP: i32 = 240;
pub const JOY_POV_DOWN: i32 = 241;
pub const JOY_POV_LEFT: i32 = 242;
pub const JOY_POV_RIGHT: i32 = 243;

/// Raw trigger value (0..=32767) above which the trigger counts as a pressed
/// button, and below which a pressed trigger releases.
const TRIGGER_PRESS: i32 = 16384;
const TRIGGER_RELEASE: i32 = 8192;
/// `Joy11` / `Joy12`, zero-based offsets from `IK_Joy1`.
const TRIGGER_BUTTON_OFFSET: [i32; 2] = [10, 11];

static ACTIVE: AtomicBool = AtomicBool::new(false);
static ALLOWED: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(true);
static TRIGGERS_DOWN: AtomicU8 = AtomicU8::new(0);
static MENU_MODE: AtomicBool = AtomicBool::new(false);

/// Sets whether controller buttons and pointer movement use menu controls.
pub fn set_menu_mode(enabled: bool) {
    MENU_MODE.store(enabled, Ordering::Release);
}

/// Returns the current menu input mode.
pub fn menu_mode() -> bool {
    MENU_MODE.load(Ordering::Acquire)
}

/// Replaces complete UE joystick key names with the controller's button names.
pub fn button_labels(text: &str) -> Option<String> {
    fn name(token: &str) -> Option<&'static str> {
        Some(match token {
            "Joy1" => "X",
            "Joy2" => "A",
            "Joy3" => "B",
            "Joy4" => "Y",
            "Joy5" => "LB",
            "Joy6" => "RB",
            "Joy7" => "Back",
            "Joy9" => "L3",
            "Joy10" => "R3",
            "Joy11" => "LT",
            "Joy12" => "RT",
            "JoyPovUp" => "D-pad Up",
            "JoyPovDown" => "D-pad Down",
            "JoyPovLeft" => "D-pad Left",
            "JoyPovRight" => "D-pad Right",
            _ => return None,
        })
    }
    let mut result = String::with_capacity(text.len());
    let mut changed = false;
    let mut start = 0;
    for (i, ch) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if !ch.is_alphanumeric() && ch != '_' {
            let token = &text[start..i];
            if let Some(label) = name(token) {
                result.push_str(label);
                changed = true;
            } else {
                result.push_str(token);
            }
            if i < text.len() {
                result.push(ch);
            }
            start = i + ch.len_utf8();
        }
    }
    changed.then_some(result)
}

/// Whether a game controller is open; raw `SDL_JOY*` events are ignored then.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Key a controller button drives, or `None` for unmapped buttons.
pub fn button_key(button: i32) -> Option<i32> {
    Some(match button {
        button::X => ik::JOY1,
        button::A => ik::JOY1 + 1,
        button::B => ik::JOY1 + 2,
        button::Y => ik::JOY1 + 3,
        button::LEFT_SHOULDER => ik::JOY1 + 4,
        button::RIGHT_SHOULDER => ik::JOY1 + 5,
        button::BACK => ik::JOY1 + 6,
        button::START => ik::ESCAPE,
        button::LEFT_STICK => ik::JOY1 + 8,
        button::RIGHT_STICK => ik::JOY1 + 9,
        button::DPAD_UP => JOY_POV_UP,
        button::DPAD_DOWN => JOY_POV_DOWN,
        button::DPAD_LEFT => JOY_POV_LEFT,
        button::DPAD_RIGHT => JOY_POV_RIGHT,
        _ => return None,
    })
}

/// Every key this layer can hold down, for release on unplug.
pub fn held_key_candidates() -> impl Iterator<Item = i32> {
    (0..=button::DPAD_RIGHT)
        .filter_map(button_key)
        .chain(TRIGGER_BUTTON_OFFSET.iter().map(|offset| ik::JOY1 + offset))
}

/// The raw axis keys this layer drives, for zeroing on unplug.
pub const AXIS_KEYS: [i32; 6] = [ik::JOY_X, ik::JOY_Y, ik::JOY_Z, ik::JOY_R, ik::JOY_U, ik::JOY_V];

/// One `CauseInputEvent(key, action, delta)`.
pub type KeyEvent = (i32, i32, f32);

/// Up to two events (an analog axis plus a digital trigger transition).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisEvents {
    pub items: [KeyEvent; 2],
    pub len: usize,
}

impl AxisEvents {
    pub fn iter(&self) -> impl Iterator<Item = KeyEvent> + '_ {
        self.items[..self.len].iter().copied()
    }
}

/// Translates a controller button; `None` when unmapped.
pub fn translate_button(button: i32, pressed: bool) -> Option<(i32, i32)> {
    button_key(button).map(|key| (key, if pressed { ist::PRESS } else { ist::RELEASE }))
}

/// Translates a controller axis. `raw` is the signed 16-bit SDL value;
/// `look_sensitivity` scales the right stick after the dead zone. Trigger
/// transitions keep their last digital state process-wide, like the C++
/// `LastJoyHat` field.
pub fn translate_axis(
    axis: i32,
    raw: i32,
    dead_zone: f32,
    scale_x: f32,
    scale_y: f32,
    look_sensitivity: f32,
) -> AxisEvents {
    let (joy_axis, trigger) = match axis {
        axis::LEFT_X => (0, None),
        axis::LEFT_Y => (1, None),
        axis::TRIGGER_LEFT => (2, Some(0)),
        axis::TRIGGER_RIGHT => (3, Some(1)),
        axis::RIGHT_X => (4, None),
        axis::RIGHT_Y => (5, None),
        _ => return AxisEvents::default(),
    };
    let mut out = AxisEvents::default();
    if let Some((key, mut value)) = map_joystick_axis(joy_axis, raw, dead_zone, scale_x, scale_y) {
        if joy_axis >= 4 {
            value *= look_sensitivity;
        }
        if axis == axis::RIGHT_Y && crate::input_options::gamepad_invert_y() {
            value = -value;
        }
        out.items[0] = (key, ist::AXIS, value);
        out.len = 1;
    }
    if let Some(index) = trigger {
        let bit = 1u8 << index;
        let down = TRIGGERS_DOWN.load(Ordering::Relaxed) & bit != 0;
        let now_down = if down { raw >= TRIGGER_RELEASE } else { raw >= TRIGGER_PRESS };
        if now_down != down {
            if now_down {
                TRIGGERS_DOWN.fetch_or(bit, Ordering::Relaxed);
            } else {
                TRIGGERS_DOWN.fetch_and(!bit, Ordering::Relaxed);
            }
            out.items[out.len] = (
                ik::JOY1 + TRIGGER_BUTTON_OFFSET[index],
                if now_down { ist::PRESS } else { ist::RELEASE },
                0.0,
            );
            out.len += 1;
        }
    }
    out
}

/// What a device event did to the open controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceChange {
    None,
    Opened,
    /// The open controller was unplugged; the caller releases its inputs.
    Closed,
    /// The selected physical device could not be transferred to the requested owner.
    Unavailable,
}

/// Records whether the client asked for joysticks at all (`UseJoystick`).
pub fn set_allowed(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Release);
}

/// Checks whether changing the option can preserve the selected physical device.
#[cfg(feature = "native-window")]
pub fn can_set_enabled(_enabled: bool) -> Result<(), String> {
    let Some(id) = crate::joystick::selected_id() else { return Ok(()) };
    if with_gilrs(|gilrs| gilrs.connected_gamepad(id).map(|_| ())).is_some() {
        Ok(())
    } else {
        Err("The selected joystick is no longer available".into())
    }
}

/// Records the option and transfers ownership of the same selected device.
#[cfg(feature = "native-window")]
pub fn set_enabled(enabled: bool) -> DeviceChange {
    if can_set_enabled(enabled).is_err() {
        return DeviceChange::Unavailable;
    }
    let previous = ENABLED.load(Ordering::Acquire);
    if previous == enabled {
        return DeviceChange::None;
    }
    if enabled {
        ENABLED.store(true, Ordering::Release);
        if open_first_available() { DeviceChange::Opened } else { DeviceChange::None }
    } else if active() {
        close();
        ENABLED.store(false, Ordering::Release);
        DeviceChange::Closed
    } else {
        ENABLED.store(false, Ordering::Release);
        DeviceChange::None
    }
}

/// Whether game controllers are both allowed and enabled.
pub fn permitted() -> bool {
    ALLOWED.load(Ordering::Acquire) && ENABLED.load(Ordering::Acquire)
}

#[cfg(feature = "native-window")]
thread_local! {
    static GILRS: std::cell::RefCell<std::cell::OnceCell<Option<gilrs::Gilrs>>> =
        const { std::cell::RefCell::new(std::cell::OnceCell::new()) };
    static OPEN: std::cell::Cell<Option<gilrs::GamepadId>> = const { std::cell::Cell::new(None) };
}

#[cfg(feature = "native-window")]
fn init_gilrs() -> Option<gilrs::Gilrs> {
    gilrs::GilrsBuilder::new().with_default_filters(false).set_update_state(false).build().ok()
}

/// Joins the Windows controller worker before process exit destroys its thread.
#[cfg(all(feature = "native-window", windows))]
pub fn shutdown() {
    close();
    let backend = GILRS.with(|gilrs| gilrs.borrow_mut().take());
    drop(backend);
}

#[cfg(feature = "native-window")]
pub(crate) fn with_gilrs<R>(f: impl FnOnce(&gilrs::Gilrs) -> Option<R>) -> Option<R> {
    GILRS.with(|gilrs| f(gilrs.borrow().get_or_init(init_gilrs).as_ref()?))
}

#[cfg(feature = "native-window")]
pub(crate) fn next_raw_event() -> Option<(gilrs_core::Event, Option<gilrs_core::AxisInfo>)> {
    GILRS.with(|gilrs| {
        let mut gilrs = gilrs.borrow_mut();
        gilrs.get_or_init(init_gilrs);
        let gilrs = gilrs.get_mut()?.as_mut()?;
        loop {
            let (mapped, raw) = gilrs.next_event_with_raw();
            if let Some(mapped) = &mapped {
                gilrs.update(mapped);
            }
            if let Some(raw) = raw {
                let info = match raw.event {
                    gilrs_core::EventType::AxisValueChanged(_, code) => crate::joystick::selected_id()
                        .and_then(|id| gilrs.core_gamepad(id))
                        .and_then(|pad| pad.axis_info(code))
                        .copied(),
                    _ => None,
                };
                return Some((raw, info));
            }
            mapped?;
        }
    })
}

#[cfg(feature = "native-window")]
fn open_matching(index: Option<usize>) -> bool {
    if !permitted() || active() {
        return false;
    }
    let id = GILRS.with(|gilrs| {
        let gilrs = gilrs.borrow();
        let gilrs = gilrs.get_or_init(init_gilrs).as_ref()?;
        if let Some((id, pad)) =
            crate::joystick::selected_id().and_then(|id| gilrs.connected_gamepad(id).map(|pad| (id, pad)))
        {
            return (pad.mapping_source() != gilrs::MappingSource::None).then_some(id);
        }
        let mut pads = gilrs.gamepads();
        if let Some(index) = index {
            let (id, pad) = pads.nth(index)?;
            (pad.mapping_source() != gilrs::MappingSource::None).then_some(id)
        } else {
            pads.find(|(_, pad)| pad.mapping_source() != gilrs::MappingSource::None).map(|(id, _)| id)
        }
    });
    if let Some(id) = id {
        OPEN.with(|open| open.set(Some(id)));
        TRIGGERS_DOWN.store(0, Ordering::Relaxed);
        ACTIVE.store(true, Ordering::Release);
        true
    } else {
        false
    }
}

/// Opens the configured recognized controller.
#[cfg(feature = "native-window")]
pub fn open_configured(joystick_number: i32) -> bool {
    usize::try_from(joystick_number).ok().is_some_and(|index| open_matching(Some(index)))
}

/// Opens the first recognized controller.
#[cfg(feature = "native-window")]
pub fn open_first_available() -> bool {
    open_matching(None)
}

/// Closes the selected controller.
#[cfg(feature = "native-window")]
pub fn close() -> bool {
    let was_open = OPEN.with(|open| open.replace(None)).is_some();
    ACTIVE.store(false, Ordering::Release);
    TRIGGERS_DOWN.store(0, Ordering::Relaxed);
    was_open
}

/// One controller input or a disconnect requiring key release.
#[cfg(feature = "native-window")]
pub(crate) enum PolledEvent {
    Input(crate::input_pump::SdlEvent),
    Disconnected,
}

/// Polls the recognized gamepad without keeping gilrs borrowed during dispatch.
#[cfg(feature = "native-window")]
pub(crate) fn poll_event() -> Option<PolledEvent> {
    use crate::input_pump::{SdlEvent, sdl_event};
    use gilrs::{Axis, Button, EventType};
    if !permitted() {
        return None;
    }
    if !active() {
        // A connected raw joystick with no gamepad mapping owns the event
        // stream. When it is absent, keep reading device arrivals.
        let raw_owns_stream = crate::joystick::selected_id().is_some_and(|id| {
            with_gilrs(|gilrs| gilrs.connected_gamepad(id).map(|pad| pad.mapping_source()))
                == Some(gilrs::MappingSource::None)
        });
        if raw_owns_stream {
            return None;
        }
        open_first_available();
    }
    loop {
        let event = GILRS.with(|gilrs| {
            let mut gilrs = gilrs.borrow_mut();
            gilrs.get_or_init(init_gilrs);
            let gilrs = gilrs.get_mut()?.as_mut()?;
            let event = gilrs.next_event();
            let event = gilrs::ev::filter::axis_dpad_to_button(event, gilrs);
            if let Some(event) = &event {
                gilrs.update(event);
            }
            event
        })?;
        let selected = OPEN.with(std::cell::Cell::get);
        if matches!(event.event, EventType::Connected) {
            if selected.is_none() {
                open_first_available();
            }
            continue;
        }
        if selected != Some(event.id) {
            continue;
        }
        if matches!(event.event, EventType::Disconnected) {
            close();
            return Some(PolledEvent::Disconnected);
        }
        let mut out = SdlEvent::default();
        match event.event {
            EventType::AxisChanged(axis, value, _) => {
                let (axis, value) = match axis {
                    Axis::LeftStickX => (axis::LEFT_X, value),
                    Axis::LeftStickY => (axis::LEFT_Y, -value),
                    Axis::RightStickX => (axis::RIGHT_X, value),
                    Axis::RightStickY => (axis::RIGHT_Y, -value),
                    Axis::LeftZ => (axis::TRIGGER_LEFT, value),
                    Axis::RightZ => (axis::TRIGGER_RIGHT, value),
                    _ => continue,
                };
                out.kind = sdl_event::CONTROLLERAXISMOTION;
                out.joy_axis = axis as u8;
                out.joy_axis_value = (value.clamp(-1.0, 1.0) * 32767.0) as i32;
            }
            EventType::ButtonChanged(button, value, _)
                if matches!(button, Button::LeftTrigger2 | Button::RightTrigger2) =>
            {
                out.kind = sdl_event::CONTROLLERAXISMOTION;
                out.joy_axis =
                    if button == Button::LeftTrigger2 { axis::TRIGGER_LEFT } else { axis::TRIGGER_RIGHT }
                        as u8;
                out.joy_axis_value = (value.clamp(0.0, 1.0) * 32767.0) as i32;
            }
            EventType::ButtonPressed(button, _) | EventType::ButtonReleased(button, _) => {
                let button = match button {
                    Button::South => button::A,
                    Button::East => button::B,
                    Button::West => button::X,
                    Button::North => button::Y,
                    Button::Select => button::BACK,
                    Button::Start => button::START,
                    Button::Mode => button::GUIDE,
                    Button::LeftThumb => button::LEFT_STICK,
                    Button::RightThumb => button::RIGHT_STICK,
                    Button::LeftTrigger => button::LEFT_SHOULDER,
                    Button::RightTrigger => button::RIGHT_SHOULDER,
                    Button::DPadUp => button::DPAD_UP,
                    Button::DPadDown => button::DPAD_DOWN,
                    Button::DPadLeft => button::DPAD_LEFT,
                    Button::DPadRight => button::DPAD_RIGHT,
                    _ => continue,
                };
                out.kind = if matches!(event.event, EventType::ButtonPressed(..)) {
                    sdl_event::CONTROLLERBUTTONDOWN
                } else {
                    sdl_event::CONTROLLERBUTTONUP
                };
                out.joy_button = button as u8;
            }
            _ => continue,
        }
        return Some(PolledEvent::Input(out));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset() {
        TRIGGERS_DOWN.store(0, Ordering::Relaxed);
    }

    #[test]
    fn sticks_map_to_the_stock_joystick_axes() {
        let _guard =
            crate::input_options::GAMEPAD_OPTIONS_TEST_LOCK.lock().expect("gamepad options lock poisoned");
        let left = translate_axis(axis::LEFT_X, 16384, 0.0, 1.0, 1.0, 3.0);
        assert_eq!(left.iter().collect::<Vec<_>>(), vec![(ik::JOY_X, ist::AXIS, 0.5)]);
        let left_y = translate_axis(axis::LEFT_Y, -16384, 0.0, 1.0, 2.0, 3.0);
        assert_eq!(left_y.iter().collect::<Vec<_>>(), vec![(ik::JOY_Y, ist::AXIS, -1.0)]);
        // Right stick: JoyU/JoyV, look sensitivity applied after the dead zone.
        let right = translate_axis(axis::RIGHT_X, 16384, 0.0, 1.0, 1.0, 2.0);
        assert_eq!(right.iter().collect::<Vec<_>>(), vec![(ik::JOY_U, ist::AXIS, 1.0)]);
        let right_y = translate_axis(axis::RIGHT_Y, 16384, 0.0, 1.0, 1.0, 1.0);
        assert_eq!(right_y.iter().collect::<Vec<_>>(), vec![(ik::JOY_V, ist::AXIS, 0.5)]);
        // Inside the dead zone the stick is exactly zero regardless of sensitivity.
        let dead = translate_axis(axis::RIGHT_X, 1000, 0.2, 1.0, 1.0, 5.0);
        assert_eq!(dead.iter().collect::<Vec<_>>(), vec![(ik::JOY_U, ist::AXIS, 0.0)]);
        assert_eq!(translate_axis(99, 1, 0.0, 1.0, 1.0, 1.0).len, 0);
    }

    #[test]
    fn triggers_are_axes_with_hysteretic_buttons() {
        reset();
        let low = translate_axis(axis::TRIGGER_LEFT, 5000, 0.0, 1.0, 1.0, 1.0);
        assert_eq!(low.len, 1);
        let press = translate_axis(axis::TRIGGER_LEFT, 20000, 0.0, 1.0, 1.0, 1.0);
        assert_eq!(press.len, 2);
        assert_eq!(press.items[0].0, ik::JOY_Z);
        assert_eq!(press.items[1], (ik::JOY1 + 10, ist::PRESS, 0.0));
        // Between the thresholds nothing changes.
        assert_eq!(translate_axis(axis::TRIGGER_LEFT, 12000, 0.0, 1.0, 1.0, 1.0).len, 1);
        let release = translate_axis(axis::TRIGGER_LEFT, 4000, 0.0, 1.0, 1.0, 1.0);
        assert_eq!(release.items[1], (ik::JOY1 + 10, ist::RELEASE, 0.0));
        let right = translate_axis(axis::TRIGGER_RIGHT, 30000, 0.0, 1.0, 1.0, 1.0);
        assert_eq!((right.items[0].0, right.items[1].0), (ik::JOY_R, ik::JOY1 + 11));
        reset();
    }

    #[test]
    fn buttons_hit_the_default_bound_joy_keys() {
        assert_eq!(translate_button(button::X, true), Some((ik::JOY1, ist::PRESS)));
        assert_eq!(translate_button(button::A, true), Some((ik::JOY1 + 1, ist::PRESS)));
        assert_eq!(translate_button(button::B, false), Some((ik::JOY1 + 2, ist::RELEASE)));
        assert_eq!(translate_button(button::Y, true), Some((ik::JOY1 + 3, ist::PRESS)));
        assert_eq!(translate_button(button::START, true), Some((ik::ESCAPE, ist::PRESS)));
        assert_eq!(translate_button(button::DPAD_LEFT, true), Some((JOY_POV_LEFT, ist::PRESS)));
        assert_eq!(translate_button(button::GUIDE, true), None);
        assert!(held_key_candidates().all(|key| (0..ik::MAX).contains(&key)));
    }
}
