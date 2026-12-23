//! System clipboard access for the client.
//!
//! Keep the clipboard alive on the calling thread: on Linux the application
//! owns the selection until its last clipboard instance is dropped.

#[cfg(not(target_family = "wasm"))]
use std::cell::RefCell;

#[cfg(not(target_family = "wasm"))]
thread_local! {
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

#[cfg(not(target_family = "wasm"))]
fn with_clipboard<T>(operation: impl FnOnce(&mut arboard::Clipboard) -> T) -> Option<T> {
    CLIPBOARD.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = arboard::Clipboard::new().ok();
        }
        slot.as_mut().map(operation)
    })
}

/// Returns nonempty clipboard text, or `None` when it is unavailable.
pub fn get_clipboard_text() -> Option<String> {
    #[cfg(target_family = "wasm")]
    return None;
    #[cfg(not(target_family = "wasm"))]
    with_clipboard(|clipboard| clipboard.get_text().ok())
        .flatten()
        .filter(|text| !text.is_empty())
}

/// Sets clipboard text and reports whether the operating system accepted it.
pub fn set_clipboard_text(text: &str) -> bool {
    if text.contains('\0') {
        return false;
    }
    // Browser clipboard access is asynchronous and cannot satisfy this API.
    #[cfg(target_family = "wasm")]
    return false;
    #[cfg(not(target_family = "wasm"))]
    with_clipboard(|clipboard| clipboard.set_text(text).is_ok()).unwrap_or(false)
}
