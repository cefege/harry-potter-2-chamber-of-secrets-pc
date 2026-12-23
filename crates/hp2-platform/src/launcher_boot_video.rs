//! Main-thread lifetime of the shared native window event loop.

use std::cell::RefCell;

thread_local! {
    static LAST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Initialize the event loop before creating the splash or game window.
#[cfg(feature = "native-window")]
pub fn init_video_and_joystick() -> i32 {
    match crate::native_window::initialize() {
        Ok(()) => {
            LAST_ERROR.with(|error| *error.borrow_mut() = None);
            0
        }
        Err(error) => {
            LAST_ERROR.with(|slot| *slot.borrow_mut() = Some(error));
            -1
        }
    }
}

/// Return the most recent initialization failure on this thread.
#[cfg(feature = "native-window")]
pub fn last_error() -> String {
    LAST_ERROR.with(|error| error.borrow().clone().unwrap_or_default())
}

/// Release windows and the event loop after engine teardown.
#[cfg(feature = "native-window")]
pub fn quit() {
    crate::native_window::shutdown();
}
