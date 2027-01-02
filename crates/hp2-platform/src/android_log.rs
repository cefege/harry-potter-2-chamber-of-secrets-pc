//! Android: the process's stdout and stderr go to logcat.
//!
//! An Android app's file descriptors 1 and 2 point at `/dev/null`, so the engine's
//! `eprintln!` diagnostics, `hp2_import` guidance and Rust panic messages would be lost.
//! [`redirect_stdio_to_logcat`] replaces both with the write end of a pipe and starts a
//! thread that forwards each line to `__android_log_write` (tag `hp2`; stderr lines at
//! warning priority, stdout at info).

use std::ffi::{CString, c_char, c_int};
use std::io::{BufRead, BufReader};
use std::os::fd::{FromRawFd, OwnedFd};

const ANDROID_LOG_INFO: c_int = 4;
const ANDROID_LOG_WARN: c_int = 5;
const TAG: &std::ffi::CStr = c"hp2";

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Writes one line to logcat under the `hp2` tag.
pub fn write(priority: c_int, line: &str) {
    let text = CString::new(line.replace('\0', " ")).expect("NUL removed from log line");
    // SAFETY: both pointers are valid NUL-terminated strings for the duration of the call.
    unsafe {
        __android_log_write(priority, TAG.as_ptr(), text.as_ptr());
    }
}

/// Points fd 1 and 2 at pipes drained into logcat. Idempotent per process in practice:
/// call once at `android_main` start, before anything writes to stdout or stderr.
/// Failures are reported to logcat and leave the original descriptors in place.
pub fn redirect_stdio_to_logcat() {
    for (fd, priority, name) in [(1, ANDROID_LOG_INFO, "stdout"), (2, ANDROID_LOG_WARN, "stderr")] {
        if let Err(error) = redirect(fd, priority, name) {
            write(ANDROID_LOG_WARN, &format!("hp2: could not redirect {name} to logcat: {error}"));
        }
    }
}

fn redirect(fd: c_int, priority: c_int, name: &str) -> std::io::Result<()> {
    let mut ends = [0 as c_int; 2];
    // SAFETY: `ends` has room for the two descriptors pipe(2) writes.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe(2) succeeded, so both descriptors are open and owned by nobody else.
    let (read, write_end) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    // SAFETY: dup2 onto the standard descriptor; `write_end` stays valid for the call.
    if unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&write_end), fd) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    drop(write_end);
    std::thread::Builder::new().name(format!("hp2-{name}-logcat")).spawn(move || {
        let reader = BufReader::new(std::fs::File::from(read));
        for line in reader.split(b'\n') {
            let Ok(line) = line else { break };
            write(priority, String::from_utf8_lossy(&line).trim_end_matches('\r'));
        }
    })?;
    Ok(())
}
