//! Abort-on-failure system allocator for `Core/Src/UnUnix.cpp`'s platform
//! bootstrap helpers (`appUnixSystemMalloc`/`appUnixSystemRealloc`). Every
//! other Unix-platform Rust leaf in this port that previously grew a native
//! buffer through those two C++ functions calls these instead.

use std::ffi::c_void;
use std::io::Write;

/// `appUnixSystemMalloc`: `malloc(Size ? Size : 1)`, aborting on failure.
///
/// # Safety
/// None beyond the normal system allocator contract. The returned pointer is
/// non-null and must be released with native libc `free`.
pub unsafe fn system_malloc(size: usize) -> *mut c_void {
    // SAFETY: a zero-sized request becomes a 1-byte request, matching the
    // original `Size ? Size : 1`.
    let result = unsafe { libc::malloc(if size == 0 { 1 } else { size }) };
    if result.is_null() {
        abort_out_of_memory();
    }
    result
}

/// `appUnixSystemRealloc`: `realloc(Pointer, Size ? Size : 1)`, aborting on
/// failure.
///
/// # Safety
/// `pointer` must be null or a pointer previously returned by
/// [`system_malloc`]/`system_realloc` (or native libc `malloc`/`realloc`)
/// that has not yet been freed.
pub unsafe fn system_realloc(pointer: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: caller contract; a zero-sized request becomes 1 byte.
    let result = unsafe { libc::realloc(pointer, if size == 0 { 1 } else { size }) };
    if result.is_null() {
        abort_out_of_memory();
    }
    result
}

/// Allocate one block with the alignment of an owned engine record.
///
/// # Safety
/// `layout` describes the complete allocation. Release the result with
/// [`system_free_layout`] and the identical layout.
pub unsafe fn system_malloc_layout(layout: std::alloc::Layout) -> *mut c_void {
    if layout.align() <= MALLOC_ALIGNMENT {
        // SAFETY: The system allocator supports this alignment.
        return unsafe { system_malloc(layout.size()) };
    }
    // SAFETY: Layout guarantees a power-of-two alignment and the branch above
    // excludes alignments smaller than a pointer.
    let result = unsafe { allocate_aligned(layout.size().max(1), layout.align()) };
    if result.is_null() {
        abort_out_of_memory();
    }
    result
}

#[cfg(not(windows))]
const MALLOC_ALIGNMENT: usize = align_of::<u128>();
#[cfg(windows)]
const MALLOC_ALIGNMENT: usize = if cfg!(target_pointer_width = "64") { 16 } else { 8 };

#[cfg(not(windows))]
unsafe fn allocate_aligned(size: usize, alignment: usize) -> *mut c_void {
    let mut result = std::ptr::null_mut();
    // SAFETY: The caller guarantees a valid alignment; result is writable.
    if unsafe { libc::posix_memalign(&mut result, alignment, size) } != 0 {
        return std::ptr::null_mut();
    }
    result
}

#[cfg(windows)]
unsafe extern "C" {
    fn _aligned_malloc(size: usize, alignment: usize) -> *mut c_void;
    fn _aligned_free(pointer: *mut c_void);
}

#[cfg(windows)]
unsafe fn allocate_aligned(size: usize, alignment: usize) -> *mut c_void {
    // SAFETY: The caller guarantees a valid alignment.
    unsafe { _aligned_malloc(size, alignment) }
}

/// Release an aligned engine record using the allocator that created it.
///
/// # Safety
/// `pointer` is a live allocation from [`system_malloc_layout`] with this `layout`.
pub unsafe fn system_free_layout(pointer: *mut c_void, layout: std::alloc::Layout) {
    #[cfg(windows)]
    if layout.align() > MALLOC_ALIGNMENT {
        // SAFETY: The matching layout identifies an _aligned_malloc allocation.
        unsafe { _aligned_free(pointer) };
        return;
    }
    #[cfg(not(windows))]
    let _ = layout;
    // SAFETY: All other allocations are compatible with libc free.
    unsafe { libc::free(pointer) };
}

/// `fputs("Unreal: out of memory in Unix platform bootstrap\n", stderr); abort();`
fn abort_out_of_memory() -> ! {
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(b"Unreal: out of memory in Unix platform bootstrap\n");
    drop(stderr);
    std::process::abort();
}
