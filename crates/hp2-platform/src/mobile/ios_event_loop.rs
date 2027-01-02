//! iOS event loop (a child module of `native_window`).
//!
//! winit 0.30 offers iOS only the callback-driven `EventLoop::run_app`, which enters
//! `UIApplicationMain` and never returns; `pump_events` does not exist there. The game
//! therefore inverts its blocking loop: [`run_app`] owns winit's `ApplicationHandler`
//! and calls an [`AppLifecycle`] (implemented by `hp2-game`) to boot on the first
//! `resumed`, run one main-loop step per `about_to_wait` and tear down at the end.
//!
//! Events keep the desktop delivery path. Every event `run_app` hands over is queued;
//! [`pump_events`], which the game's step reaches through `request_frame` exactly as
//! on desktop, replays the queue through the same `deliver` function the desktop pump
//! uses, so the registry, mouse state, the game's event bridge and the frame callback
//! see the same events in the same order and at the same point of the frame (inside
//! the NativeFrame scope and its menu-input scope).
//!
//! Why `about_to_wait`: the desktop step pumps with a zero timeout, and one such pump
//! delivers `NewEvents`, the pending window/device events, `RedrawRequested` (which
//! runs the game tick for a visible frame window) and finally `AboutToWait` (which
//! runs it when the frame window is not visible). winit's iOS backend emits the same
//! sequence per run-loop iteration, ending with `about_to_wait`, so queuing
//! `AboutToWait` and stepping there replays one iteration in the desktop pump's
//! order. Stepping on `RedrawRequested` instead would tick before that iteration's
//! remaining events and never tick a hidden window.
//!
//! Difference from desktop: the desktop step requests a redraw and receives it in
//! the same pump; here it arrives in the next run-loop iteration, so the redraw a
//! step requests is consumed by the following step (the first step of a visible
//! window runs no tick).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, Event, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use super::{PUMPING, deliver};

thread_local! {
    /// The `ActiveEventLoop` of the `run_app` callback currently running, or null.
    static HANDLER_ACTIVE: Cell<*const ActiveEventLoop> = const { Cell::new(std::ptr::null()) };
    /// `initialize` ran inside `run_app` (the desktop equivalent is an owned loop).
    static INITIALIZED: Cell<bool> = const { Cell::new(false) };
    /// Events `run_app` delivered that no pump has replayed yet.
    static QUEUE: RefCell<VecDeque<Event<()>>> = const { RefCell::new(VecDeque::new()) };
}

/// Whether the game asked for another step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Continue,
    /// The game has finished its loop: [`AppLifecycle::finish`] runs next.
    Exit,
}

/// The game side of the iOS driver. Every method runs on the main thread inside a
/// `run_app` callback, so windows may be created and events pumped from it.
pub trait AppLifecycle {
    /// Boot and enter the main loop (first `resumed` only).
    fn start(&mut self) -> StepOutcome;
    /// One main-loop step (one `about_to_wait` while not suspended).
    fn step(&mut self) -> StepOutcome;
    /// The OS is terminating the app: make the next step return `Exit`.
    fn request_exit(&mut self);
    /// Tear down after `Exit`; returns the process exit code.
    fn finish(&mut self) -> i32;
}

pub fn is_initialized() -> bool {
    INITIALIZED.with(Cell::get) || PUMPING.with(Cell::get)
}

/// The desktop `initialize` builds the loop and pumps it once. Here the loop already
/// runs (`run_app`), so this marks it initialized and replays what it queued.
pub fn initialize() -> Result<(), String> {
    if is_initialized() {
        return Ok(());
    }
    if HANDLER_ACTIVE.with(Cell::get).is_null() {
        return Err("iOS windows need the running event loop: start the game through native_window::run_app"
            .to_owned());
    }
    INITIALIZED.with(|flag| flag.set(true));
    pump_events();
    Ok(())
}

pub(super) fn handler_active() -> *const ActiveEventLoop {
    HANDLER_ACTIVE.with(Cell::get)
}

/// Replays the queued events synchronously. Same reentrancy rule as the desktop pump:
/// nested calls return immediately. Outside a `run_app` callback there is no active
/// loop to hand to `deliver`, so nothing is replayed.
pub fn pump_events() {
    if PUMPING.with(Cell::get) {
        return;
    }
    let active = HANDLER_ACTIVE.with(Cell::get);
    if active.is_null() {
        return;
    }
    PUMPING.with(|p| p.set(true));
    // SAFETY: HANDLER_ACTIVE is set only while a run_app callback that received this
    // ActiveEventLoop is on the stack (see `Handler::with_active`).
    let active = unsafe { &*active };
    while let Some(event) = QUEUE.with(|queue| queue.borrow_mut().pop_front()) {
        deliver(event, active);
    }
    PUMPING.with(|p| p.set(false));
}

fn queue(event: Event<()>) {
    QUEUE.with(|queue| {
        let mut queue = queue.borrow_mut();
        // A run-loop iteration with nothing else in it adds only a NewEvents; keep the
        // latest so a suspended app's queue does not grow while nothing replays it.
        if matches!(event, Event::NewEvents(_)) && matches!(queue.back(), Some(Event::NewEvents(_))) {
            queue.pop_back();
        }
        queue.push_back(event);
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Launching,
    Running,
    Suspended,
    Finished,
}

struct Handler<A> {
    app: A,
    state: State,
}

impl<A: AppLifecycle> Handler<A> {
    fn with_active<R>(event_loop: &ActiveEventLoop, body: impl FnOnce() -> R) -> R {
        struct Restore(*const ActiveEventLoop);
        impl Drop for Restore {
            fn drop(&mut self) {
                HANDLER_ACTIVE.with(|slot| slot.set(self.0));
            }
        }
        let _restore = Restore(HANDLER_ACTIVE.with(|slot| slot.replace(event_loop)));
        body()
    }

    /// `run_app` never returns on iOS and `ActiveEventLoop::exit` is ignored there
    /// (winit logs "`ControlFlow::Exit` ignored on iOS"), so the game ends the process
    /// itself, exactly as the desktop `main` ends with `std::process::exit`.
    // MOBILE: Apple's guidelines discourage a programmatic quit; a shipping iOS build
    // should hide the in-game Quit action rather than rely on this.
    fn finish(&mut self, event_loop: &ActiveEventLoop) -> ! {
        self.state = State::Finished;
        let code = Self::with_active(event_loop, || self.app.finish());
        std::process::exit(code)
    }
}

impl<A: AppLifecycle> ApplicationHandler for Handler<A> {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        queue(Event::NewEvents(cause));
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        queue(Event::Resumed);
        match self.state {
            State::Launching => {
                // The desktop loop never waits between steps.
                event_loop.set_control_flow(ControlFlow::Poll);
                self.state = State::Running;
                if Self::with_active(event_loop, || self.app.start()) == StepOutcome::Exit {
                    self.finish(event_loop);
                }
            }
            State::Suspended => {
                // MOBILE: the surface may have been lost while in the background;
                // wgpu surface recreation (and audio session reactivation) on resume
                // is not implemented. The next step reconfigures only what the renderer
                // already handles on its own (resize/outdated surface).
                event_loop.set_control_flow(ControlFlow::Poll);
                self.state = State::Running;
            }
            State::Running | State::Finished => {}
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
        // MOBILE: a queued ScaleFactorChanged's inner_size_writer is replayed after
        // winit has read it back, so a size written by the engine is ignored.
        queue(Event::WindowEvent { window_id, event });
    }

    fn device_event(&mut self, _: &ActiveEventLoop, device_id: DeviceId, event: DeviceEvent) {
        queue(Event::DeviceEvent { device_id, event });
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.state != State::Running {
            return;
        }
        queue(Event::AboutToWait);
        if Self::with_active(event_loop, || self.app.step()) == StepOutcome::Exit {
            self.finish(event_loop);
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        queue(Event::Suspended);
        if self.state == State::Running {
            // No steps while inactive: the game is not ticked or drawn in the background.
            // MOBILE: the game is not told it is suspended beyond the queued Suspended
            // event it receives on resume; autosave-on-background is not implemented.
            self.state = State::Suspended;
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        queue(Event::LoopExiting);
        if matches!(self.state, State::Running | State::Suspended) {
            // Terminated by the OS (applicationWillTerminate): stop the loop the way a
            // desktop quit request does, then run the normal teardown.
            Self::with_active(event_loop, || {
                self.app.request_exit();
                while self.app.step() == StepOutcome::Continue {}
            });
            self.finish(event_loop);
        }
    }

    fn memory_warning(&mut self, _: &ActiveEventLoop) {
        queue(Event::MemoryWarning);
    }
}

/// Builds the event loop and hands the main thread to UIKit. On success this never
/// returns: the process ends in [`AppLifecycle::finish`]'s `std::process::exit`, or
/// when iOS kills it. The error is returned only when winit cannot start.
pub fn run_app(app: impl AppLifecycle) -> Result<std::convert::Infallible, String> {
    let event_loop = EventLoop::new().map_err(|error| error.to_string())?;
    let mut handler = Handler { app, state: State::Launching };
    match event_loop.run_app(&mut handler) {
        Ok(()) => Err("the iOS event loop returned".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}
