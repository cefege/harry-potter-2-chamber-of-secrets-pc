//! Raw mouse reports from GameController; NSEvent supplies accelerated motion.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_game_controller::{GCMouse, GCMouseInput};
use std::ptr::NonNull;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

static ENABLED: AtomicBool = AtomicBool::new(false);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
struct MouseInput {
    profile: Retained<GCMouseInput>,
    motion: Arc<Mutex<(f64, f64)>>,
}

thread_local! {
    static INPUTS: std::cell::RefCell<Vec<MouseInput>> = const { std::cell::RefCell::new(Vec::new()) };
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
                unsafe { mouse.mouseInput() }.is_some_and(|input| std::ptr::eq(&*old.profile, &*input))
            });
            if !present {
                unsafe { old.profile.setMouseMovedHandler(std::ptr::null_mut()) };
            }
            present
        });
        for index in 0..mice.len() {
            let mouse = mice.objectAtIndex(index);
            if let Some(input) = unsafe { mouse.mouseInput() } {
                if inputs.iter().any(|old| std::ptr::eq(&*old.profile, &*input)) {
                    continue;
                }
                let motion = Arc::new(Mutex::new((0.0, 0.0)));
                let callback_motion = Arc::clone(&motion);
                let handler = RcBlock::new(move |_: NonNull<GCMouseInput>, dx: f32, dy: f32| {
                    if ENABLED.load(Ordering::Acquire) {
                        let mut motion = callback_motion.lock().unwrap_or_else(|e| e.into_inner());
                        if !ENABLED.load(Ordering::Acquire) {
                            return;
                        }
                        motion.0 += f64::from(dx);
                        // GameController uses positive up, AppKit uses positive down.
                        motion.1 -= f64::from(dy);
                    }
                });
                unsafe { input.setMouseMovedHandler(RcBlock::as_ptr(&handler)) };
                inputs.push(MouseInput { profile: input, motion });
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
    if !focused {
        discard();
    }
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
    // Removed devices no longer contribute, even if a queued callback still
    // owns their motion buffer. Motion from other mice stays intact.
    Ok(INPUTS.with(|inputs| {
        inputs.borrow().iter().fold((0.0, 0.0), |(x, y), mouse| {
            let mut motion = mouse.motion.lock().unwrap_or_else(|e| e.into_inner());
            let (dx, dy) = std::mem::take(&mut *motion);
            (x + dx, y + dy)
        })
    }))
}

pub(super) fn discard() {
    INPUTS.with(|inputs| {
        for mouse in inputs.borrow().iter() {
            *mouse.motion.lock().unwrap_or_else(|e| e.into_inner()) = (0.0, 0.0);
        }
    });
}

pub(super) fn stop() {
    ENABLED.store(false, Ordering::Release);
    AVAILABLE.store(false, Ordering::Release);
    INPUTS.with(|inputs| {
        for input in inputs.borrow_mut().drain(..) {
            unsafe { input.profile.setMouseMovedHandler(std::ptr::null_mut()) };
        }
    });
}
