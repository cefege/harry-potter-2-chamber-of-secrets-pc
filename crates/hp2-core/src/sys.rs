//! Core's operating-system seam (Docs/RUST_STYLE.md, "OS conditionals").
//!
//! Core code outside the platform modules (`ansi`, `ansi_windows`, `unix_*`,
//! `windows_files` and this one) does not test the target: it calls the OS-neutral
//! functions and reads the capability constants here. Crates above Core (`hp2-audio`,
//! `hp2-engine`, ...) use the same constants for the same questions. OS services with
//! their own owner (windows, input, dialogs, crash logs) belong in `hp2-platform`, which
//! Core does not depend on.

/// Whether the target can start OS threads. The browser (wasm) build has none, so work
/// that would run on a worker completes on the calling thread instead.
pub const HAS_THREADS: bool = !cfg!(target_family = "wasm");

/// Native paths have UNC names (`\\server\share`), so path normalization keeps a doubled
/// separator at the start instead of collapsing it.
pub const UNC_PATHS: bool = cfg!(windows);

/// The native platform's package-excluded dynamic-library suffix, including NUL.
pub fn dll_extension() -> &'static [u32] {
    if cfg!(target_os = "macos") { crate::lit!(".dylib") } else { crate::lit!(".so") }
}

/// Applies the platform's file-search wildcard rules to terminated UTF-8 names.
pub fn filename_matches(pattern: &std::ffi::CStr, name: &std::ffi::CStr) -> bool {
    #[cfg(not(windows))]
    {
        // SAFETY: Both names are readable and terminated through the call.
        unsafe { libc::fnmatch(pattern.as_ptr(), name.as_ptr(), 0) == 0 }
    }
    #[cfg(windows)]
    {
        matches!((pattern.to_str(), name.to_str()), (Ok(pattern), Ok(name))
            if crate::windows_files::matches(pattern, name))
    }
}

/// A path from the narrow bytes the bootstrap path policy returns: the bytes themselves
/// on Unix, UTF-8 text on Windows (`None` when they are not).
#[cfg(not(windows))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

/// A path from the narrow bytes the bootstrap path policy returns: the bytes themselves
/// on Unix, UTF-8 text on Windows (`None` when they are not).
#[cfg(windows)]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Option<std::path::PathBuf> {
    std::str::from_utf8(bytes).map(std::path::PathBuf::from).ok()
}

/// Restricts a file that `options` will create to its owner (mode 0600) where the file
/// system has Unix permissions; elsewhere the options are unchanged.
pub(crate) fn create_owner_only(options: &mut std::fs::OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = options;
}

/// Opens the closed temporary file for [`std::fs::File::sync_all`].
///
/// Unix `fsync` accepts a read-only descriptor, so this stays a plain read-only open
/// there. On Windows `sync_all` is `FlushFileBuffers`, which requires a handle with
/// `GENERIC_WRITE` access and fails with `ERROR_ACCESS_DENIED` on the read-only handle
/// `File::open` returns; open the existing file for writing (no create, no truncate).
pub(crate) fn open_for_sync(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        std::fs::OpenOptions::new().write(true).open(path)
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(path)
    }
}

/// Closes `file` through the OS and reports whether the close succeeded.
#[cfg(not(windows))]
pub(crate) fn close_file(file: std::fs::File) -> bool {
    use std::os::fd::IntoRawFd;

    // SAFETY: `into_raw_fd` transfers the open descriptor to this function.
    unsafe { libc::close(file.into_raw_fd()) == 0 }
}

/// Closes `file` through the OS and reports whether the close succeeded.
#[cfg(windows)]
pub(crate) fn close_file(file: std::fs::File) -> bool {
    use std::os::windows::io::{IntoRawHandle, RawHandle};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CloseHandle(handle: RawHandle) -> i32;
    }

    // SAFETY: `into_raw_handle` transfers the open file handle to this function.
    unsafe { CloseHandle(file.into_raw_handle()) != 0 }
}

/// Fills `bytes` from the operating system's random source; the error is its context.
#[cfg(not(windows))]
pub(crate) fn fill_random(bytes: &mut [u8; 16]) -> Result<(), String> {
    use std::io::Read;

    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(bytes))
        .map_err(|error| error.to_string())
}

/// Fills `bytes` from the operating system's random source; the error is its context.
#[cfg(windows)]
pub(crate) fn fill_random(bytes: &mut [u8; 16]) -> Result<(), String> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(algorithm: *mut std::ffi::c_void, buffer: *mut u8, length: u32, flags: u32)
        -> i32;
    }

    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    // SAFETY: System-preferred RNG mode requires a null algorithm handle.
    // The buffer is writable for the supplied length throughout the call.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(format!("BCryptGenRandom returned NTSTATUS {status:#010x}"));
    }
    Ok(())
}

/// The process's peak resident set size in bytes, where the OS reports it.
#[cfg(unix)]
pub(crate) fn peak_process_rss_bytes() -> Option<u64> {
    // SAFETY: getrusage initializes this structure and does not retain its pointer.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let rss = u64::try_from(usage.ru_maxrss).ok()?;
    #[cfg(target_os = "macos")]
    {
        Some(rss)
    }
    #[cfg(not(target_os = "macos"))]
    {
        rss.checked_mul(1024)
    }
}

/// The process's peak resident set size in bytes, where the OS reports it.
#[cfg(not(unix))]
pub(crate) fn peak_process_rss_bytes() -> Option<u64> {
    None
}

/// The localization file to open for `path`. Browser MEMFS is case-sensitive, and retail
/// scripts spell package names independently of the disc filenames, so the browser
/// recovers an unambiguous case-insensitive match; elsewhere `path` is used as is.
#[cfg(target_os = "emscripten")]
pub(crate) fn localization_path(
    path: std::path::PathBuf,
) -> crate::core_access::RuntimeResult<std::path::PathBuf> {
    let Some((parent, name)) = path.parent().zip(path.file_name().and_then(|name| name.to_str())) else {
        return Ok(path);
    };
    match std::fs::symlink_metadata(&path) {
        Ok(_) => return Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(crate::core_config::io_error("failed to inspect localization", &path, error));
        }
    }
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(path),
        Err(error) => {
            return Err(crate::core_config::io_error("failed to list localization directory", parent, error));
        }
    };
    let mut matched = None;
    for entry in entries {
        let entry = entry.map_err(|error| {
            crate::core_config::io_error("failed to read localization directory", parent, error)
        })?;
        if entry.file_name().to_str().is_some_and(|candidate| candidate.eq_ignore_ascii_case(name)) {
            if matched.is_some() {
                return Err(crate::core_access::RuntimeError::new("Ambiguous localization filename")
                    .with_context(&path.display().to_string()));
            }
            matched = Some(entry.path());
        }
    }
    Ok(matched.unwrap_or(path))
}

/// The localization file to open for `path`. Browser MEMFS is case-sensitive, and retail
/// scripts spell package names independently of the disc filenames, so the browser
/// recovers an unambiguous case-insensitive match; elsewhere `path` is used as is.
#[cfg(not(target_os = "emscripten"))]
pub(crate) fn localization_path(
    path: std::path::PathBuf,
) -> crate::core_access::RuntimeResult<std::path::PathBuf> {
    Ok(path)
}
