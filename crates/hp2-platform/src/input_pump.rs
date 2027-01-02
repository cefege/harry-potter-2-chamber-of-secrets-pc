//! Viewport input policy and synchronous native event dispatch.
//!
//! Winit events are dispatched at their callback boundary. Gilrs controller
//! and raw joystick events are sampled on the viewport tick. The policy keeps
//! the engine's key mappings, focus transitions, menu pointer, input recording
//! and deterministic verification behavior.

use crate::game_controller;
use crate::input_event::{self, HP2InputEvent, ik, ist};
use crate::input_options;
use crate::joystick_input::{self, JOY_AXIS_KEYS, MAX_JOYSTICK_AXES};
use crate::mouse_capture::{self, Action as CaptureAction, State, WindowFlags};
use crate::mouse_state;
use std::sync::LazyLock;

/// Process-start environment switch for deterministic verification. Shared
/// with the audio slice so one variable describes the whole run.
pub const DETERMINISTIC_VERIFICATION_ENV: &str = "HP2_DETERMINISTIC_VERIFICATION";

/// Whether this process runs deterministic verification. The switch is the
/// process-start environment variable [`DETERMINISTIC_VERIFICATION_ENV`] set
/// to `1`; absence or any other value leaves production behavior untouched.
/// The answer is cached for the life of the process, so the per-frame pump
/// never reads the environment.
pub fn deterministic_verification() -> bool {
    static FLAG: LazyLock<bool> = LazyLock::new(|| {
        std::env::var_os(DETERMINISTIC_VERIFICATION_ENV).is_some_and(|value| value.to_str() == Some("1"))
    });
    *FLAG
}

/// Process-global gameplay gate: set when the game enters its main loop
/// (after init and any `-LOAD` save travel), read by the input recorder and
/// replayer so load-phase frames can never collide with recorded gameplay
/// timestamps.
pub mod gameplay_gate {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    pub fn set_active() {
        ACTIVE.store(true, Ordering::Release);
    }
    pub fn active() -> bool {
        ACTIVE.load(Ordering::Acquire)
    }
}
/// Input recording/replay uses gameplay-relative level-clock time.
/// `HP2_INPUT_RECORD=<path>` appends sampled relative mouse deltas and polled
/// events other than window and quit events once gameplay is active.
/// `HP2_INPUT_REPLAY=<path>` disables physical polling and supplies due trace
/// entries to the input pump.
#[cfg(feature = "native-window")]
mod input_trace {
    use super::SdlEvent;
    use std::sync::LazyLock;
    use std::sync::Mutex;

    const TEXT_SIZE: usize = 32;

    enum Mode {
        Off,
        Record { file: Mutex<std::fs::File> },
        Replay { entries: Vec<TraceEntry>, cursor: std::sync::atomic::AtomicUsize },
    }

    struct TraceEntry {
        time: f32,
        relative: Option<(i32, i32)>,
        event: Option<SdlEvent>,
    }

    static MODE: LazyLock<Mode> = LazyLock::new(|| {
        if let Some(path) = std::env::var_os("HP2_INPUT_REPLAY") {
            let data = std::fs::read_to_string(&path).unwrap_or_else(|error| {
                eprintln!("HP2_INPUT_REPLAY: cannot read {path:?}: {error}");
                String::new()
            });
            let mut entries = Vec::new();
            for line in data.lines() {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() < 3 {
                    continue;
                }
                let Ok(time) = fields[0].parse::<f32>() else { continue };
                match fields[1] {
                    "R" if fields.len() >= 4 => {
                        if let (Ok(dx), Ok(dy)) = (fields[2].parse::<i32>(), fields[3].parse::<i32>()) {
                            entries.push(TraceEntry { time, relative: Some((dx, dy)), event: None });
                        }
                    }
                    "E" if fields.len() >= 18 => {
                        let mut text = [0u8; TEXT_SIZE];
                        for (index, slot) in fields[4].split(',').enumerate() {
                            if index >= TEXT_SIZE {
                                break;
                            }
                            if let Ok(byte) = u8::from_str_radix(slot, 16) {
                                text[index] = byte;
                            }
                        }
                        // Layout: time E kind key_sym text motion_x motion_y
                        // motion_state button wheel_y joy_axis joy_axis_value
                        // joy_button joy_hat window_event window_data1
                        // window_data2 window_flags -- 13 numbers after the text.
                        let numbers: Vec<i64> =
                            fields[5..].iter().map(|field| field.parse::<i64>().unwrap_or(0)).collect();
                        if numbers.len() < 13 {
                            continue;
                        }
                        let event = SdlEvent {
                            kind: fields[2].parse::<u32>().unwrap_or(0),
                            key_sym: fields[3].parse::<i32>().unwrap_or(0),
                            text,
                            motion_x: numbers[0] as i32,
                            motion_y: numbers[1] as i32,
                            motion_state: numbers[2] as u32,
                            button: numbers[3] as u8,
                            wheel_y: numbers[4] as i32,
                            joy_axis: numbers[5] as u8,
                            joy_axis_value: numbers[6] as i32,
                            joy_button: numbers[7] as u8,
                            joy_hat: numbers[8] as u8,
                            window_event: numbers[9] as u8,
                            window_data1: numbers[10] as i32,
                            window_data2: numbers[11] as i32,
                            window_flags: numbers[12] as u32,
                        };
                        entries.push(TraceEntry { time, relative: None, event: Some(event) });
                    }
                    _ => {}
                }
            }
            Mode::Replay { entries, cursor: std::sync::atomic::AtomicUsize::new(0) }
        } else if let Some(path) = std::env::var_os("HP2_INPUT_RECORD") {
            let file =
                std::fs::OpenOptions::new().create(true).append(true).open(&path).unwrap_or_else(|error| {
                    eprintln!("HP2_INPUT_RECORD: cannot open {path:?}: {error}");
                    std::fs::File::create("/dev/null").expect("null sink")
                });
            Mode::Record { file: Mutex::new(file) }
        } else {
            Mode::Off
        }
    });

    fn mode() -> &'static Mode {
        &MODE
    }

    pub fn recording() -> bool {
        matches!(mode(), Mode::Record { .. })
    }

    pub fn replaying() -> bool {
        matches!(mode(), Mode::Replay { .. })
    }
    /// Gameplay-relative sample of the level clock: the first pump call after
    /// the main loop starts defines zero for both record and replay, so
    /// load-phase timing differences cancel out. `None` before gameplay.
    pub(crate) fn gameplay_time(raw: f32) -> Option<f32> {
        if !super::gameplay_gate::active() {
            return None;
        }
        static BASE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
        let mut base = BASE.load(std::sync::atomic::Ordering::Relaxed);
        if base == u32::MAX {
            base = raw.to_bits();
            BASE.store(base, std::sync::atomic::Ordering::Relaxed);
        }
        Some(raw - f32::from_bits(base))
    }
    fn write_line(line: String) {
        if let Mode::Record { file } = mode()
            && let Ok(mut file) = file.lock()
        {
            let _ = std::io::Write::write_all(&mut *file, line.as_bytes());
        }
    }

    pub fn record_relative(time: f32, dx: i32, dy: i32) {
        write_line(format!("{time:.4} R {dx} {dy}\n"));
    }

    pub fn record_event(time: f32, event: &SdlEvent) {
        let text: Vec<String> = event.text.iter().map(|byte| format!("{byte:02x}")).collect();
        write_line(format!(
            "{time:.4} E {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
            event.kind,
            event.key_sym,
            text.join(","),
            event.motion_x,
            event.motion_y,
            event.motion_state,
            event.button,
            event.wheel_y,
            event.joy_axis,
            event.joy_axis_value,
            event.joy_button,
            event.joy_hat,
            event.window_event,
            event.window_data1,
            event.window_data2,
            event.window_flags,
        ));
    }

    /// Consumes entries through `now` in gameplay-relative level-clock time.
    /// Scanning stops at the first entry later than `now`. The result retains
    /// the last due relative sample and all due events in event order. The
    /// pump dispatches that relative sample before the events.
    pub fn replay_frame(now: f32) -> (Option<(i32, i32)>, Vec<SdlEvent>) {
        match mode() {
            Mode::Replay { entries, cursor } => {
                let mut relative = None;
                let mut events = Vec::new();
                loop {
                    let index = cursor.load(std::sync::atomic::Ordering::Relaxed);
                    let Some(entry) = entries.get(index) else { break };
                    if entry.time > now {
                        break;
                    }
                    cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some((dx, dy)) = entry.relative {
                        relative = Some((dx, dy));
                    }
                    if let Some(event) = entry.event {
                        events.push(event);
                    }
                }
                (relative, events)
            }
            _ => (None, Vec::new()),
        }
    }
}

/// Replay supplies its own relative samples and must not pump physical input
/// as a side effect of a capture transition.
#[cfg(feature = "native-window")]
pub(crate) fn input_replaying() -> bool {
    input_trace::replaying()
}

/// Announces the isolation boundary exactly once per process. The harness
/// requires this marker so a binary that ignores the environment switch
/// cannot be mistaken for one that honored it.
#[cfg(feature = "native-window")]
fn announce_input_isolation() {
    static ANNOUNCED: std::sync::Once = std::sync::Once::new();
    ANNOUNCED.call_once(|| eprintln!("<HP2_VERIFY> input=isolated"));
}

/// `SDL_EventType` values used by the pump.
pub mod sdl_event {
    pub const WINDOWEVENT: u32 = 0x200;
    pub const KEYDOWN: u32 = 0x300;
    pub const KEYUP: u32 = 0x301;
    pub const TEXTEDITING: u32 = 0x302;
    pub const TEXTINPUT: u32 = 0x303;
    pub const MOUSEMOTION: u32 = 0x400;
    pub const MOUSEBUTTONDOWN: u32 = 0x401;
    pub const MOUSEBUTTONUP: u32 = 0x402;
    pub const MOUSEWHEEL: u32 = 0x403;
    pub const JOYAXISMOTION: u32 = 0x600;
    pub const JOYHATMOTION: u32 = 0x602;
    pub const JOYBUTTONDOWN: u32 = 0x603;
    pub const JOYBUTTONUP: u32 = 0x604;
    pub const QUIT: u32 = 0x100;
    pub use crate::game_controller::event::{
        AXISMOTION as CONTROLLERAXISMOTION, BUTTONDOWN as CONTROLLERBUTTONDOWN,
        BUTTONUP as CONTROLLERBUTTONUP, DEVICEADDED as CONTROLLERDEVICEADDED,
        DEVICEREMOVED as CONTROLLERDEVICEREMOVED,
    };
}

/// `SDL_WindowEventID` values used by the pump (`SDL_video.h`, enum counts
/// from `SDL_WINDOWEVENT_NONE = 0`).
pub mod sdl_window_event {
    pub const SHOWN: u8 = 1;
    pub const HIDDEN: u8 = 2;
    pub const RESIZED: u8 = 5;
    pub const MINIMIZED: u8 = 7;
    pub const RESTORED: u8 = 9;
    pub const FOCUS_GAINED: u8 = 12;
    pub const FOCUS_LOST: u8 = 13;
    pub const CLOSE: u8 = 14;
}

/// `SDL_WINDOW_*` flag bits (`SDL_video.h`).
pub mod sdl_window_flags {
    pub const HIDDEN: u32 = 0x0000_0008;
    pub const MINIMIZED: u32 = 0x0000_0040;
    pub const INPUT_FOCUS: u32 = 0x0000_0200;
}

/// `SDL_TEXTINPUTEVENT_TEXT_SIZE` (`SDL_events.h`).
pub const TEXT_SIZE: usize = 32;

/// Upper bound on actions one event can produce. The widest case is a
/// window loss (`UpdateMouseGrab`, `SetLostGrab`, `ReleaseAll`) or a wheel
/// notch with a joystick hat fold; nothing emits more than three.
pub const MAX_ACTIONS: usize = 4;

/// Legacy trace-compatible event representation used by the pure translator.
/// Fields not used by a particular event kind are zero.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct SdlEvent {
    pub kind: u32,
    /// `keysym.sym` for `KEYDOWN`/`KEYUP`.
    pub key_sym: i32,
    /// `text.text` for `TEXTINPUT`, NUL-padded.
    pub text: [u8; TEXT_SIZE],
    /// `motion.x`/`motion.y`/`motion.state` for `MOUSEMOTION`.
    pub motion_x: i32,
    pub motion_y: i32,
    pub motion_state: u32,
    /// `button.button` for `MOUSEBUTTONDOWN`/`UP`.
    pub button: u8,
    /// `wheel.y` for `MOUSEWHEEL`.
    pub wheel_y: i32,
    /// `jaxis.axis`/`jaxis.value` for `JOYAXISMOTION`.
    pub joy_axis: u8,
    pub joy_axis_value: i32,
    /// `jbutton.button` for `JOYBUTTONDOWN`/`UP`.
    pub joy_button: u8,
    /// `jhat.value` for `JOYHATMOTION`.
    pub joy_hat: u8,
    /// `window.event`, `window.data1`/`data2`, and `SDL_GetWindowFlags` for
    /// `WINDOWEVENT`. `window_flags` is zero when the viewport has no window.
    pub window_event: u8,
    pub window_data1: i32,
    pub window_data2: i32,
    pub window_flags: u32,
}

#[cfg(feature = "native-window")]
thread_local! {
    static IME_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WHEEL_LINES: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

#[cfg(feature = "native-window")]
fn native_key(event: &winit::event::KeyEvent) -> i32 {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    use crate::mobile::input::KeyEventExtModifierSupplement;
    use winit::keyboard::{Key, KeyCode as K, PhysicalKey};
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
    let physical = match event.physical_key {
        PhysicalKey::Code(code) => code,
        _ => return 0,
    };
    let scan = match physical {
        K::CapsLock => 0x39,
        K::F1 => 0x3a,
        K::F2 => 0x3b,
        K::F3 => 0x3c,
        K::F4 => 0x3d,
        K::F5 => 0x3e,
        K::F6 => 0x3f,
        K::F7 => 0x40,
        K::F8 => 0x41,
        K::F9 => 0x42,
        K::F10 => 0x43,
        K::F11 => 0x44,
        K::F12 => 0x45,
        K::ScrollLock => 0x47,
        K::Pause => 0x48,
        K::Insert => 0x49,
        K::Home => 0x4a,
        K::PageUp => 0x4b,
        K::End => 0x4d,
        K::PageDown => 0x4e,
        K::ArrowRight => 0x4f,
        K::ArrowLeft => 0x50,
        K::ArrowDown => 0x51,
        K::ArrowUp => 0x52,
        K::NumLock => 0x53,
        K::NumpadDivide => 0x54,
        K::NumpadMultiply => 0x55,
        K::NumpadSubtract => 0x56,
        K::NumpadAdd => 0x57,
        K::NumpadEnter => 0x58,
        K::Numpad1 => 0x59,
        K::Numpad2 => 0x5a,
        K::Numpad3 => 0x5b,
        K::Numpad4 => 0x5c,
        K::Numpad5 => 0x5d,
        K::Numpad6 => 0x5e,
        K::Numpad7 => 0x5f,
        K::Numpad8 => 0x60,
        K::Numpad9 => 0x61,
        K::Numpad0 => 0x62,
        K::NumpadDecimal => 0x63,
        K::NumpadEqual => 0x67,
        K::F13 => 0x68,
        K::F14 => 0x69,
        K::F15 => 0x6a,
        K::ControlLeft => 0xe0,
        K::ShiftLeft => 0xe1,
        K::AltLeft => 0xe2,
        K::SuperLeft => 0xe3,
        K::ControlRight => 0xe4,
        K::ShiftRight => 0xe5,
        K::AltRight => 0xe6,
        K::SuperRight => 0xe7,
        K::Enter => return 13,
        K::Escape => return 27,
        K::Backspace => return 8,
        K::Tab => return 9,
        K::Space => return 32,
        K::Delete => return 127,
        _ => {
            return match event.key_without_modifiers() {
                Key::Character(value) => {
                    value.chars().next().and_then(|c| c.to_lowercase().next()).map_or(0, |c| c as i32)
                }
                _ => 0,
            };
        }
    };
    0x4000_0000 | scan
}

#[cfg(feature = "native-window")]
struct NativeFrame<'a, B: UpdateInputBackend> {
    backend: &'a mut B,
    verification: bool,
    error: Option<B::Error>,
}

#[cfg(feature = "native-window")]
impl<B: UpdateInputBackend> NativeFrame<'_, B> {
    fn event(&mut self, event: SdlEvent) {
        if self.error.is_some() {
            return;
        }
        let shadowed = game_controller::active()
            && matches!(
                event.kind,
                sdl_event::JOYAXISMOTION
                    | sdl_event::JOYBUTTONDOWN
                    | sdl_event::JOYBUTTONUP
                    | sdl_event::JOYHATMOTION
            );
        if !shadowed
            && input_trace::recording()
            && event.kind != sdl_event::WINDOWEVENT
            && event.kind != sdl_event::QUIT
        {
            match self.backend.game_time() {
                Ok(time) => {
                    if let Some(now) = input_trace::gameplay_time(time) {
                        input_trace::record_event(now, &event);
                    }
                }
                Err(error) => {
                    self.error = Some(error);
                    return;
                }
            }
        }
        let result = (|| {
            let context = self.backend.context()?;
            let actions = {
                let mut pointer = MENU_POINTER.lock().expect("menu pointer lock poisoned");
                translate_event_inner(
                    &context,
                    &event,
                    self.verification,
                    Some(&mut pointer),
                    game_controller::menu_mode(),
                )
            };
            execute_actions(self.backend, &actions)
        })();
        if let Err(error) = result {
            self.error = Some(error);
        }
    }

    fn text(&mut self, text: &str) {
        for ch in text.chars().filter(|c| !c.is_control()) {
            let mut event = SdlEvent { kind: sdl_event::TEXTINPUT, ..Default::default() };
            ch.encode_utf8(&mut event.text);
            self.event(event);
        }
    }
}

#[cfg(feature = "native-window")]
fn dispatch_frame<B: UpdateInputBackend>(frame: &mut NativeFrame<'_, B>, event: &winit::event::Event<()>) {
    use winit::event::{ElementState, Event, Ime, MouseButton, MouseScrollDelta, WindowEvent};
    let Event::WindowEvent { window_id, event } = event else { return };
    let handle = crate::native_window::handle_for_id(*window_id);
    if handle.is_null() {
        return;
    }
    match frame.backend.window() {
        Ok(window) if window == handle => {}
        Ok(_) => return,
        Err(error) => {
            frame.error = Some(error);
            return;
        }
    }
    let mut out = SdlEvent::default();
    match event {
        WindowEvent::Focused(focused) => {
            out.kind = sdl_event::WINDOWEVENT;
            out.window_event =
                if *focused { sdl_window_event::FOCUS_GAINED } else { sdl_window_event::FOCUS_LOST };
            // SAFETY: the handle was resolved from this live winit window.
            out.window_flags = unsafe { crate::window_lifecycle::get_window_flags(handle.cast()) };
        }
        WindowEvent::Resized(size) => {
            out.kind = sdl_event::WINDOWEVENT;
            let scale = crate::native_window::window(handle).map_or(1.0, |window| window.scale_factor());
            let logical = size.to_logical::<f64>(scale);
            out.window_event = sdl_window_event::RESIZED;
            out.window_data1 = logical.width.round() as i32;
            out.window_data2 = logical.height.round() as i32;
        }
        WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
            out.kind =
                if event.state == ElementState::Pressed { sdl_event::KEYDOWN } else { sdl_event::KEYUP };
            out.key_sym = native_key(event);
            frame.event(out);
            if event.state == ElementState::Pressed
                && !IME_ACTIVE.with(std::cell::Cell::get)
                && let Some(text) = &event.text
            {
                frame.text(text);
            }
            return;
        }
        WindowEvent::Ime(Ime::Enabled) => {
            IME_ACTIVE.with(|active| active.set(true));
            return;
        }
        WindowEvent::Ime(Ime::Disabled) => {
            IME_ACTIVE.with(|active| active.set(false));
            return;
        }
        WindowEvent::Ime(Ime::Commit(text)) => {
            frame.text(text);
            return;
        }
        WindowEvent::CursorMoved { .. } => {
            out.kind = sdl_event::MOUSEMOTION;
            let (x, y, buttons) = crate::mouse_state::get_mouse_state(1.0, 1.0);
            out.motion_x = x as i32;
            out.motion_y = y as i32;
            out.motion_state = (buttons & 1) | ((buttons & 4) >> 1) | ((buttons & 2) << 1);
        }
        WindowEvent::MouseInput { state, button, .. } => {
            out.kind = if *state == ElementState::Pressed {
                sdl_event::MOUSEBUTTONDOWN
            } else {
                sdl_event::MOUSEBUTTONUP
            };
            out.button = match button {
                MouseButton::Left => 1,
                MouseButton::Middle => 2,
                MouseButton::Right => 3,
                _ => return,
            };
        }
        WindowEvent::MouseWheel { delta, .. } => {
            out.kind = sdl_event::MOUSEWHEEL;
            out.wheel_y = match delta {
                MouseScrollDelta::LineDelta(_, y) => WHEEL_LINES.with(|remainder| {
                    let total = remainder.get() + *y;
                    let whole = total.trunc();
                    remainder.set(total - whole);
                    whole as i32
                }),
                MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
            };
        }
        _ => return,
    }
    frame.event(out);
}
/// Dispatches a native event immediately through the live viewport backend.
#[cfg(feature = "native-window")]
pub fn dispatch_event_with<B: UpdateInputBackend>(
    backend: &mut B,
    event: &winit::event::Event<()>,
) -> Result<(), B::Error> {
    backend.bind_client()?;
    let mut frame = NativeFrame {
        backend,
        verification: deterministic_verification() || input_trace::replaying(),
        error: None,
    };
    dispatch_frame(&mut frame, event);
    match frame.error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Injects an already-normalized action independently of physical input isolation.
pub fn dispatch_injected_with<B: UpdateInputBackend>(
    backend: &mut B,
    action: Action,
) -> Result<(), B::Error> {
    match action {
        Action::Cause { key, action, delta } => backend.cause_input(key, action, delta),
        Action::SetLastJoyHat(key) => backend.set_last_joy_hat(key),
        Action::ReleaseAll => release_all_with(backend),
        action => backend.execute_action(action),
    }
}

/// Per-event snapshot of the `USDLViewport`/`USDLClient` fields the pump reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Context {
    /// `MouseIsGrabbed`.
    pub mouse_is_grabbed: bool,
    /// `LostGrab`.
    pub lost_grab: bool,
    /// `UClient::CaptureMouse` (`C->CaptureMouse`).
    pub capture_mouse: bool,
    /// `SdlWindow != NULL`.
    pub has_window: bool,
    /// `C->Engine != NULL`.
    pub has_engine: bool,
    /// `Actor != NULL`.
    pub has_actor: bool,
    /// `C->JoyHatFoldsToButtons`.
    pub joy_hat_folds_to_buttons: bool,
    /// `MouseScaleX`/`MouseScaleY`.
    pub mouse_scale_x: f32,
    pub mouse_scale_y: f32,
    /// `SizeX`/`SizeY`.
    pub size_x: i32,
    pub size_y: i32,
    /// `C->JoystickDeadZone`, `C->ScaleJBX`, `C->ScaleJBY`.
    pub joystick_dead_zone: f32,
    pub scale_jbx: f32,
    pub scale_jby: f32,
    /// `LastJoyHat`.
    pub last_joy_hat: i32,
}

/// One side effect for the C++ executor, in original call order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// `CauseInputEvent(key, action, delta)`.
    Cause { key: i32, action: i32, delta: f32 },
    /// `ClientEngine->Key(this, key)`.
    EngineKey { key: i32 },
    /// `C->Engine->MousePosition(this, buttons, x, y)`.
    EngineMousePosition { buttons: u32, x: f32, y: f32 },
    /// `UpdateMouseGrabState(capture)`.
    UpdateMouseGrab { capture: bool },
    /// `LostGrab = value`.
    SetLostGrab(bool),
    /// `LastJoyHat = key`.
    SetLastJoyHat(i32),
    /// `ReleaseAllInput()`; the C++ executor runs [`release_all_next`].
    ReleaseAll,
    /// `ResizeViewport(BLIT_NoWindowChange, width, height, INDEX_NONE)`.
    ResizeViewport { width: i32, height: i32 },
}

/// Fixed-capacity, order-preserving action list (no allocation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActionList {
    items: [Option<Action>; MAX_ACTIONS],
    len: usize,
}

impl ActionList {
    pub fn new() -> Self {
        Self { items: [None; MAX_ACTIONS], len: 0 }
    }

    fn push(&mut self, action: Action) {
        assert!(self.len < MAX_ACTIONS, "input pump produced more than MAX_ACTIONS actions");
        self.items[self.len] = Some(action);
        self.len += 1;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = Action> + '_ {
        self.items[..self.len].iter().flatten().copied()
    }
}

impl Default for ActionList {
    fn default() -> Self {
        Self::new()
    }
}

fn push_normalized(out: &mut ActionList, event: HP2InputEvent) {
    if event.key != ik::NONE {
        out.push(Action::Cause { key: event.key, action: event.action, delta: 0.0 });
    }
}

#[derive(Default)]
struct MenuPointer {
    position: Option<(f32, f32)>,
    stick: [f32; 2],
    dpad: [bool; 4],
    held: [Option<i32>; 15],
    mouse_buttons: u32,
    #[cfg(feature = "native-window")]
    last_step: Option<std::time::Instant>,
}

impl MenuPointer {
    fn dimensions(ctx: &Context) -> (f32, f32) {
        let width = ctx.size_x as f32 / ctx.mouse_scale_x.max(f32::EPSILON);
        let height = ctx.size_y as f32 / ctx.mouse_scale_y.max(f32::EPSILON);
        (width.max(1.0), height.max(1.0))
    }

    fn position_action(&mut self, ctx: &Context) -> Action {
        let (w, h) = Self::dimensions(ctx);
        let (x, y) = self.position.get_or_insert((w * 0.5, h * 0.5));
        *x = x.clamp(0.0, (w - 1.0).max(0.0));
        *y = y.clamp(0.0, (h - 1.0).max(0.0));
        let virtual_left = self.held.contains(&Some(ik::LEFT_MOUSE));
        Action::EngineMousePosition {
            buttons: self.mouse_buttons | u32::from(virtual_left),
            x: *x * ctx.mouse_scale_x,
            y: *y * ctx.mouse_scale_y,
        }
    }

    #[cfg(any(test, feature = "native-window"))]
    fn step(&mut self, ctx: &Context, dt: f32) -> Option<Action> {
        let curve = |v: f32| {
            let magnitude = ((v.abs() - 0.2) / 0.8).clamp(0.0, 1.0);
            v.signum() * magnitude * magnitude
        };
        let dx = curve(self.stick[0]) * 1.2 + (self.dpad[3] as i32 - self.dpad[2] as i32) as f32 * 0.45;
        let dy = curve(self.stick[1]) * 1.2 + (self.dpad[1] as i32 - self.dpad[0] as i32) as f32 * 0.45;
        if dx == 0.0 && dy == 0.0 {
            return None;
        }
        let (w, h) = Self::dimensions(ctx);
        let (x, y) = self.position.get_or_insert((w * 0.5, h * 0.5));
        *x = (*x + dx * w * dt).clamp(0.0, (w - 1.0).max(0.0));
        *y = (*y + dy * w * dt).clamp(0.0, (h - 1.0).max(0.0));
        Some(self.position_action(ctx))
    }

    fn button(&mut self, button: i32, pressed: bool, menu: bool) -> Option<(i32, i32)> {
        let index = usize::try_from(button).ok().filter(|&i| i < self.held.len())?;
        if (game_controller::button::DPAD_UP..=game_controller::button::DPAD_RIGHT).contains(&button) {
            self.dpad[(button - game_controller::button::DPAD_UP) as usize] = pressed;
        }
        let key = if pressed {
            let key = self.held[index].or_else(|| match (menu, button) {
                (true, game_controller::button::A) => Some(ik::LEFT_MOUSE),
                (true, game_controller::button::B) => Some(ik::ESCAPE),
                _ => game_controller::button_key(button),
            })?;
            self.held[index] = Some(key);
            key
        } else {
            self.held[index].take().or_else(|| game_controller::button_key(button))?
        };
        Some((key, if pressed { ist::PRESS } else { ist::RELEASE }))
    }
}

static MENU_POINTER: LazyLock<std::sync::Mutex<MenuPointer>> =
    LazyLock::new(|| std::sync::Mutex::new(MenuPointer::default()));

/// Translates one polled event under the process verification switch.
pub fn translate_event(ctx: &Context, ev: &SdlEvent) -> ActionList {
    translate_event_with_verification(ctx, ev, deterministic_verification())
}

/// Translates one polled event. Mirrors the `switch (Event.type)` in
/// `UpdateInput`; every arm keeps the original's guards and call order.
///
/// With `verification` set, the physical producers are dropped before they
/// can reach a gameplay mutation: SDL keyboard, text, mouse motion/button/
/// wheel, and joystick events produce no [`Action`]s. Window events still go
/// through `translate_window`, which keeps resize handling and suppresses
/// the loss/restore grab-and-release side effects. Controlled replay or
/// Engine input injection never enters this translator, so it is unaffected.
pub fn translate_event_with_verification(ctx: &Context, ev: &SdlEvent, verification: bool) -> ActionList {
    translate_event_inner(ctx, ev, verification, None, false)
}

fn translate_event_inner(
    ctx: &Context,
    ev: &SdlEvent,
    verification: bool,
    mut pointer: Option<&mut MenuPointer>,
    menu: bool,
) -> ActionList {
    let mut out = ActionList::new();
    match ev.kind {
        sdl_event::KEYDOWN | sdl_event::KEYUP if !verification => {
            let normalized = input_event::make_key_event(ev.key_sym, ev.kind == sdl_event::KEYDOWN);
            push_normalized(&mut out, normalized);
        }
        sdl_event::TEXTINPUT if !verification => {
            let len = ev.text.iter().position(|&b| b == 0).unwrap_or(TEXT_SIZE);
            let normalized = input_event::make_text_event(Some(&ev.text[..len]));
            if normalized.key != ik::NONE && ctx.has_engine && ctx.has_actor {
                out.push(Action::EngineKey { key: normalized.key });
            }
        }
        sdl_event::MOUSEMOTION if !verification => {
            if let Some(pointer) = pointer.as_deref_mut()
                && !ctx.mouse_is_grabbed
            {
                pointer.position = Some((ev.motion_x as f32, ev.motion_y as f32));
                pointer.mouse_buttons = mouse_state::buttons_from_sdl_state(ev.motion_state);
            }
            if !ctx.mouse_is_grabbed && ctx.has_engine {
                out.push(Action::EngineMousePosition {
                    buttons: mouse_state::buttons_from_sdl_state(ev.motion_state),
                    x: ev.motion_x as f32 * ctx.mouse_scale_x,
                    y: ev.motion_y as f32 * ctx.mouse_scale_y,
                });
            }
        }
        sdl_event::MOUSEBUTTONDOWN | sdl_event::MOUSEBUTTONUP if !verification => {
            let normalized =
                input_event::make_mouse_button_event(ev.button, ev.kind == sdl_event::MOUSEBUTTONDOWN);
            push_normalized(&mut out, normalized);
        }
        sdl_event::MOUSEWHEEL if !verification => {
            let mut wheel = [input_event::make_none_event(); 3];
            let count = input_event::make_wheel_events(ev.wheel_y, &mut wheel);
            for event in wheel.iter().take(count as usize) {
                out.push(Action::Cause { key: event.key, action: event.action, delta: event.delta });
            }
        }
        sdl_event::JOYAXISMOTION if !verification && !game_controller::active() => {
            if let Some((key, value)) = joystick_input::map_joystick_axis(
                ev.joy_axis as i32,
                ev.joy_axis_value,
                ctx.joystick_dead_zone,
                ctx.scale_jbx,
                ctx.scale_jby,
            ) {
                out.push(Action::Cause { key, action: ist::AXIS, delta: value });
            }
        }
        sdl_event::JOYBUTTONDOWN | sdl_event::JOYBUTTONUP if !verification && !game_controller::active() => {
            if let Some((key, action)) =
                joystick_input::map_joystick_button(ev.joy_button as i32, ev.kind == sdl_event::JOYBUTTONDOWN)
            {
                out.push(Action::Cause { key, action, delta: 0.0 });
            }
        }
        sdl_event::JOYHATMOTION if !verification && !game_controller::active() => {
            if ctx.joy_hat_folds_to_buttons {
                let (new_last, events, count) =
                    joystick_input::fold_joystick_hat(ev.joy_hat, ctx.last_joy_hat);
                for &(key, action) in events.iter().take(count) {
                    out.push(Action::Cause { key, action, delta: 0.0 });
                }
                out.push(Action::SetLastJoyHat(new_last));
            }
        }
        sdl_event::CONTROLLERAXISMOTION if !verification => {
            if let Some(pointer) = pointer.as_deref_mut()
                && (ev.joy_axis as i32) <= game_controller::axis::LEFT_Y
            {
                pointer.stick[ev.joy_axis as usize] = (ev.joy_axis_value as f32 / 32767.0).clamp(-1.0, 1.0);
            }
            let events = game_controller::translate_axis(
                ev.joy_axis as i32,
                ev.joy_axis_value,
                ctx.joystick_dead_zone,
                ctx.scale_jbx,
                ctx.scale_jby,
                input_options::gamepad_look_sensitivity(),
            );
            for (key, action, delta) in events.iter() {
                out.push(Action::Cause { key, action, delta });
            }
        }
        sdl_event::CONTROLLERBUTTONDOWN | sdl_event::CONTROLLERBUTTONUP if !verification => {
            let pressed = ev.kind == sdl_event::CONTROLLERBUTTONDOWN;
            if menu
                && pressed
                && ev.joy_button as i32 == game_controller::button::A
                && ctx.has_engine
                && let Some(pointer) = pointer.as_deref_mut()
            {
                out.push(pointer.position_action(ctx));
            }
            let translated = if let Some(pointer) = pointer {
                pointer.button(ev.joy_button as i32, pressed, menu)
            } else {
                game_controller::translate_button(ev.joy_button as i32, pressed)
            };
            if let Some((key, action)) = translated {
                out.push(Action::Cause { key, action, delta: 0.0 });
            }
        }
        sdl_event::WINDOWEVENT => translate_window(ctx, ev, verification, &mut out),
        _ => {}
    }
    out
}

fn translate_window(ctx: &Context, ev: &SdlEvent, verification: bool, out: &mut ActionList) {
    use sdl_window_event as we;

    let kind = ev.window_event;
    let loss = kind == we::FOCUS_LOST || kind == we::MINIMIZED || kind == we::HIDDEN;
    let restore = kind == we::FOCUS_GAINED || kind == we::RESTORED || kind == we::SHOWN;
    let state = State {
        currently_grabbed: ctx.mouse_is_grabbed,
        loss_pending: ctx.lost_grab,
        capture_mouse_config: ctx.capture_mouse,
    };

    if loss {
        // Deterministic verification never turns a focus loss into input
        // state: releasing the grab is meaningless (no grab was taken) and
        // `ReleaseAll` would also drop keys injected by a controlled replay.
        if verification {
            return;
        }
        if matches!(mouse_capture::on_loss(&state).action, CaptureAction::Release) {
            out.push(Action::UpdateMouseGrab { capture: false });
            out.push(Action::SetLostGrab(true));
        }
        // Held input dies on every loss event, grabbed or not.
        out.push(Action::ReleaseAll);
    } else if restore && ctx.has_window {
        // Focus regain must not re-enter OS mouse capture during
        // verification (it would trap the user's cursor and re-couple the
        // session to physical focus changes).
        if verification {
            return;
        }
        let flags = WindowFlags {
            has_input_focus: ev.window_flags & sdl_window_flags::INPUT_FOCUS != 0,
            minimized_or_hidden: ev.window_flags & (sdl_window_flags::MINIMIZED | sdl_window_flags::HIDDEN)
                != 0,
        };
        if matches!(mouse_capture::on_restore(&state, &flags).action, CaptureAction::Restore) {
            out.push(Action::UpdateMouseGrab { capture: ctx.capture_mouse });
            out.push(Action::SetLostGrab(false));
        }
    } else if kind == we::RESIZED {
        // Wayland compositors can resize the xdg-toplevel out from under us
        // (tiling layout, compositor-driven fullscreen) without ever routing
        // through ToggleFullscreen/EndFullscreen. Left unhandled, SizeX/SizeY,
        // MouseScaleX/Y, and the render device's resolution go stale while
        // SDL's own window size (and therefore SDL_MOUSEMOTION coordinates)
        // track the new size, so the menu cursor drifts away from the pointer
        // by the gap between the old and new size.
        let (width, height) = (ev.window_data1, ev.window_data2);
        if width > 0 && height > 0 {
            out.push(Action::ResizeViewport { width, height });
        }
    }
}

/// Relative-mouse deltas sampled once per pump while grabbed (the C++ shell
/// gates the `SDL_GetRelativeMouseState` call on `MouseIsGrabbed && SdlWindow`).
///
/// `MouseSensitivityX`/`MouseSensitivityY` multiply the deltas here, on top of
/// the script-side `MouseSensitivity`; the defaults of `1.0` leave them exact.
pub fn relative_mouse(ctx: &Context, delta_x: i32, delta_y: i32) -> ActionList {
    relative_mouse_scaled(
        ctx,
        delta_x,
        delta_y,
        input_options::mouse_sensitivity_x(),
        input_options::mouse_sensitivity_y(),
    )
}

/// [`relative_mouse`] with explicit per-axis sensitivity multipliers.
pub fn relative_mouse_scaled(
    ctx: &Context,
    delta_x: i32,
    delta_y: i32,
    sensitivity_x: f32,
    sensitivity_y: f32,
) -> ActionList {
    let mut out = ActionList::new();
    if delta_x != 0 {
        out.push(Action::Cause {
            key: ik::MOUSE_X,
            action: ist::AXIS,
            delta: delta_x as f32 * ctx.mouse_scale_x * sensitivity_x,
        });
    }
    if delta_y != 0 {
        out.push(Action::Cause {
            key: ik::MOUSE_Y,
            action: ist::AXIS,
            delta: -(delta_y as f32) * ctx.mouse_scale_y * sensitivity_y,
        });
    }
    out
}

/// Mouse axes neutralized last by `ReleaseAllInput`, in original order.
const RELEASE_MOUSE_AXES: [i32; 3] = [ik::MOUSE_X, ik::MOUSE_Y, ik::MOUSE_W];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleasePhase {
    Keys,
    JoyAxes,
    JoyHat,
    Mouse,
    Done,
}

/// Iteration state of `ReleaseAllInput`, advanced by [`release_all_next`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReleaseAllCursor {
    pub phase: ReleasePhase,
    pub index: i32,
    pub awaiting_key: bool,
}

/// One step of `ReleaseAllInput`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReleaseStep {
    /// The executor must answer `Input->KeyDown(key)` and pass it back
    /// as `held` on the next [`release_all_next`] call.
    QueryKeyDown(i32),
    /// `CauseInputEvent(key, action, delta)`.
    Cause { key: i32, action: i32, delta: f32 },
    /// `LastJoyHat = key`.
    SetLastJoyHat(i32),
}

/// Starts `ReleaseAllInput`. `has_input` is `Input != NULL`; when false the
/// per-key loop is skipped, exactly like the original `if( Input )` guard.
pub fn release_all_begin(has_input: bool) -> ReleaseAllCursor {
    ReleaseAllCursor {
        phase: if has_input { ReleasePhase::Keys } else { ReleasePhase::JoyAxes },
        index: 0,
        awaiting_key: false,
    }
}

/// Advances `ReleaseAllInput`. `held` answers the most recent
/// [`ReleaseStep::QueryKeyDown`]; it is ignored otherwise. Returns `None`
/// once the sequence is finished.
pub fn release_all_next(cursor: &mut ReleaseAllCursor, held: bool) -> Option<ReleaseStep> {
    loop {
        match cursor.phase {
            ReleasePhase::Keys => {
                if cursor.awaiting_key {
                    cursor.awaiting_key = false;
                    let key = cursor.index;
                    cursor.index += 1;
                    if held {
                        return Some(ReleaseStep::Cause { key, action: ist::RELEASE, delta: 0.0 });
                    }
                } else if cursor.index < ik::MAX {
                    cursor.awaiting_key = true;
                    return Some(ReleaseStep::QueryKeyDown(cursor.index));
                } else {
                    cursor.phase = ReleasePhase::JoyAxes;
                    cursor.index = 0;
                }
            }
            ReleasePhase::JoyAxes => {
                if cursor.index < MAX_JOYSTICK_AXES {
                    let key = JOY_AXIS_KEYS[cursor.index as usize];
                    cursor.index += 1;
                    return Some(ReleaseStep::Cause { key, action: ist::AXIS, delta: 0.0 });
                }
                cursor.phase = ReleasePhase::JoyHat;
            }
            ReleasePhase::JoyHat => {
                cursor.phase = ReleasePhase::Mouse;
                cursor.index = 0;
                return Some(ReleaseStep::SetLastJoyHat(ik::NONE));
            }
            ReleasePhase::Mouse => {
                if (cursor.index as usize) < RELEASE_MOUSE_AXES.len() {
                    let key = RELEASE_MOUSE_AXES[cursor.index as usize];
                    cursor.index += 1;
                    return Some(ReleaseStep::Cause { key, action: ist::AXIS, delta: 0.0 });
                }
                cursor.phase = ReleasePhase::Done;
            }
            ReleasePhase::Done => return None,
        }
    }
}

/// Typed operations used to execute the shared SDL input policy.
pub trait UpdateInputBackend {
    /// Failure type supplied by the owning Engine/Core adapter.
    type Error;
    /// Converts a native input failure into the host's error type.
    fn native_error(&mut self, message: String) -> Self::Error;

    /// Rebinds the viewport's owning client at the original method boundary.
    fn bind_client(&mut self) -> Result<(), Self::Error>;
    /// Reads `MouseIsGrabbed` at the source's branch boundary.
    fn mouse_is_grabbed(&mut self) -> Result<bool, Self::Error>;
    /// Reads the live input fields used by the pure event translator.
    fn context(&mut self) -> Result<Context, Self::Error>;
    /// Reports whether `UViewport::Input` is live.
    fn has_input(&mut self) -> Result<bool, Self::Error>;
    /// Returns the live level's `TimeSeconds` for input replay alignment.
    fn game_time(&mut self) -> Result<f32, Self::Error>;
    /// Returns this viewport's live SDL window, or null.
    fn window(&mut self) -> Result<*mut std::ffi::c_void, Self::Error>;
    fn key_down(&mut self, key: i32) -> Result<bool, Self::Error>;
    /// Dispatches one `CauseInputEvent`.
    fn cause_input(&mut self, key: i32, action: i32, delta: f32) -> Result<(), Self::Error>;
    /// Executes non-input side effects in the returned action sequence.
    fn execute_action(&mut self, action: Action) -> Result<(), Self::Error>;
    /// Stores `LastJoyHat`.
    fn set_last_joy_hat(&mut self, key: i32) -> Result<(), Self::Error>;
    /// Called before reset or focus-loss releases, while all held keys remain available.
    fn before_release_all(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Executes SDL polling, reset release, relative mouse, and translated events
/// through a typed host without duplicating the pump's mapping algorithms.
///
/// In deterministic verification the relative-mouse hardware sampling and
/// every physical gameplay event are skipped; window events still flow so
/// resizing and window lifecycle keep working, and the single isolation
/// marker is emitted on the first pump.
///
/// # Errors
/// Returns the first host operation failure, stopping later actions in order.
///
/// # Safety
/// The backend must maintain a live viewport through every synchronous callback.
#[cfg(feature = "native-window")]
pub unsafe fn update_input_with<B: UpdateInputBackend>(backend: &mut B, reset: bool) -> Result<(), B::Error> {
    let verification = deterministic_verification();
    if verification {
        announce_input_isolation();
    }
    backend.bind_client()?;
    if reset {
        release_all_with(backend)?;
    }
    if input_trace::replaying() {
        if let Some(now) = input_trace::gameplay_time(backend.game_time()?) {
            let (relative, events) = input_trace::replay_frame(now);
            if let Some((dx, dy)) = relative {
                let context = backend.context()?;
                let actions = relative_mouse(&context, dx, dy);
                execute_actions(backend, &actions)?;
            }
            for event in &events {
                let context = backend.context()?;
                let actions = translate_event_with_verification(&context, event, verification);
                execute_actions(backend, &actions)?;
            }
        }
        return Ok(());
    }
    if !verification && backend.mouse_is_grabbed()? && !backend.window()?.is_null() {
        let (dx, dy) =
            crate::mouse_state::get_relative_mouse_state().map_err(|error| backend.native_error(error))?;
        if input_trace::recording()
            && let Some(now) = input_trace::gameplay_time(backend.game_time()?)
        {
            input_trace::record_relative(now, dx, dy);
        }
        let context = backend.context()?;
        let actions = relative_mouse(&context, dx, dy);
        execute_actions(backend, &actions)?;
    }
    if !verification {
        let raw_was_shadowed = game_controller::active();
        while let Some(event) = game_controller::poll_event() {
            match event {
                game_controller::PolledEvent::Disconnected => release_controller_inputs(backend)?,
                game_controller::PolledEvent::Input(event) => {
                    let mut frame = NativeFrame { backend: &mut *backend, verification, error: None };
                    frame.event(event);
                    if let Some(error) = frame.error {
                        return Err(error);
                    }
                }
            }
        }
        while !raw_was_shadowed && !game_controller::active() {
            let Some(event) = crate::joystick::poll_event() else { break };
            match event {
                crate::joystick::PolledEvent::Input(event) => {
                    let mut frame = NativeFrame { backend: &mut *backend, verification, error: None };
                    frame.event(event);
                    if let Some(error) = frame.error {
                        return Err(error);
                    }
                }
                crate::joystick::PolledEvent::Disconnected => {
                    for key in JOY_AXIS_KEYS {
                        backend.cause_input(key, ist::AXIS, 0.0)?;
                    }
                    for key in ik::JOY1..ik::JOY1 + 16 {
                        if backend.key_down(key)? {
                            backend.cause_input(key, ist::RELEASE, 0.0)?;
                        }
                    }
                    backend.set_last_joy_hat(ik::NONE)?;
                }
            }
        }
    }
    if !verification {
        let context = backend.context()?;
        let action = {
            let mut pointer = MENU_POINTER.lock().expect("menu pointer lock poisoned");
            let now = std::time::Instant::now();
            let dt = pointer
                .last_step
                .replace(now)
                .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(0.1));
            if game_controller::active()
                && game_controller::menu_mode()
                && context.has_engine
                && !context.mouse_is_grabbed
            {
                pointer.step(&context, dt)
            } else {
                None
            }
        };
        if let Some(action) = action {
            backend.execute_action(action)?;
        }
    }
    Ok(())
}

/// Neutralizes every input the game controller layer can hold: axes to zero,
/// buttons released only when currently down.
#[cfg(feature = "native-window")]
pub fn release_controller_inputs<B: UpdateInputBackend>(backend: &mut B) -> Result<(), B::Error> {
    for key in game_controller::AXIS_KEYS {
        backend.cause_input(key, ist::AXIS, 0.0)?;
    }
    for key in game_controller::held_key_candidates() {
        if backend.key_down(key)? {
            backend.cause_input(key, ist::RELEASE, 0.0)?;
        }
    }
    let virtual_click = {
        let mut pointer = MENU_POINTER.lock().expect("menu pointer lock poisoned");
        let held = pointer.held.contains(&Some(ik::LEFT_MOUSE));
        *pointer = MenuPointer::default();
        held
    };
    if virtual_click && backend.key_down(ik::LEFT_MOUSE)? {
        backend.cause_input(ik::LEFT_MOUSE, ist::RELEASE, 0.0)?;
    }
    Ok(())
}

pub(crate) fn release_all_with<B: UpdateInputBackend>(backend: &mut B) -> Result<(), B::Error> {
    backend.before_release_all()?;
    let mut cursor = release_all_begin(backend.has_input()?);
    let mut held = false;
    while let Some(step) = release_all_next(&mut cursor, held) {
        held = false;
        match step {
            ReleaseStep::QueryKeyDown(key) => held = backend.key_down(key)?,
            ReleaseStep::Cause { key, action, delta } => backend.cause_input(key, action, delta)?,
            ReleaseStep::SetLastJoyHat(key) => backend.set_last_joy_hat(key)?,
        }
    }
    *MENU_POINTER.lock().expect("menu pointer lock poisoned") = MenuPointer::default();
    Ok(())
}

#[cfg(feature = "native-window")]
fn execute_actions<B: UpdateInputBackend>(backend: &mut B, actions: &ActionList) -> Result<(), B::Error> {
    for action in actions.iter() {
        match action {
            Action::Cause { key, action, delta } => backend.cause_input(key, action, delta)?,
            Action::SetLastJoyHat(key) => backend.set_last_joy_hat(key)?,
            Action::ReleaseAll => release_all_with(backend)?,
            action => backend.execute_action(action)?,
        }
    }
    Ok(())
}

/// One non-null entry of `USDLClient::Viewports` as seen by `Tick`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RepaintCandidate {
    /// `Viewport->IsRealtime()`.
    pub realtime: bool,
    /// `Viewport->SizeX`/`SizeY`.
    pub size_x: i32,
    pub size_y: i32,
    /// `(victim->LastUpdateTime - Viewport->LastUpdateTime)` as computed by
    /// `FTime::operator-`, which returns the exact sign of the 64-bit fixed-point
    /// difference. Positive means the victim is strictly more recent than this
    /// viewport. Passing the sign, rather than two rounded floats, keeps Tick's
    /// comparison identical to the original `FTime` `>` comparison.
    pub best_minus_candidate: f32,
}

/// Whether `USDLClient::Tick` replaces the current repaint victim with
/// `candidate`. An ineligible candidate never replaces. An eligible one replaces
/// when there is no victim yet, or when the victim's time is strictly greater
/// (`best_minus_candidate > 0`); equal times keep the earlier viewport.
pub fn repaint_replaces_best(has_best: bool, candidate: RepaintCandidate) -> bool {
    if !(candidate.realtime && candidate.size_x != 0 && candidate.size_y != 0) {
        return false;
    }
    !has_best || candidate.best_minus_candidate > 0.0
}

#[cfg(test)]
mod tests;
