//! Win32 filesystem leaves for the shared archive and file-manager policy.

use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

pub(crate) fn errno(error: &io::Error) -> i32 {
    match error.kind() {
        io::ErrorKind::NotFound => libc::ENOENT,
        io::ErrorKind::NotADirectory => libc::ENOTDIR,
        io::ErrorKind::AlreadyExists => libc::EEXIST,
        io::ErrorKind::CrossesDevices => libc::EXDEV,
        io::ErrorKind::PermissionDenied => libc::EACCES,
        io::ErrorKind::DirectoryNotEmpty => libc::ENOTEMPTY,
        io::ErrorKind::InvalidInput => libc::EINVAL,
        _ => libc::EIO,
    }
}

pub(crate) fn close(file: fs::File) -> Result<(), i32> {
    use std::os::windows::io::{IntoRawHandle, RawHandle};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CloseHandle(handle: RawHandle) -> i32;
    }
    // SAFETY: into_raw_handle transfers the handle to this call exactly once.
    if unsafe { CloseHandle(file.into_raw_handle()) } != 0 {
        Ok(())
    } else {
        Err(errno(&io::Error::last_os_error()))
    }
}

pub(crate) fn set_permissions(path: &Path, mode: u32) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    fs::set_permissions(path, permissions)
}

fn unix_time(seconds: i64, micros: i64) -> io::Result<SystemTime> {
    let invalid_time = || io::Error::new(io::ErrorKind::InvalidInput, "file time is out of range");
    let micros = u32::try_from(micros).ok().filter(|&value| value < 1_000_000).ok_or_else(invalid_time)?;
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let time = if seconds >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(whole)
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(whole)
    };
    time.and_then(|value| value.checked_add(Duration::from_micros(u64::from(micros))))
        .ok_or_else(invalid_time)
}

pub(crate) fn set_times(
    path: &Path,
    metadata: crate::unix_file_manager::Hp2UnixManagerMetadata,
) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let times = fs::FileTimes::new()
        .set_accessed(unix_time(metadata.access_seconds, metadata.access_microseconds)?)
        .set_modified(unix_time(metadata.modify_seconds, metadata.modify_microseconds)?);
    fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?
        .set_times(times)
}

pub(crate) fn manager_metadata(metadata: &fs::Metadata) -> crate::unix_file_manager::Hp2UnixManagerMetadata {
    use crate::unix_file_manager::Hp2UnixManagerMetadata;
    use std::os::windows::fs::MetadataExt;
    const UNIX_EPOCH_WINDOWS_SECONDS: i64 = 11_644_473_600;
    fn parts(ticks: u64) -> (i64, i64) {
        ((ticks / 10_000_000) as i64 - UNIX_EPOCH_WINDOWS_SECONDS, ((ticks % 10_000_000) / 10) as i64)
    }
    let (access_seconds, access_microseconds) = parts(metadata.last_access_time());
    let (modify_seconds, modify_microseconds) = parts(metadata.last_write_time());
    Hp2UnixManagerMetadata {
        size: metadata.len() as i64,
        mode: if metadata.permissions().readonly() { 0o444 } else { 0o644 },
        directory: i32::from(metadata.is_dir()),
        access_seconds,
        access_microseconds,
        modify_seconds,
        modify_microseconds,
    }
}

/// Matches the legacy wildcard operators used by registry and file searches.
pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<_> = pattern.chars().collect();
    let name: Vec<_> = name.chars().collect();
    let mut reachable = vec![false; name.len() + 1];
    reachable[0] = true;
    let mut cursor = 0;
    while cursor < pattern.len() {
        let symbol = pattern[cursor];
        cursor += 1;
        if symbol == '*' {
            for index in 1..reachable.len() {
                reachable[index] |= reachable[index - 1];
            }
            continue;
        }
        let mut literal = symbol;
        if symbol == '\\' {
            let Some(&escaped) = pattern.get(cursor) else { return false };
            literal = escaped;
            cursor += 1;
        }
        let mut class = None;
        if symbol == '[' {
            let negate = matches!(pattern.get(cursor), Some('!' | '^'));
            let start = cursor + usize::from(negate);
            let first_close = start + usize::from(pattern.get(start) == Some(&']'));
            if let Some(tail) = pattern.get(first_close..)
                && let Some(close) = tail.iter().position(|&unit| unit == ']')
            {
                let end = first_close + close;
                class = Some((&pattern[start..end], negate));
                cursor = end + 1;
            }
        }
        for index in (0..name.len()).rev() {
            let unit = name[index];
            let hit = match class {
                Some((class, negate)) => class_contains(class, unit) != negate,
                None => symbol == '?' || unit.eq_ignore_ascii_case(&literal),
            };
            reachable[index + 1] = reachable[index] && hit;
        }
        reachable[0] = false;
    }
    reachable[name.len()]
}

fn class_contains(mut class: &[char], unit: char) -> bool {
    let unit = unit.to_ascii_lowercase();
    while let Some((&first, rest)) = class.split_first() {
        if let ['-', last, tail @ ..] = rest {
            if (first.to_ascii_lowercase()..=last.to_ascii_lowercase()).contains(&unit) {
                return true;
            }
            class = tail;
        } else {
            if first.to_ascii_lowercase() == unit {
                return true;
            }
            class = rest;
        }
    }
    false
}
