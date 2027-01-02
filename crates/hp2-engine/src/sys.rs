//! hp2-engine's operating-system seam (Docs/RUST_STYLE.md, "OS conditionals").
//!
//! The rest of the crate asks these OS-neutral functions and constants instead of testing
//! the target. Capabilities that decide which code is compiled are `#[cfg]` names set by
//! `build.rs` (`hp2_text_coretext`, `hp2_metal_view`, `hp2_browser_host`, `hp2_has_fork`,
//! ...). OS services with their own owner belong in `hp2-platform`; Core's OS facts are in
//! `hp2_core::sys`.

use crate::params::TChar;
use hp2_core::core_access::RuntimeResult;

/// Whether this is a macOS build (the render device's `Mac` probe).
#[cfg(feature = "renderer-wgpu")]
pub(crate) const TARGET_IS_MACOS: bool = cfg!(target_os = "macos");

/// The render device's `UseVSync` startup default: 0 on macOS, 2 elsewhere.
pub(crate) const DEFAULT_USE_VSYNC: u8 = if cfg!(target_os = "macos") { 0 } else { 2 };

/// The native library file extension reported to scripts and stat logs.
pub(crate) const DLL_EXTENSION: &str = if cfg!(target_os = "macos") { ".dylib" } else { ".so" };

static DLL_EXTENSION_MACOS: [TChar; 7] = [46, 100, 121, 108, 105, 98, 0];
static DLL_EXTENSION_OTHER: [TChar; 4] = [46, 115, 111, 0];

/// [`DLL_EXTENSION`] as a NUL-terminated static `TChar` string.
pub(crate) fn dll_extension_tchars() -> *const TChar {
    if cfg!(target_os = "macos") { DLL_EXTENSION_MACOS.as_ptr() } else { DLL_EXTENSION_OTHER.as_ptr() }
}

/// Slot, hub-copy and queued-save filenames share the platform filesystem path limit.
#[cfg(not(windows))]
pub(crate) const PATH_CAPACITY: usize = libc::PATH_MAX as usize;
/// Slot, hub-copy and queued-save filenames share the platform filesystem path limit.
#[cfg(windows)]
pub(crate) const PATH_CAPACITY: usize = 32_767;

/// macOS and Linux fork; iOS and Android may not (the browser's fork fails at run time and
/// falls back to the blocking save, as before). The forked save's code is compiled where
/// `build.rs` sets `hp2_has_fork`.
pub(crate) const FORK_SAVE_AVAILABLE: bool = cfg!(unix) && hp2_platform::background_save_fork_allowed();
/// Platforms that cannot fork write on a thread, except the browser (no threads there).
pub(crate) const THREAD_SAVE_AVAILABLE: bool = !cfg!(target_family = "wasm");
// macOS/Linux keep the fork default; Windows, iOS and Android get the writer thread.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const _: () = assert!(FORK_SAVE_AVAILABLE && THREAD_SAVE_AVAILABLE);
#[cfg(any(windows, target_os = "ios", target_os = "android"))]
const _: () = assert!(!FORK_SAVE_AVAILABLE && THREAD_SAVE_AVAILABLE);

/// Monotonic nanoseconds for the cold-tick trace; 0 where no monotonic clock is read.
#[cfg(unix)]
pub(crate) fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is valid writable storage for clock_gettime.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
        return 0;
    }
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Monotonic nanoseconds for the cold-tick trace; 0 where no monotonic clock is read.
#[cfg(not(unix))]
pub(crate) fn monotonic_ns() -> u64 {
    0
}

/// `LevelInfo`'s Year, Month, DayOfWeek, Day, Hour, Minute, Second and Millisecond.
pub(crate) type LocalSystemTime = (i32, i32, i32, i32, i32, i32, i32, i32);

/// Local wall-clock time as `LevelInfo`'s Year, Month, DayOfWeek, Day, Hour, Minute,
/// Second and Millisecond.
#[cfg(windows)]
pub(crate) fn local_system_time() -> RuntimeResult<LocalSystemTime> {
    Ok(hp2_core::unix_clock::windows_system_time())
}

/// Local wall-clock time as `LevelInfo`'s Year, Month, DayOfWeek, Day, Hour, Minute,
/// Second and Millisecond.
#[cfg(not(windows))]
pub(crate) fn local_system_time() -> RuntimeResult<LocalSystemTime> {
    use hp2_core::core_access::RuntimeError;

    let mut timeval = std::mem::MaybeUninit::<libc::timeval>::uninit();
    if unsafe { libc::gettimeofday(timeval.as_mut_ptr(), std::ptr::null_mut()) } != 0 {
        return Err(RuntimeError::new("LevelInfo UpdateTime gettimeofday failed"));
    }
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    if now == -1 {
        return Err(RuntimeError::new("LevelInfo UpdateTime time failed"));
    }
    let Some(local) = hp2_core::unix_clock::local_time(now) else {
        return Err(RuntimeError::new("LevelInfo UpdateTime localtime failed"));
    };
    let timeval = unsafe { timeval.assume_init() };
    Ok(hp2_core::unix_clock::system_time(
        local.tm_year,
        local.tm_mon,
        local.tm_wday,
        local.tm_mday,
        local.tm_hour,
        local.tm_min,
        local.tm_sec,
        timeval.tv_usec as i64,
    ))
}

/// The byte length of the open-able file at `path`, whose `metadata` the caller read.
///
/// The custom wasm64 Emscripten target's Rust stat layout does not match the SDK's
/// file-size field, so the browser reads the length through the open file instead.
#[cfg(target_os = "emscripten")]
pub(crate) fn file_length(path: &std::path::Path, _metadata: &std::fs::Metadata) -> std::io::Result<u64> {
    use std::io::{Seek, SeekFrom};
    std::fs::File::open(path).and_then(|mut file| file.seek(SeekFrom::End(0)))
}

/// The byte length of the open-able file at `path`, whose `metadata` the caller read.
#[cfg(not(target_os = "emscripten"))]
pub(crate) fn file_length(_path: &std::path::Path, metadata: &std::fs::Metadata) -> std::io::Result<u64> {
    Ok(metadata.len())
}
