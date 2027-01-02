//! C-locale string operations on the engine's 32-bit character storage.

use super::Tchar;
use std::ptr;

pub(crate) use ::libc::atof;

pub(crate) unsafe fn wcslen(source: *const Tchar) -> usize {
    let mut length = 0;
    // SAFETY: The input is a readable terminated wide string.
    while unsafe { *source.add(length) } != 0 {
        length += 1;
    }
    length
}

pub(crate) unsafe fn wcscpy(dest: *mut Tchar, source: *const Tchar) -> *mut Tchar {
    // SAFETY: Caller supplies disjoint buffers and room for the terminator.
    unsafe { ptr::copy_nonoverlapping(source, dest, wcslen(source) + 1) };
    dest
}

pub(crate) unsafe fn wcsncpy(dest: *mut Tchar, source: *const Tchar, count: usize) -> *mut Tchar {
    for index in 0..count {
        // SAFETY: Both pointers are readable/writable within count until source NUL.
        let unit = unsafe { *source.add(index) };
        if unit == 0 {
            unsafe { dest.add(index).write_bytes(0, count - index) };
            break;
        }
        unsafe { dest.add(index).write(unit) };
    }
    dest
}

pub(crate) unsafe fn wcscat(dest: *mut Tchar, source: *const Tchar) -> *mut Tchar {
    // SAFETY: The caller provides the concatenation capacity and disjoint source.
    unsafe { wcscpy(dest.add(wcslen(dest)), source) };
    dest
}

pub(crate) unsafe fn wcsstr(source: *const Tchar, needle: *const Tchar) -> *mut Tchar {
    // SAFETY: Both strings are readable through their terminators.
    let haystack = unsafe { std::slice::from_raw_parts(source, wcslen(source)) };
    let needle = unsafe { std::slice::from_raw_parts(needle, wcslen(needle)) };
    if needle.is_empty() {
        return source.cast_mut();
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
        .map_or(ptr::null_mut(), |index| source.wrapping_add(index).cast_mut())
}

pub(crate) unsafe fn wcschr(source: *const Tchar, search: Tchar) -> *mut Tchar {
    // Include the terminating NUL in the search domain.
    let units = unsafe { std::slice::from_raw_parts(source, wcslen(source) + 1) };
    units
        .iter()
        .position(|&unit| unit == search)
        .map_or(ptr::null_mut(), |index| source.wrapping_add(index).cast_mut())
}

pub(crate) fn towlower(value: Tchar) -> Tchar {
    if (65..=90).contains(&value) { value + 32 } else { value }
}

pub(crate) fn towupper(value: Tchar) -> Tchar {
    if (97..=122).contains(&value) { value - 32 } else { value }
}

unsafe fn compare(left: *const Tchar, right: *const Tchar, count: usize, fold: fn(Tchar) -> Tchar) -> i32 {
    for index in 0..count {
        // SAFETY: Both caller-provided strings are readable until a mismatch, NUL, or count.
        let (a, b) = unsafe { (fold(*left.add(index)), fold(*right.add(index))) };
        if a != b {
            return if a < b { -1 } else { 1 };
        }
        if a == 0 {
            break;
        }
    }
    0
}

pub(crate) unsafe fn wcscmp(left: *const Tchar, right: *const Tchar) -> i32 {
    unsafe { wcsncmp(left, right, usize::MAX) }
}

pub(crate) unsafe fn wcsncmp(left: *const Tchar, right: *const Tchar, count: usize) -> i32 {
    unsafe { compare(left, right, count, std::convert::identity) }
}

pub(crate) unsafe fn wcscasecmp(left: *const Tchar, right: *const Tchar) -> i32 {
    unsafe { wcsncasecmp(left, right, usize::MAX) }
}

pub(crate) unsafe fn wcsncasecmp(left: *const Tchar, right: *const Tchar, count: usize) -> i32 {
    unsafe { compare(left, right, count, towlower) }
}

pub(crate) unsafe fn wcstol(source: *const Tchar, end: *mut *mut Tchar, base: i32) -> i64 {
    // Non-ASCII units stop a C-locale integer parse. Keeping one byte per
    // parsed unit lets us map the CRT cursor back into the original string.
    let units = unsafe { std::slice::from_raw_parts(source, wcslen(source)) };
    let bytes: Vec<u8> = units
        .iter()
        .copied()
        .take_while(|unit| (1..=127).contains(unit))
        .map(|unit| unit as u8)
        .chain([0])
        .collect();
    let mut parsed_end = bytes.as_ptr().cast_mut().cast();
    // SAFETY: bytes is terminated, and parsed_end is a writable cursor slot.
    let value = unsafe { ::libc::strtoll(bytes.as_ptr().cast(), &mut parsed_end, base) };
    if !end.is_null() {
        // SAFETY: The CRT's cursor belongs to bytes and each byte represents one wide unit.
        let consumed = unsafe { parsed_end.offset_from(bytes.as_ptr().cast()) };
        unsafe { end.write(source.offset(consumed).cast_mut()) };
    }
    value
}
