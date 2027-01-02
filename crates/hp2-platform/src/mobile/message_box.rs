//! System message dialogs on phones.

/// Returns `None`, the "dialog cannot be shown" result every caller already handles:
/// `show_error` reports false, `confirm_yes_no` answers Yes, `choose` returns `None`.
// MOBILE: a real dialog needs `UIAlertController` (iOS) or an `AlertDialog` through
// JNI (Android). Both are asynchronous and must be presented from the UI thread's
// run loop, so a blocking answer also needs the event-loop work in `native_window`.
pub(crate) fn dialog(
    _title: &str,
    _message: &str,
    _buttons: &[&str],
    _cancel: usize,
    _error: bool,
) -> Option<usize> {
    None
}
