//! Raw mouse reports from GameController; NSEvent supplies accelerated motion.

use std::ptr::NonNull;
use std::sync::{atomic::{AtomicBool, Ordering}, Mutex};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_game_controller::{GCMouse, GCMouseInput};

static ENABLED: AtomicBool = AtomicBool::new(false);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static MOTION: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));

thread_local! {
    static INPUTS: std::cell::RefCell<Vec<Retained<GCMouseInput>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn refresh() {
    // GCMouse returns a snapshot, so keeping the profiles retained also makes
    // disconnect cleanup safe while callbacks run on GameController's queue.
    let mice = unsafe { GCMouse::mice() };
    INPUTS.with(|inputs| {
        let mut inputs = inputs.borrow_mut();
        inputs.retain(|old| {
            let present = (0..mice.len()).any(|index| {
                let mouse = mice.objectAtIndex(index);
                unsafe { mouse.mouseInput() }.is_some_and(|input| std::ptr::eq(&**old, &*input))
            });
            if !present { unsafe { old.setMouseMovedHandler(std::ptr::null_mut()) }; }
            present
        });
        for index in 0..mice.len() {
            let mouse = mice.objectAtIndex(index);
            if let Some(input) = unsafe { mouse.mouseInput() } {
                if inputs.iter().any(|old| std::ptr::eq(&**old, &*input)) { continue; }
                let handler = RcBlock::new(|_: NonNull<GCMouseInput>, dx: f32, dy: f32| {
                    if ENABLED.load(Ordering::Acquire) {
                        let mut motion = MOTION.lock().unwrap_or_else(|e| e.into_inner());
                        if !ENABLED.load(Ordering::Acquire) { return; }
                        motion.0 += f64::from(dx);
                        // GameController uses positive up, AppKit uses positive down.
                        motion.1 -= f64::from(dy);
                    }
                });
                unsafe { input.setMouseMovedHandler(RcBlock::as_ptr(&handler)) };
                inputs.push(input);
            }
        }
    });
}

pub(super) fn start() -> Result<(), String> {
    let available = AnyClass::get(c"GCMouse").is_some();
    AVAILABLE.store(available, Ordering::Release);
    if !available {
        return if crate::input_options::raw_mouse() {
            Err("raw mouse input requires macOS 11 or newer".into())
        } else {
            Ok(())
        };
    }
    discard();
    ENABLED.store(true, Ordering::Release);
    refresh();
    Ok(())
}

pub(super) fn set_focused(focused: bool) {
    ENABLED.store(focused && AVAILABLE.load(Ordering::Acquire), Ordering::Release);
    if !focused { discard(); }
}

pub(super) fn sample() -> Result<(f64, f64), String> {
    if !AVAILABLE.load(Ordering::Acquire) {
        return if crate::input_options::raw_mouse() {
            Err("raw mouse input requires macOS 11 or newer".into())
        } else {
            Ok((0.0, 0.0))
        };
    }
    refresh();
    let mut motion = MOTION.lock().unwrap_or_else(|e| e.into_inner());
    Ok(std::mem::take(&mut *motion))
}

pub(super) fn discard() {
    *MOTION.lock().unwrap_or_else(|e| e.into_inner()) = (0.0, 0.0);
}

pub(super) fn stop() {
    ENABLED.store(false, Ordering::Release);
    AVAILABLE.store(false, Ordering::Release);
    INPUTS.with(|inputs| {
        for input in inputs.borrow_mut().drain(..) {
            unsafe { input.setMouseMovedHandler(std::ptr::null_mut()) };
        }
    });
    discard();
}
