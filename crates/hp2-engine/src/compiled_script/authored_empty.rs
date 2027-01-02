//! Shared body for individually audited retail `Return Nothing` declarations.
use hp2_abi::engine::generated::{UFunction, UObject};
use hp2_core::{
    core_access::{CoreAccess, RuntimeResult},
    script_call::NativeCall,
};

/// Execute an individually bound, source-corroborated empty declaration.
///
/// # Safety
/// The caller must bind this only to a validated declaration whose original body
/// is `Return Nothing`, and supply the call owner's live rooted storage.
pub unsafe fn authored_empty(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    Ok(())
}
