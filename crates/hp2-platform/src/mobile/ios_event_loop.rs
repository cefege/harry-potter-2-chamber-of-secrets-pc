//! iOS stand-in for `native_window::pump_events` (a child module of `native_window`).
//!
//! winit 0.30 offers iOS only the callback-driven `EventLoop::run_app`, which enters
//! `UIApplicationMain` and never returns; `pump_events` does not exist there. The engine's
//! main loop is a blocking pull loop (`hp2_launcher::main_loop::run_native` →
//! `Scope::NativeFrame` → `request_frame` → `pump_events` → frame callback). The browser
//! build solves the same inversion by booting synchronously, keeping the engine in a
//! thread-local session and letting the host call one tick per frame (`hp2_web_frame`),
//! but it bypasses the launcher main loop entirely; the desktop game's loop state lives
//! in nested launcher scopes, so the same inversion on iOS means restructuring that loop
//! (see the `MOBILE:` note below) rather than a change confined to this crate.

use std::cell::Cell;

use super::{frame, LOOP, PUMPING};

/// Runs the pending frame callback once so the blocking main loop keeps ticking.
///
/// Same reentrancy rule as the desktop pump: nested calls return immediately.
// MOBILE: stub. No UIKit event is delivered (no touches, keys, resize, focus or
// lifecycle events) and windows created before `UIApplicationMain` runs are not
// valid UIKit windows. A real iOS loop needs one of:
//  (a) split `hp2_launcher::main_loop::run_native` into begin / one-frame step / end
//      phases and call `EventLoop::run_app` from `hp2-game` on iOS, running boot in the
//      first `resumed` and one step per `about_to_wait`/`RedrawRequested`, exactly as
//      the browser host calls `hp2_web_frame`; teardown moves to `exiting`; or
//  (b) run the unchanged blocking game loop on a second thread and let this function
//      drain a channel fed by `run_app` on the main thread, with window creation and
//      other UIKit calls marshalled to the main thread through an `EventLoopProxy`.
// (a) keeps all engine work on the main thread like every other target; (b) keeps the
// loop but breaks the single-thread assumptions of the engine and `native_window`.
pub fn pump_events() {
    if PUMPING.with(Cell::get) { return; }
    if LOOP.with(|slot| slot.borrow().is_none()) { return; }
    PUMPING.with(|p| p.set(true));
    frame();
    PUMPING.with(|p| p.set(false));
}
