//! Console output for the GUI-subsystem game on Windows.
//!
//! `hp2_game_rust.exe` is a GUI-subsystem program, so Explorer and shortcuts start it without a
//! console window. When it is started from a console with standard output or error not
//! redirected, the missing handles are pointed at that console so diagnostics still appear
//! there. Redirected handles (pipes from test harnesses, files) are kept as they are.

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::core::w;

fn present(kind: STD_HANDLE) -> bool {
    // SAFETY: GetStdHandle has no preconditions.
    unsafe { GetStdHandle(kind) }.is_ok_and(|handle| !handle.is_invalid() && !handle.0.is_null())
}

/// Sends standard output and error that have no destination to the parent's console, if
/// the parent has one. Call first thing in `main`, before anything is printed.
pub fn attach_parent_console() {
    let missing: Vec<STD_HANDLE> = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .filter(|kind| !present(*kind))
        .collect();
    if missing.is_empty() {
        return;
    }
    // SAFETY: attaching to the parent's console has no preconditions; it fails without one.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return;
    }
    // SAFETY: opening the attached console's output buffer by its reserved name.
    let console: HANDLE = match unsafe {
        CreateFileW(
            w!("CONOUT$"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    } {
        Ok(console) => console,
        Err(_) => return,
    };
    for kind in missing {
        // SAFETY: `console` stays open for the life of the process (never closed).
        let _ = unsafe { SetStdHandle(kind, console) };
    }
}
