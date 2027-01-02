//! Mouse state and capture driven by native winit events.

/// `SDL_BUTTON_LMASK`/`MMASK`/`RMASK` (`SDL_mouse.h`:
/// `SDL_BUTTON(X) = 1 << (X-1)`, `SDL_BUTTON_LEFT=1`, `_MIDDLE=2`,
/// `_RIGHT=3`), confirmed against the pinned SDL2 headers.
mod sdl_button {
    pub const LMASK: u32 = 1 << 0;
    pub const MMASK: u32 = 1 << 1;
    pub const RMASK: u32 = 1 << 2;
}

/// `MOUSE_Left`/`Right`/`Middle` (`Engine/Inc/UnCamera.h:194-196`).
mod mouse {
    pub const LEFT: u32 = 0x0001;
    pub const RIGHT: u32 = 0x0002;
    pub const MIDDLE: u32 = 0x0004;
}

/// Replaces `ButtonsFromSdlState` (`SDLViewport.cpp:46-53`). Pure bit
/// translation, no FFI dependency.
pub fn buttons_from_sdl_state(state: u32) -> u32 {
    let mut buttons = 0;
    if state & sdl_button::LMASK != 0 {
        buttons |= mouse::LEFT;
    }
    if state & sdl_button::RMASK != 0 {
        buttons |= mouse::RIGHT;
    }
    if state & sdl_button::MMASK != 0 {
        buttons |= mouse::MIDDLE;
    }
    buttons
}

#[cfg(feature = "native-window")]
#[derive(Default)]
struct MouseState {
    x: f64,
    y: f64,
    buttons: u32,
    raw_x: f64,
    raw_y: f64,
    accelerated_x: f64,
    accelerated_y: f64,
    captured: usize,
    focused: bool,
    error: Option<String>,
    #[cfg(windows)]
    windows_motion: std::collections::HashMap<winit::event::DeviceId, (f64, f64)>,
}
#[cfg(feature = "native-window")]
thread_local! { static STATE: std::cell::RefCell<MouseState> = std::cell::RefCell::new(MouseState::default()); }

#[cfg(all(feature = "native-window", target_os = "linux"))]
enum RelativeBackend {
    // Boxed: the X11 state is about 6 KiB and the Wayland state about 250 bytes.
    X11(Box<crate::native_mouse_x11::Mouse>),
    Wayland(Box<crate::native_mouse_wayland::Mouse>),
}
#[cfg(all(feature = "native-window", target_os = "linux"))]
thread_local! { static RELATIVE: std::cell::RefCell<Option<RelativeBackend>> = const { std::cell::RefCell::new(None) }; }

#[cfg(feature = "native-window")]
fn start_relative(window: std::sync::Arc<winit::window::Window>) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        let backend = match window.display_handle().map_err(|e| e.to_string())?.as_raw() {
            RawDisplayHandle::Xlib(display) => {
                let display = display.display.ok_or("X11 display unavailable")?;
                RelativeBackend::X11(Box::new(crate::native_mouse_x11::Mouse::new(display.as_ptr())?))
            }
            RawDisplayHandle::Wayland(_) => {
                RelativeBackend::Wayland(Box::new(crate::native_mouse_wayland::Mouse::new(window)?))
            }
            _ => return Err("unsupported display for relative mouse".into()),
        };
        RELATIVE.with(|slot| *slot.borrow_mut() = Some(backend));
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        crate::native_mouse_macos::start()
    }
    #[cfg(windows)]
    {
        let _ = window;
        Ok(())
    }
    // MOBILE: phones have no pointer to capture; relative samples stay zero until touch
    // look input is mapped in `input_pump`.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = window;
        Ok(())
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        windows
    )))]
    {
        let _ = window;
        Err("relative mouse input is unsupported on this platform".into())
    }
}

/// Phones cannot lock or confine a cursor (winit reports `NotSupported`); capture there
/// only records the captured window.
#[cfg(feature = "native-window")]
const NO_CURSOR_GRAB: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// One relative-motion sample: `(raw delta, accelerated delta)` in pixels.
#[cfg(feature = "native-window")]
pub(crate) type RelativeSample = ((f64, f64), (f64, f64));

#[cfg(feature = "native-window")]
fn sample_relative() -> Result<RelativeSample, String> {
    #[cfg(target_os = "linux")]
    {
        RELATIVE.with(|slot| match slot.borrow_mut().as_mut() {
            Some(RelativeBackend::X11(mouse)) => Ok(mouse.sample()),
            Some(RelativeBackend::Wayland(mouse)) => mouse.sample(),
            None => Ok(((0.0, 0.0), (0.0, 0.0))),
        })
    }
    #[cfg(target_os = "macos")]
    {
        Ok((crate::native_mouse_macos::sample()?, (0.0, 0.0)))
    }
    #[cfg(windows)]
    {
        let motion = STATE.with(|state| {
            state
                .borrow_mut()
                .windows_motion
                .drain()
                .fold((0.0, 0.0), |(x, y), (_, (dx, dy))| (x + dx, y + dy))
        });
        // A grabbed Win32 cursor is pinned to one point, so it cannot provide
        // an independent accelerated position delta.
        Ok((motion, motion))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Ok(((0.0, 0.0), (0.0, 0.0)))
    }
}

#[cfg(feature = "native-window")]
fn stop_relative() {
    #[cfg(target_os = "linux")]
    RELATIVE.with(|slot| {
        slot.borrow_mut().take();
    });
    #[cfg(target_os = "macos")]
    crate::native_mouse_macos::stop();
    #[cfg(windows)]
    STATE.with(|state| state.borrow_mut().windows_motion.clear());
}
/// Release native input resources before the captured window is destroyed.
#[cfg(feature = "native-window")]
pub(crate) fn window_removed(handle: *mut std::ffi::c_void) {
    let captured = STATE.with(|state| {
        let mut state = state.borrow_mut();
        if handle.is_null() || state.captured == handle as usize {
            let captured = state.captured;
            *state = MouseState::default();
            captured
        } else {
            0
        }
    });
    if captured == 0 {
        return;
    }
    if let Some(window) = crate::native_window::window(captured as *mut _) {
        if let Err(error) = window.set_cursor_grab(winit::window::CursorGrabMode::None) {
            crate::native_window::set_error(&error.to_string());
        }
        window.set_cursor_visible(true);
    }
    stop_relative();
}

/// Clear both streams at the exact point the user's raw-input preference changes.
#[cfg(feature = "native-window")]
pub fn raw_mouse_changed() {
    let active = STATE.with(|state| state.borrow().captured != 0);
    let result = if active { sample_relative() } else { Ok(((0.0, 0.0), (0.0, 0.0))) };
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.raw_x = 0.0;
        state.raw_y = 0.0;
        state.accelerated_x = 0.0;
        state.accelerated_y = 0.0;
        if let Err(error) = result {
            state.error = Some(error);
        }
    });
}

#[cfg(feature = "native-window")]
pub fn note_event(event: &winit::event::Event<()>) {
    #[cfg(any(target_os = "macos", windows))]
    use winit::event::DeviceEvent;
    use winit::event::{ElementState, Event, MouseButton, WindowEvent};
    match event {
        #[cfg(target_os = "macos")]
        Event::DeviceEvent { event: DeviceEvent::MouseMotion { delta }, .. } => STATE.with(|state| {
            let mut state = state.borrow_mut();
            if state.captured != 0 && state.focused {
                state.accelerated_x += delta.0;
                state.accelerated_y += delta.1;
            }
        }),
        #[cfg(windows)]
        Event::DeviceEvent { device_id, event: DeviceEvent::MouseMotion { delta } } => STATE.with(|state| {
            let mut state = state.borrow_mut();
            if state.captured != 0 && state.focused {
                let motion = state.windows_motion.entry(*device_id).or_default();
                motion.0 += delta.0;
                motion.1 += delta.1;
            }
        }),
        #[cfg(windows)]
        Event::DeviceEvent { device_id, event: DeviceEvent::Removed } => STATE.with(|state| {
            state.borrow_mut().windows_motion.remove(device_id);
        }),
        Event::WindowEvent { window_id, event: WindowEvent::CursorMoved { position, .. } } => {
            let handle = crate::native_window::handle_for_id(*window_id);
            let scale = crate::native_window::window(handle).map_or(1.0, |window| window.scale_factor());
            STATE.with(|state| {
                let mut state = state.borrow_mut();
                state.x = position.x / scale;
                state.y = position.y / scale;
            });
        }
        Event::WindowEvent { event: WindowEvent::MouseInput { state, button, .. }, .. } => {
            let mask = match button {
                MouseButton::Left => 1,
                MouseButton::Middle => 2,
                MouseButton::Right => 4,
                _ => 0,
            };
            STATE.with(|mouse| {
                let mut mouse = mouse.borrow_mut();
                if *state == ElementState::Pressed {
                    mouse.buttons |= mask;
                } else {
                    mouse.buttons &= !mask;
                }
            });
        }
        Event::WindowEvent { window_id, event: WindowEvent::CursorEntered { .. } } => {
            let handle = crate::native_window::handle_for_id(*window_id);
            crate::native_window::update_flags(handle, 0, 0x400);
        }
        Event::WindowEvent { window_id, event: WindowEvent::CursorLeft { .. } } => {
            let handle = crate::native_window::handle_for_id(*window_id);
            crate::native_window::update_flags(handle, 0x400, 0);
        }
        Event::WindowEvent { window_id, event: WindowEvent::Focused(focused) } => {
            let handle = crate::native_window::handle_for_id(*window_id) as usize;
            let captured = STATE.with(|state| {
                let mut state = state.borrow_mut();
                if !focused {
                    state.buttons = 0;
                }
                if state.captured == handle && handle != 0 {
                    state.focused = *focused;
                    true
                } else {
                    false
                }
            });
            if captured {
                #[cfg(target_os = "macos")]
                if !*focused {
                    crate::native_mouse_macos::set_focused(false);
                }
                raw_mouse_changed();
                #[cfg(target_os = "macos")]
                if *focused {
                    crate::native_mouse_macos::set_focused(true);
                }
            }
        }
        _ => {}
    }
}

#[cfg(feature = "native-window")]
pub fn get_viewport_button_flags() -> u32 {
    if crate::input_pump::deterministic_verification() {
        return 0;
    }
    STATE.with(|state| buttons_from_sdl_state(state.borrow().buttons))
}
#[cfg(feature = "native-window")]
pub fn get_relative_mouse_state() -> Result<(i32, i32), String> {
    let active = STATE.with(|state| {
        let state = state.borrow();
        state.captured != 0 && state.focused
    });
    let (raw, accelerated) = if active { sample_relative()? } else { ((0.0, 0.0), (0.0, 0.0)) };
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        state.raw_x += raw.0;
        state.raw_y += raw.1;
        state.accelerated_x += accelerated.0;
        state.accelerated_y += accelerated.1;
        let MouseState { raw_x, raw_y, accelerated_x, accelerated_y, .. } = &mut *state;
        let (x, y) =
            if crate::input_options::raw_mouse() { (raw_x, raw_y) } else { (accelerated_x, accelerated_y) };
        let result = (*x as i32, *y as i32);
        *x -= result.0 as f64;
        *y -= result.1 as f64;
        Ok(result)
    })
}
#[cfg(feature = "native-window")]
pub fn get_mouse_state(scale_x: f32, scale_y: f32) -> (f32, f32, u32) {
    if crate::input_pump::deterministic_verification() {
        return (0.0, 0.0, 0);
    }
    STATE.with(|state| {
        let state = state.borrow();
        (state.x as f32 * scale_x, state.y as f32 * scale_y, buttons_from_sdl_state(state.buttons))
    })
}

#[cfg(any(test, feature = "native-window"))]
trait CaptureBackend {
    fn pump_events(&mut self);
    fn set_grab(&mut self, capture: bool) -> Result<(), String>;
    fn discard_relative(&mut self) -> Result<(), String>;
    fn set_cursor(&mut self, capture: bool);
}

#[cfg(any(test, feature = "native-window"))]
fn capture_transition<B: CaptureBackend>(
    backend: &mut B,
    capture: bool,
    grabbed: bool,
    verification: bool,
    replay: bool,
) -> Result<(bool, bool), String> {
    if verification || capture == grabbed {
        return Ok((if verification { capture } else { grabbed }, !capture));
    }
    if capture && !replay {
        backend.pump_events();
    }
    backend.set_grab(capture)?;
    if capture
        && !replay
        && let Err(error) = backend.discard_relative()
    {
        let _ = backend.set_grab(false);
        return Err(error);
    }
    backend.set_cursor(capture);
    Ok((capture, !capture))
}

/// Applies a mouse-capture transition to a native window, using the global
/// deterministic-verification setting.
///
/// # Safety
/// Same contract as [`update_mouse_grab_state_with`]. `window` is only used as a
/// lookup key and never dereferenced; the function is `unsafe` to match the
/// raw-handle window API.
#[cfg(feature = "native-window")]
pub unsafe fn update_mouse_grab_state(
    window: *mut crate::window_lifecycle::NativeWindow,
    capture: bool,
    grabbed: bool,
) -> Result<(bool, bool), String> {
    unsafe {
        update_mouse_grab_state_with(
            window,
            capture,
            grabbed,
            crate::input_pump::deterministic_verification(),
        )
    }
}

/// Applies a mouse-capture transition to a native window and returns the
/// updated grab-state pair.
///
/// # Safety
/// Must run on the thread that owns the native event loop. `window` should be a
/// handle registered with `native_window`; it is only used as a lookup key and
/// recorded as the captured window, never dereferenced, so no memory-safety
/// precondition applies beyond the raw-handle API convention.
#[cfg(feature = "native-window")]
pub unsafe fn update_mouse_grab_state_with(
    window: *mut crate::window_lifecycle::NativeWindow,
    capture: bool,
    grabbed: bool,
    verification: bool,
) -> Result<(bool, bool), String> {
    struct NativeCapture(*mut crate::window_lifecycle::NativeWindow);
    impl CaptureBackend for NativeCapture {
        fn pump_events(&mut self) {
            crate::native_window::pump_events();
        }
        fn set_grab(&mut self, capture: bool) -> Result<(), String> {
            use winit::window::CursorGrabMode;
            let window = crate::native_window::window(self.0.cast()).ok_or("native window is unavailable")?;
            if capture {
                start_relative(window.clone())?;
                if !NO_CURSOR_GRAB
                    && let Err(locked) = window.set_cursor_grab(CursorGrabMode::Locked)
                    && let Err(confined) = window.set_cursor_grab(CursorGrabMode::Confined)
                {
                    stop_relative();
                    return Err(format!("could not capture mouse: {locked}; {confined}"));
                }
                let focused = window.has_focus();
                STATE.with(|state| {
                    let mut state = state.borrow_mut();
                    state.captured = self.0 as usize;
                    state.focused = focused;
                });
                #[cfg(target_os = "macos")]
                crate::native_mouse_macos::set_focused(focused);
            } else {
                if !NO_CURSOR_GRAB {
                    window.set_cursor_grab(CursorGrabMode::None).map_err(|e| e.to_string())?;
                }
                STATE.with(|state| {
                    let mut state = state.borrow_mut();
                    state.captured = 0;
                    state.focused = false;
                    state.raw_x = 0.0;
                    state.raw_y = 0.0;
                    state.accelerated_x = 0.0;
                    state.accelerated_y = 0.0;
                });
                stop_relative();
            }
            Ok(())
        }
        fn discard_relative(&mut self) -> Result<(), String> {
            raw_mouse_changed();
            STATE.with(|state| match state.borrow_mut().error.take() {
                Some(error) => Err(error),
                None => Ok(()),
            })
        }
        fn set_cursor(&mut self, capture: bool) {
            if let Some(window) = crate::native_window::window(self.0.cast()) {
                window.set_cursor_visible(!capture);
            }
        }
    }
    let verification = verification || crate::background_mode();
    let replay = !verification && crate::input_pump::input_replaying();
    capture_transition(&mut NativeCapture(window), capture, grabbed, verification, replay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockCapture {
        calls: Vec<&'static str>,
        accumulated: (i32, i32),
        pending: (i32, i32),
        fail_discard: bool,
    }
    impl CaptureBackend for MockCapture {
        fn pump_events(&mut self) {
            self.calls.push("pump");
            self.accumulated.0 += self.pending.0;
            self.accumulated.1 += self.pending.1;
            self.pending = (0, 0);
        }
        fn set_grab(&mut self, capture: bool) -> Result<(), String> {
            self.calls.push(if capture { "grab" } else { "ungrab" });
            Ok(())
        }
        fn discard_relative(&mut self) -> Result<(), String> {
            self.calls.push("discard");
            if self.fail_discard {
                return Err("relative input failed".into());
            }
            self.accumulated = (0, 0);
            Ok(())
        }
        fn set_cursor(&mut self, capture: bool) {
            self.calls.push(if capture { "hide" } else { "show" });
        }
    }

    #[test]
    fn mouse_state_recapture_discards_menu_and_pending_motion_only() {
        let mut host = MockCapture { accumulated: (17, -4), pending: (9, 2), ..Default::default() };
        assert_eq!(capture_transition(&mut host, true, false, false, false), Ok((true, false)));
        assert_eq!(host.calls, ["pump", "grab", "discard", "hide"]);
        assert_eq!(host.accumulated, (0, 0));
        // The next real movement is retained, including across a repeated request.
        host.accumulated = (3, -2);
        host.calls.clear();
        assert_eq!(capture_transition(&mut host, true, true, false, false), Ok((true, false)));
        assert_eq!(host.accumulated, (3, -2));
        assert!(host.calls.is_empty());
    }

    #[test]
    fn mouse_state_release_replay_and_verification_do_not_sample() {
        let mut host = MockCapture { accumulated: (7, 8), ..Default::default() };
        assert_eq!(capture_transition(&mut host, false, true, false, false), Ok((false, true)));
        assert_eq!(host.calls, ["ungrab", "show"]);
        host.calls.clear();
        assert_eq!(capture_transition(&mut host, true, false, false, true), Ok((true, false)));
        assert_eq!(host.calls, ["grab", "hide"]);
        assert_eq!(host.accumulated, (7, 8));
        host.calls.clear();
        assert_eq!(capture_transition(&mut host, true, false, true, false), Ok((true, false)));
        assert!(host.calls.is_empty());
    }

    #[test]
    fn mouse_capture_rolls_back_on_relative_input_failure() {
        let mut host = MockCapture { fail_discard: true, ..Default::default() };
        assert_eq!(
            capture_transition(&mut host, true, false, false, false),
            Err("relative input failed".into())
        );
        assert_eq!(host.calls, ["pump", "grab", "discard", "ungrab"]);
    }

    /// Mirrors the real `ButtonsFromSdlState`'s three `if` checks.
    #[test]
    fn buttons_from_sdl_state_translates_each_mask_independently() {
        assert_eq!(buttons_from_sdl_state(0), 0);
        assert_eq!(buttons_from_sdl_state(sdl_button::LMASK), mouse::LEFT);
        assert_eq!(buttons_from_sdl_state(sdl_button::RMASK), mouse::RIGHT);
        assert_eq!(buttons_from_sdl_state(sdl_button::MMASK), mouse::MIDDLE);
        assert_eq!(
            buttons_from_sdl_state(sdl_button::LMASK | sdl_button::RMASK | sdl_button::MMASK),
            mouse::LEFT | mouse::RIGHT | mouse::MIDDLE
        );
        // A bit the real C++ doesn't check (e.g. SDL_BUTTON_X1MASK) is
        // ignored, not reflected into the result.
        assert_eq!(buttons_from_sdl_state(1 << 3), 0);
    }
}
