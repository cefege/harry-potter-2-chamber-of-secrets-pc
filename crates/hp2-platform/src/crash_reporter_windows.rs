//! Crash reporter (Windows): the counterpart of the POSIX `crash_reporter.rs`, with the same
//! API, report schema and player-facing crash log.
//!
//! An unhandled-exception filter (`SetUnhandledExceptionFilter`) replaces the POSIX signal
//! handlers. On an unhandled structured exception (access violation, stack overflow, illegal
//! instruction, ...) or watchdog expiry it writes `<HP2_ARTIFACT_DIR>\crash-report.json` (or
//! `.\crash-report.json`), an `HP2_CRASH <reason_code> <path>` line to stderr and a
//! timestamped `crash-<UTC>-<pid>.log` in `%APPDATA%\harry-potter-2\Logs` (`log`), then tells
//! the player where the log is. The filter returns `EXCEPTION_CONTINUE_SEARCH`, so Windows
//! Error Reporting still records the crash and the exit status stays the exception code.
//!
//! The filter runs on the faulting thread and follows the POSIX handler's rules: static
//! buffers only, no allocation, no locks, no panics; files are written with plain Win32 calls
//! (`raw_io`). Frames are return addresses from `RtlCaptureStackBackTrace`; subtract
//! `image_base` and resolve the offsets against the matching `.pdb`. Rust panics and fatal
//! errors are logged by the shared panic hook and `report_fatal_error`.
//!
//! The crash dialog is skipped for automated runs (`HP2_BACKGROUND=1` or `HP2_ARTIFACT_DIR`
//! set), which only get the files and stderr lines.

#[path = "crash_reporter/log.rs"]
mod log;
#[path = "crash_reporter/raw_io.rs"]
mod raw_io;
#[path = "crash_reporter/shared.rs"]
mod shared;

pub use log::{report_fatal_error, set_engine_log};
pub use shared::Hp2CrashReporterConfig;
use shared::{
    Bytes, FAULT_ADDR, FAULT_PC, FRAMES, IMAGE_BASE, IMAGE_PATH, LOG_HINT, LOG_HINT_CAPACITY,
    LOG_TAIL, PROCESS_NAME, PROCESS_NAME_CAPACITY, REPORT, STR_SCAN_CAP, append_bytes, append_c,
    append_hex, append_log_tail_json, copy_into, str_len,
};
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR, EXCEPTION_STACK_OVERFLOW,
};
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Threading::{
    CreateThread, INFINITE, THREAD_CREATION_FLAGS, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ClipCursor, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
};
use windows::core::PCWSTR;

const ARTIFACT_DIR_CAPACITY: usize = 1024;
const REPORT_PATH_CAPACITY: usize = 1152;
const REPORT_FILE_NAME: &[u8] = b"crash-report.json\0";
/// `EXCEPTION_CONTINUE_SEARCH`: let Windows Error Reporting end the process as usual.
const CONTINUE_SEARCH: i32 = 0;
/// UTF-16 units of the crash dialog's text.
const DIALOG_CAPACITY: usize = 4096;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static REPORT_WRITTEN: AtomicBool = AtomicBool::new(false);
static SHOW_DIALOG: AtomicBool = AtomicBool::new(false);
static WATCHDOG_MILLIS: AtomicU64 = AtomicU64::new(0);
static ARTIFACT_DIR: Bytes<ARTIFACT_DIR_CAPACITY> = Bytes::new();
static REPORT_PATH: Bytes<REPORT_PATH_CAPACITY> = Bytes::new();

struct DialogText(UnsafeCell<[u16; DIALOG_CAPACITY]>);
// SAFETY: written once by the latched fault path, then read by the dialog it shows.
unsafe impl Sync for DialogText {}
static DIALOG_TEXT: DialogText = DialogText(UnsafeCell::new([0; DIALOG_CAPACITY]));
static DIALOG_TITLE: [u16; 15] = utf16_z(b"Harry Potter 2");

/// ASCII text as a NUL-terminated UTF-16 array, at compile time.
const fn utf16_z<const N: usize>(ascii: &[u8]) -> [u16; N] {
    let mut out = [0u16; N];
    let mut i = 0;
    while i < ascii.len() {
        out[i] = ascii[i] as u16;
        i += 1;
    }
    out
}

/// Symbolic name of an NTSTATUS exception code, as the Windows SDK spells it.
fn exception_name(code: u32) -> &'static [u8] {
    match code {
        0xC000_0005 => b"EXCEPTION_ACCESS_VIOLATION",
        0xC000_0006 => b"EXCEPTION_IN_PAGE_ERROR",
        0xC000_001D => b"EXCEPTION_ILLEGAL_INSTRUCTION",
        0xC000_0025 => b"EXCEPTION_NONCONTINUABLE_EXCEPTION",
        0xC000_0026 => b"EXCEPTION_INVALID_DISPOSITION",
        0xC000_008C => b"EXCEPTION_ARRAY_BOUNDS_EXCEEDED",
        0xC000_008D => b"EXCEPTION_FLT_DENORMAL_OPERAND",
        0xC000_008E => b"EXCEPTION_FLT_DIVIDE_BY_ZERO",
        0xC000_008F => b"EXCEPTION_FLT_INEXACT_RESULT",
        0xC000_0090 => b"EXCEPTION_FLT_INVALID_OPERATION",
        0xC000_0091 => b"EXCEPTION_FLT_OVERFLOW",
        0xC000_0092 => b"EXCEPTION_FLT_STACK_CHECK",
        0xC000_0093 => b"EXCEPTION_FLT_UNDERFLOW",
        0xC000_0094 => b"EXCEPTION_INT_DIVIDE_BY_ZERO",
        0xC000_0095 => b"EXCEPTION_INT_OVERFLOW",
        0xC000_0096 => b"EXCEPTION_PRIV_INSTRUCTION",
        0xC000_00FD => b"EXCEPTION_STACK_OVERFLOW",
        0xC000_0374 => b"STATUS_HEAP_CORRUPTION",
        0xC000_0409 => b"STATUS_STACK_BUFFER_OVERRUN",
        0x8000_0002 => b"EXCEPTION_DATATYPE_MISALIGNMENT",
        0x8000_0003 => b"EXCEPTION_BREAKPOINT",
        0xE06D_7363 => b"MSVC_CPP_EXCEPTION",
        _ => b"EXCEPTION_UNKNOWN",
    }
}

/// Builds and writes the report once per process (latched); returns the crash log's path.
///
/// # Safety
/// Must not run concurrently with `install`'s first-call configuration writes.
unsafe fn write_report(
    exit_reason: &[u8],
    reason_code: &[u8],
    exception: Option<u32>,
) -> Option<&'static [u8]> {
    if REPORT_WRITTEN.swap(true, Ordering::SeqCst) {
        return None;
    }
    // SAFETY: latched single writer from here on.
    unsafe { REPORT.clear() };

    append_bytes(b"{\"format\":\"hp2-crash\",\"schema_version\":1,\"exit_reason\":\"");
    append_bytes(exit_reason);
    append_bytes(b"\",\"reason_code\":\"");
    append_bytes(reason_code);
    append_bytes(b"\",\"process\":\"");
    if PROCESS_NAME.at(0) != 0 {
        // SAFETY: PROCESS_NAME is NUL-terminated static storage.
        unsafe { append_c(PROCESS_NAME.ptr().cast()) };
    } else {
        append_bytes(b"unknown");
    }
    append_bytes(b"\"");
    if let Some(code) = exception {
        append_bytes(b",\"exception_code\":\"");
        append_hex(code as usize);
        append_bytes(b"\",\"exception_name\":\"");
        append_bytes(exception_name(code));
        append_bytes(b"\"");
    }
    let fault_addr = FAULT_ADDR.load(Ordering::SeqCst);
    if fault_addr != 0 {
        append_bytes(b",\"fault_addr\":\"");
        append_hex(fault_addr as usize);
        append_bytes(b"\"");
    }
    let fault_pc = FAULT_PC.load(Ordering::SeqCst);
    if fault_pc != 0 {
        append_bytes(b",\"fault_pc\":\"");
        append_hex(fault_pc as usize);
        append_bytes(b"\"");
    }
    let image_base = IMAGE_BASE.load(Ordering::SeqCst);
    if image_base != 0 {
        append_bytes(b",\"image_base\":\"");
        append_hex(image_base as usize);
        append_bytes(b"\",\"image_path\":\"");
        // Backslashes are escaped: the path is a JSON string.
        for &byte in IMAGE_PATH.text() {
            append_bytes(if byte == b'\\' {
                b"\\\\"
            } else {
                std::slice::from_ref(&byte)
            });
        }
        append_bytes(b"\"");
    }
    if LOG_HINT.at(0) != 0 {
        if let Some(total) = raw_io::read_tail(LOG_HINT.text_z(), &LOG_TAIL) {
            append_log_tail_json(total);
        }
    }

    let mut frame_count = 0usize;
    if exception.is_some() {
        // SAFETY: latched single writer of FRAMES.
        let frames = unsafe { &mut *FRAMES.0.get() };
        // SAFETY: `frames` is a writable array of MAX_FRAMES slots.
        frame_count = usize::from(unsafe { RtlCaptureStackBackTrace(0, frames, None) });
        append_bytes(b",\"frames\":[");
        for (i, frame) in frames.iter().take(frame_count).enumerate() {
            if i != 0 {
                append_bytes(b",");
            }
            append_bytes(b"\"");
            append_hex(*frame as usize);
            append_bytes(b"\"");
        }
        append_bytes(b"]");
    }
    append_bytes(b"}\n");

    if ARTIFACT_DIR.at(0) != 0 && REPORT_PATH.at(0) == 0 {
        let mut base = ARTIFACT_DIR.c_len();
        // SAFETY: ARTIFACT_DIR is readable for `base` bytes.
        unsafe { copy_into(&REPORT_PATH, 0, ARTIFACT_DIR.ptr(), base) };
        if base != 0 && !matches!(REPORT_PATH.at(base - 1), b'/' | b'\\') {
            REPORT_PATH.set(base, b'\\');
            base += 1;
        }
        // SAFETY: a static slice is readable for its length.
        unsafe {
            copy_into(
                &REPORT_PATH,
                base,
                REPORT_FILE_NAME.as_ptr(),
                REPORT_FILE_NAME.len(),
            )
        };
    } else if REPORT_PATH.at(0) == 0 {
        // SAFETY: a static slice is readable for its length.
        unsafe {
            copy_into(
                &REPORT_PATH,
                0,
                REPORT_FILE_NAME.as_ptr(),
                REPORT_FILE_NAME.len(),
            )
        };
    }
    if let raw_io::Created::File(file) = raw_io::create(REPORT_PATH.text_z(), false) {
        // SAFETY: latched single writer.
        file.write_all(unsafe { REPORT.bytes() });
    }

    raw_io::stderr(b"HP2_CRASH ");
    raw_io::stderr(reason_code);
    raw_io::stderr(b" ");
    raw_io::stderr(REPORT_PATH.text());
    raw_io::stderr(b"\n");

    let fault = match exception {
        Some(code) => log::Fault::Exception {
            code,
            name: exception_name(code),
        },
        None => log::Fault::Watchdog,
    };
    // SAFETY: still the latched single writer; frames and log tail are in their statics.
    unsafe { log::write_fault_log(reason_code, fault, frame_count) }
}

/// Fills `DIALOG_TEXT` with the player-facing explanation; false if it does not fit.
fn compose_dialog(code: u32, log_path: Option<&[u8]>) -> bool {
    // SAFETY: the latched fault path is the only writer.
    let text = unsafe { &mut *DIALOG_TEXT.0.get() };
    let mut len = 0;
    let mut put = |part: &[u8]| -> bool {
        let Ok(part) = std::str::from_utf8(part) else {
            return false;
        };
        for unit in part.encode_utf16() {
            let Some(slot) = text.get_mut(len) else {
                return false;
            };
            *slot = unit;
            len += 1;
        }
        true
    };
    let mut fits = put(b"Harry Potter 2 stopped because of an unexpected error (")
        && put(exception_name(code))
        && put(b").\n\n");
    fits &= match log_path {
        Some(path) => {
            put(b"A crash log was saved to:\n")
                && put(path)
                && put(b"\n\nPlease include it when you report the problem.")
        }
        None => put(b"No crash log could be written."),
    };
    match text.get_mut(len) {
        Some(end) if fits => {
            *end = 0;
            true
        }
        _ => false,
    }
}

unsafe extern "system" fn dialog_thread(_: *mut c_void) -> u32 {
    show_dialog();
    0
}

fn show_dialog() {
    // SAFETY: plain user32 calls; DIALOG_TEXT and DIALOG_TITLE are NUL-terminated.
    unsafe {
        // A crash during play can leave the cursor confined to the game window.
        let _ = ClipCursor(None);
        let text = PCWSTR((*DIALOG_TEXT.0.get()).as_ptr());
        MessageBoxW(
            None,
            text,
            PCWSTR(DIALOG_TITLE.as_ptr()),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

/// Tells the player where the crash log is. A stack overflow leaves too little stack for a
/// dialog, so that one is shown from a fresh thread while the faulting thread waits.
fn tell_player(code: u32, log_path: Option<&[u8]>) {
    if !SHOW_DIALOG.load(Ordering::SeqCst) || !compose_dialog(code, log_path) {
        return;
    }
    if code != EXCEPTION_STACK_OVERFLOW.0 as u32 {
        show_dialog();
        return;
    }
    // SAFETY: `dialog_thread` only reads the statics composed above.
    if let Ok(thread) = unsafe {
        CreateThread(
            None,
            256 * 1024,
            Some(dialog_thread),
            None,
            THREAD_CREATION_FLAGS(0),
            None,
        )
    } {
        // SAFETY: `thread` is a valid handle owned here.
        unsafe {
            WaitForSingleObject(thread, INFINITE);
            let _ = CloseHandle(thread);
        }
    }
}

unsafe extern "system" fn exception_filter(pointers: *const EXCEPTION_POINTERS) -> i32 {
    let mut code = 0;
    // SAFETY: Windows passes valid exception pointers to the filter.
    if let Some(record) = unsafe {
        pointers
            .as_ref()
            .and_then(|pointers| pointers.ExceptionRecord.as_ref())
    } {
        code = record.ExceptionCode.0 as u32;
        FAULT_PC.store(record.ExceptionAddress as u64, Ordering::SeqCst);
        // Access violations and in-page errors carry the inaccessible address second.
        let data_fault = [
            EXCEPTION_ACCESS_VIOLATION.0 as u32,
            EXCEPTION_IN_PAGE_ERROR.0 as u32,
        ]
        .contains(&code);
        if data_fault && record.NumberParameters >= 2 {
            FAULT_ADDR.store(record.ExceptionInformation[1] as u64, Ordering::SeqCst);
        }
    }
    let first = !REPORT_WRITTEN.load(Ordering::SeqCst);
    // SAFETY: static reason strings; the latch makes this the single writer.
    let log_path = unsafe { write_report(b"exception", b"crash.exception", Some(code)) };
    if first {
        tell_player(code, log_path);
    }
    CONTINUE_SEARCH
}

fn watchdog_thread(deadline: Instant) {
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    // SAFETY: static reason strings.
    unsafe { write_report(b"watchdog", b"crash.watchdog.timeout", None) };
    std::process::abort();
}

/// Copies UTF-8 `text` into `dst` with a terminating NUL; skipped when it does not fit.
fn store<const N: usize>(dst: &Bytes<N>, text: &[u8]) {
    if text.len() < N && !text.contains(&0) {
        // SAFETY: a slice is readable for its length.
        unsafe { copy_into(dst, 0, text.as_ptr(), text.len()) };
        dst.set(text.len(), 0);
    }
}

/// Records the executable's load address and path, so frames can be resolved offline.
fn capture_image_info() {
    // SAFETY: a null module name asks for the executable, which stays loaded.
    if let Ok(module) = unsafe { GetModuleHandleW(PCWSTR::null()) } {
        IMAGE_BASE.store(module.0 as u64, Ordering::SeqCst);
    }
    let mut wide = vec![0u16; 32_768];
    // SAFETY: `wide` is a writable buffer; None selects the executable.
    let len = unsafe { GetModuleFileNameW(None, &mut wide) } as usize;
    if len > 0 && len < wide.len() {
        store(
            &IMAGE_PATH,
            String::from_utf16_lossy(&wide[..len]).as_bytes(),
        );
    }
}

/// Installs the reporter. Configuration and the watchdog are set up once; the exception
/// filter is installed again on every call, matching the POSIX handlers' re-arming.
///
/// # Safety
/// `config` must be null or point to a valid config whose string fields are
/// null or NUL-terminated.
pub unsafe fn install(config: *const Hp2CrashReporterConfig) {
    let first_install = !INSTALLED.swap(true, Ordering::SeqCst);
    if first_install {
        let artifact_dir = std::env::var("HP2_ARTIFACT_DIR").unwrap_or_default();
        if !artifact_dir.is_empty() {
            store(&ARTIFACT_DIR, artifact_dir.as_bytes());
        }
        SHOW_DIALOG.store(
            artifact_dir.is_empty() && !crate::background_mode(),
            Ordering::SeqCst,
        );

        // SAFETY: caller guarantees `config` is null or valid.
        if let Some(config) = unsafe { config.as_ref() } {
            // SAFETY: caller guarantees the string fields.
            let n = unsafe { str_len(config.process_name, STR_SCAN_CAP) }
                .min(PROCESS_NAME_CAPACITY - 1);
            // SAFETY: readable for `n` bytes (n == 0 when null).
            unsafe { copy_into(&PROCESS_NAME, 0, config.process_name.cast(), n) };
            PROCESS_NAME.set(n, 0);

            let watchdog = config.watchdog_seconds.clamp(0.0, 86400.0);
            WATCHDOG_MILLIS.store((watchdog * 1000.0) as u64, Ordering::SeqCst);

            // Default engine-log discovery: <user root>\<LogFileBase>, the hp2-bootstrap-paths
            // user root `%APPDATA%\harry-potter-2\User`.
            if LOG_HINT.at(0) == 0 && !config.log_file_base.is_null() {
                // SAFETY: caller guarantees `log_file_base` is NUL-terminated.
                let base = unsafe { std::ffi::CStr::from_ptr(config.log_file_base) };
                if let (Some(roaming), Ok(base)) = (std::env::var_os("APPDATA"), base.to_str()) {
                    let hint = std::path::Path::new(&roaming)
                        .join("harry-potter-2")
                        .join("User")
                        .join(base);
                    if let Some(hint) = hint
                        .to_str()
                        .filter(|hint| hint.len() < LOG_HINT_CAPACITY - 1)
                    {
                        store(&LOG_HINT, hint.as_bytes());
                    }
                }
            }
        }

        capture_image_info();
        log::configure();
        log::install_panic_hook();
    }

    // SAFETY: `exception_filter` is a valid filter for the life of the process.
    unsafe { SetUnhandledExceptionFilter(Some(exception_filter)) };

    let watchdog = WATCHDOG_MILLIS.load(Ordering::SeqCst);
    if watchdog > 0 && first_install {
        let deadline = Instant::now() + Duration::from_millis(watchdog);
        // Like the POSIX reporter, a watchdog that cannot start is not an error.
        let _ = std::thread::Builder::new().spawn(move || watchdog_thread(deadline));
    }

    if first_install {
        raw_io::stderr(b"HP2_CRASH installed\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_names_follow_the_sdk() {
        assert_eq!(exception_name(0xC000_0005), b"EXCEPTION_ACCESS_VIOLATION");
        assert_eq!(exception_name(0xC000_00FD), b"EXCEPTION_STACK_OVERFLOW");
        assert_eq!(exception_name(0x1234), b"EXCEPTION_UNKNOWN");
    }

    #[test]
    fn the_dialog_names_the_error_and_the_log() {
        assert!(compose_dialog(
            0xC000_0005,
            Some("C:\\Users\\Zoë\\AppData\\Roaming\\harry-potter-2\\Logs\\crash-1.log".as_bytes())
        ));
        // SAFETY: the test owns the dialog buffer.
        let text = unsafe { &*DIALOG_TEXT.0.get() };
        let end = text.iter().position(|&unit| unit == 0).unwrap();
        let text = String::from_utf16(&text[..end]).unwrap();
        assert!(
            text.contains("(EXCEPTION_ACCESS_VIOLATION)") && text.contains("Zoë\\AppData"),
            "{text}"
        );
        assert!(
            !compose_dialog(0xC000_0005, Some(&vec![b'x'; DIALOG_CAPACITY])),
            "overlong text is refused"
        );
        assert_eq!(
            String::from_utf16(&DIALOG_TITLE[..14]).unwrap(),
            "Harry Potter 2"
        );
    }
}
