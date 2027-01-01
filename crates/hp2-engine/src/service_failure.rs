//! Error type for policies that run through a native-layout service table.
//!
//! The ported level, mesh, pending-level and demo policies call `extern "C"`
//! service callbacks that report failure only as a non-zero status; the policy
//! stops at the first such failure. This type names that outcome without
//! adding data the original contract did not carry.

use core::fmt;

/// A native service callback reported failure (returned a non-zero status), or
/// a checked invariant of the original code failed; the operation stopped there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ServiceFailure;

impl fmt::Display for ServiceFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("native service callback reported failure")
    }
}

impl std::error::Error for ServiceFailure {}

/// [`hp2_core::native_text::scoped`] for policies that report [`ServiceFailure`].
///
/// # Safety
/// The same contract as `hp2_core::native_text::scoped`: `invoke` must call the
/// continuation at most once, with the context it received.
pub(crate) unsafe fn scoped<T>(
    invoke: impl FnOnce(*mut core::ffi::c_void, hp2_core::native_text::NativeScopeContinuation) -> i32,
    body: impl FnOnce(*mut core::ffi::c_void) -> Result<T, ServiceFailure>,
) -> Result<T, ServiceFailure> {
    let result = unsafe {
        hp2_core::native_text::scoped(invoke, |local| body(local).map_err(|ServiceFailure| ()))
    };
    result.map_err(|()| ServiceFailure)
}
