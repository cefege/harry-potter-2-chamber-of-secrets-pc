//! Synchronous system message dialogs used by the launcher and error paths.

#[cfg(feature = "native-window")]
pub fn show_simple_error(title: &[u8], message: &[u8]) {
    let _ = show_error(title, message);
}

/// Shows an error and reports whether the system dialog was actually shown.
#[cfg(feature = "native-window")]
pub fn show_error(title: &[u8], message: &[u8]) -> bool {
    let (Ok(title), Ok(message)) = (std::str::from_utf8(title), std::str::from_utf8(message)) else {
        return false;
    };
    dialog(title, message, &["OK"], 0, true).is_some()
}

/// On dialog failure the original confirmation path answers Yes.
#[cfg(feature = "native-window")]
pub fn confirm_yes_no(message: &[u8]) -> bool {
    let Ok(message) = std::str::from_utf8(message) else { return true };
    dialog("Confirmation", message, &["Yes", "No"], 0, false).unwrap_or(0) == 0
}

/// Return the selected button, or None when the dialog cannot be shown.
#[cfg(feature = "native-window")]
pub fn choose(title: &str, message: &str, buttons: &[&str], cancel: usize) -> Option<usize> {
    dialog(title, message, buttons, cancel, false)
}

#[cfg(all(feature = "native-window", any(target_os = "ios", target_os = "android")))]
use crate::mobile::message_box::dialog;

#[cfg(all(feature = "native-window", target_os = "macos"))]
fn dialog(title: &str, message: &str, buttons: &[&str], cancel: usize, error: bool) -> Option<usize> {
    use std::ffi::{CString, c_void};
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}
    use crate::objc_runtime::{msg_send_fn, objc_getClass, sel_registerName};
    if buttons.is_empty() || cancel >= buttons.len() {
        return None;
    }
    let title = CString::new(title).ok()?;
    let message = CString::new(message).ok()?;
    let buttons = buttons.iter().map(|s| CString::new(*s)).collect::<Result<Vec<_>, _>>().ok()?;
    // SAFETY: AppKit is called on the window thread; selectors match these
    // Objective-C signatures. The alert retains each autoreleased string.
    unsafe {
        let send0: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void = msg_send_fn();
        let send_void0: unsafe extern "C" fn(*mut c_void, *const c_void) = msg_send_fn();
        let send1: unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void) -> *mut c_void =
            msg_send_fn();
        let send_void1: unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void) = msg_send_fn();
        let send_integer: unsafe extern "C" fn(*mut c_void, *const c_void) -> isize = msg_send_fn();
        let send_set_integer: unsafe extern "C" fn(*mut c_void, *const c_void, isize) = msg_send_fn();
        let send_cstr: unsafe extern "C" fn(*mut c_void, *const c_void, *const libc::c_char) -> *mut c_void =
            msg_send_fn();
        let selector = |name: &std::ffi::CStr| sel_registerName(name.as_ptr()).cast_const();
        let string_class = objc_getClass(c"NSString".as_ptr());
        let string = |text: &std::ffi::CStr| {
            send_cstr(string_class, selector(c"stringWithUTF8String:"), text.as_ptr())
        };
        let class = objc_getClass(c"NSAlert".as_ptr());
        if class.is_null() || string_class.is_null() {
            return None;
        }
        let alert = send0(class, selector(c"new"));
        if alert.is_null() {
            return None;
        }
        send_void1(alert, selector(c"setMessageText:"), string(&title));
        send_void1(alert, selector(c"setInformativeText:"), string(&message));
        send_set_integer(alert, selector(c"setAlertStyle:"), if error { 2 } else { 1 });
        for (index, text) in buttons.iter().enumerate() {
            let button = send1(alert, selector(c"addButtonWithTitle:"), string(text));
            if index == cancel && index != 0 && !button.is_null() {
                send_void1(button, selector(c"setKeyEquivalent:"), string(c"\x1b"));
            }
        }
        let response = send_integer(alert, selector(c"runModal"));
        send_void0(alert, selector(c"release"));
        usize::try_from(response - 1000).ok().filter(|index| *index < buttons.len())
    }
}

#[cfg(all(feature = "native-window", target_os = "linux"))]
fn dialog(title: &str, message: &str, buttons: &[&str], cancel: usize, error: bool) -> Option<usize> {
    use std::ffi::{CString, c_char, c_int, c_void};
    #[link(name = "gtk-3")]
    unsafe extern "C" {
        fn gtk_init_check(argc: *mut c_int, argv: *mut *mut *mut c_char) -> c_int;
        fn gtk_message_dialog_new(
            parent: *mut c_void,
            flags: c_int,
            kind: c_int,
            buttons: c_int,
            format: *const c_char,
            ...
        ) -> *mut c_void;
        fn gtk_window_set_title(window: *mut c_void, title: *const c_char);
        fn gtk_dialog_add_button(dialog: *mut c_void, text: *const c_char, response: c_int) -> *mut c_void;
        fn gtk_dialog_set_default_response(dialog: *mut c_void, response: c_int);
        fn gtk_dialog_run(dialog: *mut c_void) -> c_int;
        fn gtk_widget_destroy(widget: *mut c_void);
    }
    if buttons.is_empty() || cancel >= buttons.len() || buttons.len() > c_int::MAX as usize {
        return None;
    }
    let title = CString::new(title).ok()?;
    let message = CString::new(message).ok()?;
    let buttons = buttons.iter().map(|s| CString::new(*s)).collect::<Result<Vec<_>, _>>().ok()?;
    // SAFETY: GTK runs on the window thread, each string remains live for the
    // call, and the dialog is destroyed after its nested modal loop returns.
    unsafe {
        if gtk_init_check(std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
            return None;
        }
        let dialog = gtk_message_dialog_new(
            std::ptr::null_mut(),
            0,
            if error { 3 } else { 0 },
            0,
            c"%s".as_ptr(),
            message.as_ptr(),
        );
        if dialog.is_null() {
            return None;
        }
        gtk_window_set_title(dialog, title.as_ptr());
        for (index, button) in buttons.iter().enumerate() {
            gtk_dialog_add_button(dialog, button.as_ptr(), index as c_int);
        }
        gtk_dialog_set_default_response(dialog, 0);
        let response = gtk_dialog_run(dialog);
        gtk_widget_destroy(dialog);
        if response == -4 || response == -6 {
            return Some(cancel);
        }
        usize::try_from(response).ok().filter(|index| *index < buttons.len())
    }
}

#[cfg(all(feature = "native-window", windows))]
fn dialog(title: &str, message: &str, buttons: &[&str], cancel: usize, error: bool) -> Option<usize> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            owner: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            flags: u32,
        ) -> i32;
    }

    const MB_OK: u32 = 0;
    const MB_YESNO: u32 = 4;
    const MB_ICONERROR: u32 = 0x10;
    const IDOK: i32 = 1;
    const IDYES: i32 = 6;
    const IDNO: i32 = 7;
    let mode = match buttons {
        ["OK"] => MB_OK,
        ["Yes", "No"] => MB_YESNO,
        // Other button sets need a task dialog (Common Controls 6; None without it).
        _ => return crate::task_dialog::choose(title, message, buttons, cancel, error),
    };
    if cancel >= buttons.len() || title.contains('\0') || message.contains('\0') {
        return None;
    }
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let message: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let flags = mode | if error { MB_ICONERROR } else { 0 };
    // SAFETY: Both UTF-16 strings are terminated and remain valid until the
    // synchronous call returns. A null owner is valid for startup dialogs.
    match unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), flags) } {
        IDOK if mode == MB_OK => Some(0),
        IDYES if mode == MB_YESNO => Some(0),
        IDNO if mode == MB_YESNO => Some(1),
        _ => None,
    }
}
