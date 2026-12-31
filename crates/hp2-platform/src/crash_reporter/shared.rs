//! Configuration, static storage and JSON building shared by the POSIX and Windows reporters.
//!
//! Everything here is usable on the fault path (a POSIX signal handler or a Windows
//! unhandled-exception filter): fixed-size statics, no allocation, no locks, no panics.

use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

pub(super) const MAX_FRAMES: usize = 64;
pub(super) const LOG_TAIL_BYTES: usize = 16384;
pub(super) const REPORT_CAPACITY: usize = 262_144;
pub(super) const PROCESS_NAME_CAPACITY: usize = 128;
pub(super) const LOG_HINT_CAPACITY: usize = 1024;
pub(super) const IMAGE_PATH_CAPACITY: usize = 1024;
pub(super) const STR_SCAN_CAP: usize = 4096;

/// Configuration passed by the launcher (`hp2_game`) and `UCC`.
#[repr(C)]
pub struct Hp2CrashReporterConfig {
    /// Human-readable process label embedded in reports ("hp2_game", "UCC").
    pub process_name: *const c_char,
    /// Engine log filename under the user root (e.g. "HarryPotter2.log");
    /// its tail is embedded into every report.
    pub log_file_base: *const c_char,
    /// Optional wall-clock deadline from install time. 0 disables.
    pub watchdog_seconds: f64,
}

/// Fixed-size byte storage shared between the install path and the signal
/// handler. Access is unsynchronized by design, exactly like the C++ statics:
/// install writes happen before handlers are armed, and the handler path is
/// serialized by `REPORT_WRITTEN`.
pub(super) struct Bytes<const N: usize>(UnsafeCell<[u8; N]>);

// SAFETY: see the type's documentation; accesses follow the original's
// install-then-arm ordering and the single-writer `REPORT_WRITTEN` latch.
unsafe impl<const N: usize> Sync for Bytes<N> {}

impl<const N: usize> Bytes<N> {
    pub(super) const fn new() -> Self {
        Self(UnsafeCell::new([0; N]))
    }

    pub(super) fn ptr(&self) -> *mut u8 {
        self.0.get().cast()
    }

    /// Byte at `index`, or 0 past the end.
    pub(super) fn at(&self, index: usize) -> u8 {
        if index < N {
            // SAFETY: in bounds; plain byte read of static storage.
            unsafe { *self.ptr().add(index) }
        } else {
            0
        }
    }

    pub(super) fn set(&self, index: usize, value: u8) {
        if index < N {
            // SAFETY: in bounds; plain byte write of static storage.
            unsafe { *self.ptr().add(index) = value };
        }
    }

    /// Length up to the first NUL (capped like `StrLen`).
    pub(super) fn c_len(&self) -> usize {
        // SAFETY: the storage is always NUL-terminated within N (writers
        // keep at least one trailing zero) or the scan stops at N.
        unsafe { str_len(self.ptr().cast(), N) }
    }

    /// The bytes before the first NUL.
    pub(super) fn text(&self) -> &[u8] {
        // SAFETY: `c_len` stays within the N bytes of this static storage.
        unsafe { std::slice::from_raw_parts(self.ptr(), self.c_len()) }
    }

    /// The bytes up to and including the first NUL (all N bytes when there is none, which
    /// `raw_io` rejects as unterminated).
    pub(super) fn text_z(&self) -> &[u8] {
        // SAFETY: at most N bytes of this static storage.
        unsafe { std::slice::from_raw_parts(self.ptr(), (self.c_len() + 1).min(N)) }
    }
}

pub(super) struct Report {
    buf: Bytes<REPORT_CAPACITY>,
    len: UnsafeCell<usize>,
}

// SAFETY: only touched by the latched single writer in `write_report`.
unsafe impl Sync for Report {}

impl Report {
    /// Empties the report.
    ///
    /// # Safety
    /// Caller is the latched single writer.
    pub(super) unsafe fn clear(&self) {
        // SAFETY: forwarded caller guarantee.
        unsafe { *self.len.get() = 0 };
        self.buf.set(0, 0);
    }

    /// The report built so far.
    ///
    /// # Safety
    /// Caller is the latched single writer.
    pub(super) unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: forwarded caller guarantee; `len` never exceeds the buffer.
        unsafe { std::slice::from_raw_parts(self.buf.ptr(), *self.len.get()) }
    }
}

pub(super) static REPORT: Report = Report {
    buf: Bytes::new(),
    len: UnsafeCell::new(0),
};
pub(super) static PROCESS_NAME: Bytes<PROCESS_NAME_CAPACITY> = Bytes::new();
pub(super) static LOG_HINT: Bytes<LOG_HINT_CAPACITY> = Bytes::new();
pub(super) static LOG_TAIL: Bytes<LOG_TAIL_BYTES> = Bytes::new();
/// Bytes of `LOG_TAIL` filled by the last report, and whether they are UTF-16LE (BOM seen).
pub(super) static LOG_TAIL_LEN: AtomicUsize = AtomicUsize::new(0);
pub(super) static LOG_TAIL_UTF16: AtomicBool = AtomicBool::new(false);

pub(super) struct Frames(pub(super) UnsafeCell<[*mut c_void; MAX_FRAMES]>);
// SAFETY: written only by the latched single writer in `write_report`.
unsafe impl Sync for Frames {}
pub(super) static FRAMES: Frames = Frames(UnsafeCell::new([std::ptr::null_mut(); MAX_FRAMES]));
// Captured at fault time (signal context) and install time (dladdr); plain
// integer statics keep the handler path async-signal-safe.
pub(super) static FAULT_ADDR: AtomicU64 = AtomicU64::new(0);
pub(super) static FAULT_PC: AtomicU64 = AtomicU64::new(0);
pub(super) static IMAGE_BASE: AtomicU64 = AtomicU64::new(0);
pub(super) static IMAGE_PATH: Bytes<IMAGE_PATH_CAPACITY> = Bytes::new();

/// `StrLen`: 0 for null, else bytes up to the first NUL, capped at `cap`
/// (and never past `STR_SCAN_CAP`).
///
/// # Safety
/// `s` must be null or readable up to the first NUL or `cap` bytes.
pub(super) unsafe fn str_len(s: *const c_char, cap: usize) -> usize {
    if s.is_null() {
        return 0;
    }
    let cap = cap.min(STR_SCAN_CAP);
    let mut n = 0;
    // SAFETY: caller guarantees readability up to NUL or `cap`.
    while n < cap && unsafe { *s.add(n) } != 0 {
        n += 1;
    }
    n
}

/// Copies `n` bytes of `src` into `dst` starting at `offset` (bounded by `dst`).
///
/// # Safety
/// `src` must be readable for `n` bytes.
pub(super) unsafe fn copy_into<const N: usize>(
    dst: &Bytes<N>,
    offset: usize,
    src: *const u8,
    n: usize,
) {
    for i in 0..n {
        // SAFETY: caller guarantees `src` readable for `n` bytes.
        dst.set(offset + i, unsafe { *src.add(i) });
    }
}

/// Appends into the report; silently truncates at capacity.
///
/// # Safety
/// `text` must be readable for `n` bytes; caller is the latched writer.
pub(super) unsafe fn append(text: *const u8, n: usize) {
    // SAFETY: latched single writer.
    let len = unsafe { &mut *REPORT.len.get() };
    if *len >= REPORT_CAPACITY - 1 {
        return;
    }
    let n = n.min(REPORT_CAPACITY - 1 - *len);
    // SAFETY: forwarded caller guarantee.
    unsafe { copy_into(&REPORT.buf, *len, text, n) };
    *len += n;
    REPORT.buf.set(*len, 0);
}

pub(super) fn append_bytes(text: &[u8]) {
    // SAFETY: a slice is readable for its length.
    unsafe { append(text.as_ptr(), text.len()) };
}

/// `AppendC` of a NUL-terminated C string (StrLen-capped).
///
/// # Safety
/// `text` must be null or NUL-terminated within `STR_SCAN_CAP` bytes.
pub(super) unsafe fn append_c(text: *const c_char) {
    // SAFETY: forwarded caller guarantee.
    unsafe { append(text.cast(), str_len(text, STR_SCAN_CAP)) };
}

/// Decimal number (the POSIX report's signal number).
#[cfg(unix)]
pub(super) fn append_u64(mut value: u64) {
    let mut buf = [0u8; 24];
    let mut p = buf.len() - 1;
    loop {
        p -= 1;
        buf[p] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    let end = buf.len() - 1;
    append_bytes(&buf[p..end]);
}

pub(super) fn append_hex(mut value: usize) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 20];
    let mut p = buf.len() - 1;
    loop {
        p -= 1;
        buf[p] = DIGITS[value & 0xF];
        value >>= 4;
        if value == 0 {
            break;
        }
    }
    append_bytes(b"0x");
    let end = buf.len() - 1;
    append_bytes(&buf[p..end]);
}

/// Appends the first `total` bytes of `LOG_TAIL` as an escaped `log_tail` JSON string.
pub(super) fn append_log_tail_json(total: usize) {
    append_bytes(b",\"log_tail\":\"");
    for i in 0..total {
        let c = LOG_TAIL.at(i);
        if c == b'"' {
            append_bytes(b"\\\"");
        } else if c == b'\\' {
            append_bytes(b"\\\\");
        } else if c >= 0x20 && c != 0x7F {
            append_bytes(&[c]);
        } else if c == b'\n' || c == b'\r' || c == b'\t' {
            append_bytes(b" ");
        }
    }
    append_bytes(b"\"");
}
