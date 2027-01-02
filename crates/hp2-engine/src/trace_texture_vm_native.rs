use hp2_abi::engine::generated::{AActor, UObject};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeResult},
    script_call::{CallValue, NativeCall},
};

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 1] = [FrameFreeNativeSpec {
    class_name: "Engine.Actor",
    function_name: "TraceTexture",
    native_index: Some(285),
    handler: trace_texture,
    default_for: None,
}];

/// `Texture TraceTexture(vector TraceEnd, vector TraceStart, out int Flags, optional bool bTraceDecals)`.
///
/// The texture owner reads the incoming `Flags` and writes it through the caller's lvalue, so it
/// receives that destination (or the call's own slot for a non-lvalue). The slot is then refreshed
/// from it so the call owner's copyback, which also runs after an error, restores the same value.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn trace_texture(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let end = call.vector(CallValue::Argument(0), 0)?;
    let start = call.vector(CallValue::Argument(1), 0)?;
    let flags = crate::engine_vm_native::out_address(call, 2)?.cast::<i32>();
    let trace_decals = call.boolean(CallValue::Argument(3), 0)?;
    unsafe {
        let texture = crate::trace_texture_owner::trace_texture(
            access,
            object.cast::<AActor>(),
            end,
            start,
            flags,
            trace_decals,
        );
        crate::engine_vm_native::refresh_out_slot(call, 2)?;
        call.set_object(CallValue::Return, 0, texture?.cast())
    }
}
