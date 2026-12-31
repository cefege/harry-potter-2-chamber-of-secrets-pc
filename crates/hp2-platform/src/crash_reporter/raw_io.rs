//! Allocation-free file and stderr output for the fault path: a POSIX signal handler or a
//! Windows unhandled-exception filter.
//!
//! Paths are NUL-terminated byte strings held in static storage. On Windows they are UTF-8
//! and are widened into a static UTF-16 buffer, so callers must be the latched single
//! writer of the fault path (or run before any fault handler is armed).

pub(super) enum Created {
    File(RawFile),
    /// Exclusive creation found an existing file.
    Exists,
    Failed,
}

#[cfg(unix)]
mod imp {
    use super::Created;

    pub(in super::super) struct RawFile(libc::c_int);

    /// Creates (or with `exclusive`, newly creates) `path_z`, which must end with a NUL.
    pub(in super::super) fn create(path_z: &[u8], exclusive: bool) -> Created {
        if path_z.last() != Some(&0) {
            return Created::Failed;
        }
        let mode = if exclusive {
            libc::O_EXCL
        } else {
            libc::O_TRUNC
        };
        // SAFETY: `path_z` is NUL-terminated.
        let fd = unsafe {
            libc::open(
                path_z.as_ptr().cast(),
                libc::O_WRONLY | libc::O_CREAT | mode | libc::O_CLOEXEC,
                0o644 as libc::c_uint,
            )
        };
        if fd >= 0 {
            Created::File(RawFile(fd))
        } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
            Created::Exists
        } else {
            Created::Failed
        }
    }

    impl RawFile {
        pub(in super::super) fn write_all(&self, bytes: &[u8]) {
            let mut off = 0;
            while off < bytes.len() {
                // SAFETY: `off..len` lies inside `bytes`.
                let wrote = unsafe {
                    libc::write(self.0, bytes.as_ptr().add(off).cast(), bytes.len() - off)
                };
                if wrote <= 0 {
                    break;
                }
                off += wrote as usize;
            }
        }

        pub(in super::super) fn sync(&self) {
            // SAFETY: `self.0` is an open descriptor.
            unsafe { libc::fsync(self.0) };
        }
    }

    impl Drop for RawFile {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an open descriptor owned by this value.
            unsafe { libc::close(self.0) };
        }
    }

    pub(in super::super) fn stderr(bytes: &[u8]) {
        // SAFETY: a slice is readable for its length; the result is ignored like the
        // original's unchecked write(2, ...) calls.
        unsafe { libc::write(2, bytes.as_ptr().cast(), bytes.len()) };
    }

    pub(in super::super) fn pid() -> u64 {
        // SAFETY: getpid(2) is async-signal-safe.
        unsafe { libc::getpid() as u64 }
    }

    pub(in super::super) fn now_unix() -> i64 {
        // SAFETY: time(2) with a null out-pointer is async-signal-safe.
        i64::from(unsafe { libc::time(std::ptr::null_mut()) })
    }
}

#[cfg(windows)]
mod imp {
    use super::super::shared::Bytes;
    use super::Created;
    use std::cell::UnsafeCell;
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_FILE_EXISTS, GENERIC_READ, GENERIC_WRITE, HANDLE,
    };
    use windows::Win32::Storage::FileSystem::{
        CREATE_ALWAYS, CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_BEGIN,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, GetFileSizeEx,
        OPEN_EXISTING, ReadFile, SetFilePointerEx, WriteFile,
    };
    use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    use windows::core::{HRESULT, PCWSTR};

    /// Longest path, in UTF-16 units, the fault path opens (the long-path limit).
    const WIDE_CAPACITY: usize = 32_768;

    struct Wide(UnsafeCell<[u16; WIDE_CAPACITY]>);
    // SAFETY: only the fault path's latched single writer (or install code that runs before
    // any fault handler is armed) uses it, one call at a time.
    unsafe impl Sync for Wide {}
    static WIDE: Wide = Wide(UnsafeCell::new([0; WIDE_CAPACITY]));

    /// Widens a NUL-terminated UTF-8 path into `WIDE`; `None` if it is not UTF-8 or too long.
    fn widen(path_z: &[u8]) -> Option<PCWSTR> {
        let (&0, path) = path_z.split_last()? else {
            return None;
        };
        let text = std::str::from_utf8(path).ok()?;
        // SAFETY: single user at a time, per the type's documentation.
        let wide = unsafe { &mut *WIDE.0.get() };
        let mut len = 0;
        for unit in text.encode_utf16() {
            *wide.get_mut(len)? = unit;
            len += 1;
        }
        *wide.get_mut(len)? = 0;
        Some(PCWSTR(wide.as_ptr()))
    }

    pub(in super::super) struct RawFile(HANDLE);

    /// Creates (or with `exclusive`, newly creates) `path_z`, which must end with a NUL.
    pub(in super::super) fn create(path_z: &[u8], exclusive: bool) -> Created {
        let Some(path) = widen(path_z) else {
            return Created::Failed;
        };
        let disposition = if exclusive { CREATE_NEW } else { CREATE_ALWAYS };
        // SAFETY: `path` points at the NUL-terminated wide path in `WIDE`.
        match unsafe {
            CreateFileW(
                path,
                GENERIC_WRITE.0,
                FILE_SHARE_READ,
                None,
                disposition,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        } {
            Ok(handle) => Created::File(RawFile(handle)),
            Err(error) if error.code() == HRESULT::from_win32(ERROR_FILE_EXISTS.0) => {
                Created::Exists
            }
            Err(_) => Created::Failed,
        }
    }

    fn write_handle(handle: HANDLE, bytes: &[u8]) {
        let mut off = 0;
        while off < bytes.len() {
            let chunk = &bytes[off..bytes.len().min(off + (1 << 20))];
            let mut wrote = 0u32;
            // SAFETY: `handle` is open for writing and `wrote` is a valid out-pointer.
            if unsafe { WriteFile(handle, Some(chunk), Some(&mut wrote), None) }.is_err()
                || wrote == 0
            {
                break;
            }
            off += wrote as usize;
        }
    }

    impl RawFile {
        pub(in super::super) fn write_all(&self, bytes: &[u8]) {
            write_handle(self.0, bytes);
        }

        pub(in super::super) fn sync(&self) {
            // SAFETY: `self.0` is an open file handle.
            let _ = unsafe { FlushFileBuffers(self.0) };
        }
    }

    impl Drop for RawFile {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an open handle owned by this value.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// Reads up to `N` bytes from the end of the NUL-terminated `path_z` into `into` and
    /// records the length and UTF-16LE (BOM) flag, like the POSIX engine-log tail.
    pub(in super::super) fn read_tail<const N: usize>(
        path_z: &[u8],
        into: &Bytes<N>,
    ) -> Option<usize> {
        use super::super::shared::{LOG_TAIL_LEN, LOG_TAIL_UTF16};
        let path = widen(path_z)?;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        // SAFETY: `path` points at the NUL-terminated wide path in `WIDE`.
        let handle = unsafe {
            CreateFileW(
                path,
                GENERIC_READ.0,
                share,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .ok()?;
        let file = RawFile(handle);
        let mut size = 0i64;
        // SAFETY: open handle and valid out-pointer.
        unsafe { GetFileSizeEx(file.0, &mut size) }.ok()?;
        let mut bom = [0u8; 2];
        let mut got = 0u32;
        // SAFETY: open handle, 2-byte destination and valid out-pointer.
        let utf16 = unsafe { ReadFile(file.0, Some(&mut bom), Some(&mut got), None) }.is_ok()
            && got == 2
            && bom == [0xFF, 0xFE];
        LOG_TAIL_UTF16.store(utf16, Ordering::SeqCst);
        let mut start = size.saturating_sub(N as i64).max(0);
        if utf16 {
            start &= !1;
        }
        // SAFETY: open handle.
        unsafe { SetFilePointerEx(file.0, start, None, FILE_BEGIN) }.ok()?;
        let mut total = 0usize;
        while total < N {
            let mut got = 0u32;
            // SAFETY: the destination range lies inside `into`'s N bytes.
            let chunk = unsafe { std::slice::from_raw_parts_mut(into.ptr().add(total), N - total) };
            if unsafe { ReadFile(file.0, Some(chunk), Some(&mut got), None) }.is_err() || got == 0 {
                break;
            }
            total += got as usize;
        }
        LOG_TAIL_LEN.store(total, Ordering::SeqCst);
        Some(total)
    }

    pub(in super::super) fn stderr(bytes: &[u8]) {
        // SAFETY: GetStdHandle has no preconditions; a missing console yields an invalid or
        // null handle, which is skipped.
        if let Ok(handle) = unsafe { GetStdHandle(STD_ERROR_HANDLE) }
            && !handle.is_invalid()
            && !handle.0.is_null()
        {
            write_handle(handle, bytes);
        }
    }

    pub(in super::super) fn pid() -> u64 {
        u64::from(std::process::id())
    }

    pub(in super::super) fn now_unix() -> i64 {
        // GetSystemTimePreciseAsFileTime: no allocation, no locks.
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            })
    }
}

#[cfg(windows)]
pub(super) use imp::read_tail;
pub(super) use imp::{RawFile, create, now_unix, pid, stderr};
