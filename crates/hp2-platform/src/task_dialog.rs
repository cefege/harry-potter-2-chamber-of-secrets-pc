//! Windows task dialogs (Common Controls 6): a choice between arbitrary buttons and a
//! cancellable progress dialog, both without an owner window.
//!
//! `TaskDialogIndirect` exists only in Common Controls 6, which a process gets through its
//! manifest (`hp2_game_rust.exe` embeds one). The function is looked up at run time, so
//! executables without that manifest (tools, test binaries) still start; they get `None`
//! and callers fall back to `MessageBoxW` or to waiting without a dialog.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use windows::Win32::Foundation::{HWND, LPARAM, S_OK, WPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_ERROR_ICON, TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER,
    TDF_SHOW_MARQUEE_PROGRESS_BAR, TDM_CLICK_BUTTON, TDM_SET_PROGRESS_BAR_MARQUEE, TDN_CREATED,
    TDN_TIMER,
};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, SendMessageW};
use windows::core::{BOOL, HRESULT, HSTRING, PCWSTR, s, w};

type TaskDialogIndirect =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

/// Custom button IDs start here, clear of the predefined `IDOK`..`IDCONTINUE` range.
const FIRST_BUTTON: i32 = 100;

fn task_dialog_indirect() -> Option<TaskDialogIndirect> {
    static FUNCTION: OnceLock<Option<TaskDialogIndirect>> = OnceLock::new();
    *FUNCTION.get_or_init(|| {
        // SAFETY: loading a system library by name; it stays loaded for the process.
        let module = unsafe { LoadLibraryW(w!("comctl32.dll")) }.ok()?;
        // SAFETY: `module` is loaded; the name is a NUL-terminated ANSI string.
        let function = unsafe { GetProcAddress(module, s!("TaskDialogIndirect")) }?;
        // SAFETY: comctl32's TaskDialogIndirect has exactly this signature.
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, TaskDialogIndirect>(
                function,
            )
        })
    })
}

fn has_nul(texts: &[&str]) -> bool {
    texts.iter().any(|text| text.contains('\0'))
}

/// Asks the player to pick one of `buttons`; Esc and the close box answer `cancel`.
/// `None` when no task dialog can be shown or the arguments are unusable.
pub fn choose(
    title: &str,
    message: &str,
    buttons: &[&str],
    cancel: usize,
    error: bool,
) -> Option<usize> {
    if buttons.is_empty()
        || cancel >= buttons.len()
        || has_nul(&[title, message])
        || has_nul(buttons)
    {
        return None;
    }
    let show = task_dialog_indirect()?;
    let title = HSTRING::from(title);
    let message = HSTRING::from(message);
    let labels: Vec<HSTRING> = buttons.iter().map(|label| HSTRING::from(*label)).collect();
    let specs: Vec<TASKDIALOG_BUTTON> = (FIRST_BUTTON..)
        .zip(&labels)
        .map(|(id, label)| TASKDIALOG_BUTTON {
            nButtonID: id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: if error { TD_ERROR_ICON } else { PCWSTR::null() },
        },
        pszContent: PCWSTR(message.as_ptr()),
        cButtons: u32::try_from(specs.len()).ok()?,
        pButtons: specs.as_ptr(),
        nDefaultButton: FIRST_BUTTON,
        ..Default::default()
    };
    let mut pressed = 0;
    // SAFETY: every string and the button array outlive this synchronous, modal call.
    unsafe {
        show(
            &config,
            &mut pressed,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
    .ok()
    .ok()?;
    if pressed == IDCANCEL.0 {
        return Some(cancel);
    }
    usize::try_from(pressed - FIRST_BUTTON)
        .ok()
        .filter(|index| *index < buttons.len())
}

struct Progress<'a> {
    finished: &'a mut dyn FnMut() -> bool,
    done: bool,
}

unsafe extern "system" fn progress_events(
    window: HWND,
    event: TASKDIALOG_NOTIFICATIONS,
    _: WPARAM,
    _: LPARAM,
    data: isize,
) -> HRESULT {
    // SAFETY: `data` is the `Progress` that `progress` keeps alive for the dialog's lifetime,
    // and the dialog calls back only on the thread that owns it.
    let state = unsafe { &mut *(data as *mut Progress<'_>) };
    match event {
        TDN_CREATED => {
            // SAFETY: `window` is the live task dialog.
            unsafe {
                SendMessageW(
                    window,
                    TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32,
                    Some(WPARAM(1)),
                    Some(LPARAM(0)),
                )
            };
        }
        TDN_TIMER if !state.done => {
            // A panic must not unwind into comctl32; treat it as the end of the wait.
            let finished = catch_unwind(AssertUnwindSafe(|| (state.finished)())).unwrap_or(true);
            if finished {
                state.done = true;
                // SAFETY: `window` is the live task dialog; this closes it like Cancel would.
                unsafe {
                    SendMessageW(
                        window,
                        TDM_CLICK_BUTTON.0 as u32,
                        Some(WPARAM(IDCANCEL.0 as usize)),
                        Some(LPARAM(0)),
                    )
                };
            }
        }
        _ => {}
    }
    S_OK
}

/// Shows `message` with an indeterminate progress bar and a Cancel button, polling `finished`
/// about five times a second until it returns true. `Some(true)` once it finished,
/// `Some(false)` when the player cancelled first, `None` when no task dialog can be shown.
pub fn progress(title: &str, message: &str, finished: &mut dyn FnMut() -> bool) -> Option<bool> {
    if has_nul(&[title, message]) {
        return None;
    }
    let show = task_dialog_indirect()?;
    let title = HSTRING::from(title);
    let message = HSTRING::from(message);
    let mut state = Progress {
        finished,
        done: false,
    };
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(message.as_ptr()),
        pfCallback: Some(progress_events),
        lpCallbackData: &raw mut state as isize,
        ..Default::default()
    };
    // SAFETY: the strings and `state` outlive this synchronous, modal call.
    unsafe {
        show(
            &config,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
    .ok()
    .ok()?;
    Some(state.done)
}
