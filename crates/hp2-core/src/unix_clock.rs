//! Port of the formatting/arithmetic halves of `appTimestamp`, `appGetTime`,
//! `appSystemTime`, all of `appSleep`/`appProcessSeconds`, the monotonic
//! `appSeconds`/`appSecondsSlow`/`appCycles`/`GSecondsPerCycle` quartet, and
//! `GetFileAgeDays` (`Core/Src/UnUnix.cpp`). The `time()`/`localtime_r()`/
//! `gettimeofday()` calls themselves stay native: they are real OS/
//! timezone-database queries, not policy this port owns. Weekday/month
//! names are the fixed "C" locale abbreviations this process always runs
//! under (no `setlocale` call exists anywhere in this codebase).

use crate::ansi::Tchar;
use crate::unix_text::{self, Hp2UnixTextServices};

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `appTimestamp`'s `wcsftime(Result,1024,TEXT("%a %b %e %H:%M:%S %Y"),&SysTime)`
/// step. `weekday`/`month` are `tm_wday`/`tm_mon` (0-based); `year_from_1900`
/// is raw `tm_year`. Returns `false` (matching `wcsftime` returning 0, the
/// original's "clear the buffer" case) if the formatted text plus NUL does
/// not fit in `capacity` TCHARs.
///
/// # Safety
/// `buffer` must be writable for `capacity` TCHARs. `weekday` must be in
/// `0..7` and `month` in `0..12` (guaranteed by a real `localtime_r` result).
pub unsafe fn format_timestamp(
    weekday: i32,
    month: i32,
    day_of_month: i32,
    hour: i32,
    minute: i32,
    second: i32,
    year_from_1900: i32,
    buffer: *mut Tchar,
    capacity: usize,
) -> bool {
    let text = format!(
        "{} {} {:2} {:02}:{:02}:{:02} {:04}",
        WEEKDAYS[weekday as usize],
        MONTHS[month as usize],
        day_of_month,
        hour,
        minute,
        second,
        year_from_1900 + 1900
    );
    let bytes = text.as_bytes();
    if bytes.len() + 1 > capacity {
        return false;
    }
    // SAFETY: `buffer` is writable for `capacity` TCHARs by contract, and
    // `bytes.len() + 1 <= capacity` was just checked.
    unsafe {
        for (i, &b) in bytes.iter().enumerate() {
            *buffer.add(i) = Tchar::from(b);
        }
        *buffer.add(bytes.len()) = 0;
    }
    true
}

/// `appGetTime`'s UTF-8 encode, `stat`, and range-check/cast steps. Returns
/// `(dword_result, exceeds_range)`; `exceeds_range` tells the caller whether
/// to `debugf` the 32-bit-overflow diagnostic (using its own already-decoded
/// `Filename`, not re-decoded here).
///
/// # Safety
/// `filename` must be a readable NUL-terminated TCHAR string. `services`
/// must satisfy its documented leaf contract.
#[cfg(not(windows))]
pub unsafe fn get_time(
    services: &Hp2UnixTextServices,
    filename: *const Tchar,
) -> Result<(u32, bool), i32> {
    // SAFETY: `filename`/`services` are valid by contract.
    let filename_utf8 = unsafe { unix_text::to_utf8(services, filename) }?;
    // SAFETY: `filename_utf8` is a fresh NUL-terminated native allocation.
    unsafe { unix_text::normalize_path(filename_utf8) };
    let mut file_info: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `filename_utf8` is NUL-terminated; `file_info` is a valid
    // out-parameter.
    let stat_result = unsafe { libc::stat(filename_utf8.cast(), &mut file_info) };
    // SAFETY: `filename_utf8` came from the native system allocator.
    unsafe { libc::free(filename_utf8.cast()) };
    if stat_result != 0 || file_info.st_mtime < 0 {
        return Ok((0, false));
    }
    if file_info.st_mtime as u64 > u32::MAX as u64 {
        return Ok((u32::MAX, true));
    }
    Ok((file_info.st_mtime as u32, false))
}

/// Reads a file timestamp on Windows through the Unicode filesystem API.
///
/// # Safety
/// `filename` is readable and NUL-terminated; `services` satisfies its leaf contract.
#[cfg(windows)]
pub unsafe fn get_time(
    services: &Hp2UnixTextServices,
    filename: *const Tchar,
) -> Result<(u32, bool), i32> {
    let Some(seconds) = (unsafe { windows_modified_seconds(services, filename) })?
        .filter(|&seconds| seconds >= 0)
    else {
        return Ok((0, false));
    };
    Ok(match u32::try_from(seconds) {
        Ok(value) => (value, false),
        Err(_) => (u32::MAX, true),
    })
}

#[cfg(windows)]
unsafe fn windows_modified_seconds(
    services: &Hp2UnixTextServices,
    filename: *const Tchar,
) -> Result<Option<i64>, i32> {
    // SAFETY: The caller supplies a terminated filename and valid services.
    let utf8 = unsafe { unix_text::to_utf8(services, filename) }?;
    // SAFETY: The allocator returned an owned UTF-8 C string.
    let time = unsafe {
        let path = std::ffi::CStr::from_ptr(utf8.cast()).to_str();
        let time = path.ok().and_then(|path| std::fs::metadata(path).ok())
            .and_then(|metadata| metadata.modified().ok());
        libc::free(utf8.cast());
        time
    };
    Ok(time.map(|time| match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => {
            let duration = error.duration();
            -(duration.as_secs() as i64) - i64::from(duration.subsec_nanos() != 0)
        }
    }))
}

/// `appSystemTime`'s field decomposition: `tm_year+1900`, `tm_mon+1`,
/// `tv_usec/1000`, and otherwise a straight field copy.
pub fn system_time(
    tm_year: i32,
    tm_mon: i32,
    tm_wday: i32,
    tm_mday: i32,
    tm_hour: i32,
    tm_min: i32,
    tm_sec: i32,
    tv_usec: i64,
) -> (i32, i32, i32, i32, i32, i32, i32, i32) {
    (
        tm_year + 1900,
        tm_mon + 1,
        tm_wday,
        tm_mday,
        tm_hour,
        tm_min,
        tm_sec,
        (tv_usec / 1000) as i32,
    )
}

/// Converts a CRT timestamp into its local broken-down time.
pub fn local_time(now: libc::time_t) -> Option<libc::tm> {
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: local is a writable tm, and now is initialized.
    #[cfg(not(windows))]
    let success = !unsafe { libc::localtime_r(&now, local.as_mut_ptr()) }.is_null();
    // SAFETY: local is a writable tm, and now is initialized.
    #[cfg(windows)]
    let success = unsafe { libc::localtime_s(local.as_mut_ptr(), &now) } == 0;
    // SAFETY: Both CRT functions initialize the result on success.
    success.then(|| unsafe { local.assume_init() })
}

/// Reads the Windows local wall clock and milliseconds in the engine field order.
#[cfg(windows)]
pub fn windows_system_time() -> (i32, i32, i32, i32, i32, i32, i32, i32) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut [u16; 8]);
    }
    let mut fields = [0; 8];
    // SAFETY: SYSTEMTIME consists of eight consecutive WORD fields.
    unsafe { GetLocalTime(&mut fields) };
    let [year, month, weekday, day, hour, minute, second, millis] = fields.map(i32::from);
    (year, month, weekday, day, hour, minute, second, millis)
}

/// `appSleep`: `usleep(appRound(Seconds * 1000000))`, where `appRound` on
/// this platform is a plain `static_cast<INT>` truncation toward zero (see
/// `UnGnuG.h`'s non-`__PSX2_EE__` `appRound`), not mathematical rounding.
///
/// # Safety
/// None beyond the `usleep` contract.
pub unsafe fn sleep(seconds: f32) {
    let sleep_time = (seconds * 1_000_000.0f32) as i32;
    #[cfg(not(windows))]
    // SAFETY: `usleep` has no pointer precondition; a negative `sleep_time`
    // reinterprets as a large `useconds_t`, matching the original's implicit
    // `INT` -> `useconds_t` conversion at its call site.
    unsafe { libc::usleep(sleep_time as libc::useconds_t) };
    #[cfg(windows)]
    std::thread::sleep(std::time::Duration::from_micros(u64::from(sleep_time as u32)));
}

/// `appProcessSeconds`: CPU time consumed by this process, excluding time
/// spent asleep. `clock_gettime(CLOCK_PROCESS_CPUTIME_ID, ...)` is a plain
/// POSIX syscall (unlike `appSeconds`/`appCycles`, which stay native because
/// they read `std::chrono::steady_clock`, a C++ standard-library clock whose
/// specific underlying syscall is implementation-defined and not safe to
/// silently swap for a Rust equivalent). Returns `0.0` if the clock is
/// unavailable, matching the original.
#[cfg(not(windows))]
pub fn process_seconds() -> f64 {
    let mut process_time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `process_time` is a valid writable `timespec`.
    let status = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut process_time) };
    if status == 0 {
        process_time.tv_sec as f64 + process_time.tv_nsec as f64 / 1_000_000_000.0
    } else {
        0.0
    }
}

/// CPU time consumed by this Windows process, excluding time spent asleep.
#[cfg(windows)]
pub fn process_seconds() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessTimes(
            process: *mut std::ffi::c_void,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    let mut created = FileTime::default();
    let mut exited = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: The pseudo-handle identifies this process and needs no close.
    // All four FILETIME outputs are distinct, initialized and writable.
    let status = unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user)
    };
    if status == 0 {
        return 0.0;
    }
    (kernel.ticks() + user.ticks()) as f64 / 10_000_000.0
}

/// `std::chrono::steady_clock::now()`'s exact underlying call, confirmed by
/// disassembling this toolchain's system `libc++.1.dylib`:
/// `clock_gettime(CLOCK_MONOTONIC_RAW, &ts)` (Darwin's raw hardware
/// monotonic clock, immune to NTP slewing), converted to nanoseconds as
/// `ts.tv_sec * 1_000_000_000 + ts.tv_nsec`. libstdc++ on Linux uses the
/// ordinary `CLOCK_MONOTONIC` for the same clock. A nonzero return here
/// matches libc++'s own "this must never happen on a supported platform"
/// assumption -- it throws `std::system_error`, uncaught at this call site
/// (an effective abort), so this aborts too instead of returning a bogus
/// time.
#[cfg(not(windows))]
fn steady_now_ns() -> i64 {
    #[cfg(target_os = "macos")]
    const CLOCK_ID: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_ID: libc::clockid_t = libc::CLOCK_MONOTONIC;

    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid writable `timespec`.
    let status = unsafe { libc::clock_gettime(CLOCK_ID, &mut ts) };
    if status != 0 {
        std::process::abort();
    }
    ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64
}

/// The first-call timestamp libc++'s function-local static start captured,
/// shared by `appSeconds`/`appSecondsSlow`/`appCycles` exactly as the
/// original's single anonymous-namespace `GetSteadyStart()` was (one shared
/// start across all three, lazily initialized on first use).
#[cfg(not(windows))]
static STEADY_START_NS: std::sync::LazyLock<i64> = std::sync::LazyLock::new(steady_now_ns);

#[cfg(not(windows))]
fn steady_elapsed_ns() -> i64 {
    steady_now_ns() - *STEADY_START_NS
}

#[cfg(windows)]
fn steady_elapsed_ns() -> i64 {
    use std::{sync::LazyLock, time::Instant};

    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    i64::try_from(START.elapsed().as_nanos()).unwrap_or(i64::MAX)
}

/// `appSecondsSlow`/`appSeconds`: `GetSteadySeconds()`'s conversion from
/// elapsed nanoseconds to a `double` of seconds. The built object's
/// disassembly shows a real `fdiv`-by-1e9, not a multiply by a reciprocal;
/// replicated here as a literal division to stay bit-exact. Returns the raw
/// seconds value; the caller wraps it in an `FTime` the same way
/// `appProcessSeconds` already does.
pub fn seconds_slow() -> f64 {
    (steady_elapsed_ns() as f64) / 1_000_000_000.0
}

/// Native `appSeconds()` after its exact eight-byte FTime construction.
#[inline]
pub fn seconds() -> i64 {
    crate::time::from_double(seconds_slow())
}

/// Native `appProcessSeconds()` after its exact FTime construction.
#[inline]
pub fn process_time() -> i64 {
    crate::time::from_double(process_seconds())
}

/// `appCycles`: elapsed nanoseconds since the shared start, floored at 0 for
/// a (unreachable in practice) negative delta, then truncated to the low 32
/// bits -- the original's documented 32-bit wraparound.
pub fn cycles() -> u32 {
    let elapsed = steady_elapsed_ns();
    if elapsed < 0 { 0 } else { elapsed as u32 }
}

/// `appPlatformPreInit`'s `GSecondsPerCycle = (FLOAT)(period::num/period::den)`.
/// `steady_clock::period` is `std::nano` (`ratio<1,1'000'000'000>`) on both
/// libc++ and libstdc++, so this constant needs no platform `cfg`.
pub fn seconds_per_cycle() -> f32 {
    (1.0_f64 / 1_000_000_000.0_f64) as f32
}

/// `GetFileAgeDays`'s encode/normalize/`stat`/`difftime`/`appRound` steps
/// (`Core/Src/UnUnix.cpp`, used by the file-cache cleaning pass). Returns 0
/// if `stat` fails, matching the original.
///
/// # Safety
/// `filename` must be a readable NUL-terminated TCHAR string. `services`
/// must satisfy its documented leaf contract.
#[cfg(not(windows))]
pub unsafe fn file_age_days(
    services: &Hp2UnixTextServices,
    filename: *const Tchar,
) -> Result<i32, i32> {
    // SAFETY: `filename`/`services` are valid by contract.
    let filename_utf8 = unsafe { unix_text::to_utf8(services, filename) }?;
    // SAFETY: `filename_utf8` is a fresh NUL-terminated native allocation.
    unsafe { unix_text::normalize_path(filename_utf8) };
    let mut file_info: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `filename_utf8` is NUL-terminated; `file_info` is a valid out-param.
    let stat_result = unsafe { libc::stat(filename_utf8.cast(), &mut file_info) };
    // SAFETY: `filename_utf8` came from the native system allocator.
    unsafe { libc::free(filename_utf8.cast()) };
    if stat_result != 0 {
        return Ok(0);
    }
    let mut current_time: libc::time_t = 0;
    // SAFETY: a valid writable `time_t` out-param.
    unsafe { libc::time(&mut current_time) };
    // SAFETY: a plain `difftime` call on two already-valid `time_t` values.
    let diff_seconds = unsafe { libc::difftime(current_time, file_info.st_mtime) } as f32;
    // `appRound` truncates toward zero (see `sleep`'s comment above).
    Ok((diff_seconds / 60.0f32 / 60.0f32 / 24.0f32) as i32)
}

/// Returns the file's age in whole days, or zero when its timestamp is unavailable.
///
/// # Safety
/// `filename` is readable and NUL-terminated; `services` satisfies its leaf contract.
#[cfg(windows)]
pub unsafe fn file_age_days(
    services: &Hp2UnixTextServices,
    filename: *const Tchar,
) -> Result<i32, i32> {
    let Some(modified) = (unsafe { windows_modified_seconds(services, filename) })? else {
        return Ok(0);
    };
    // SAFETY: A null argument asks the CRT to return the timestamp directly.
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let diff_seconds = (now - modified) as f32;
    Ok((diff_seconds / 60.0f32 / 60.0f32 / 24.0f32) as i32)
}
