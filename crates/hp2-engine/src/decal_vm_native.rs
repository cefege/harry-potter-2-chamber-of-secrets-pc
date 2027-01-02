//! Frame-free `Engine.Decal` native bindings.

use crate::decal_owner;
use hp2_abi::{
    FVector,
    engine::generated::{ADecal, UObject},
};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use std::ptr;

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 2] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Decal",
        function_name: "AttachDecal",
        native_index: None,
        handler: attach_decal,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Decal",
        function_name: "DetachDecal",
        native_index: None,
        handler: detach_decal,
        default_for: None,
    },
];

unsafe fn attach_decal(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let distance = call.float(CallValue::Argument(0), 0)?;
    // `P_GET_VECTOR_OPTX(DecalDir,FVector(0,0,0))`.
    let direction = if call.is_present(1)? {
        call.vector(CallValue::Argument(1), 0)?
    } else {
        FVector { x: 0.0, y: 0.0, z: 0.0 }
    };
    // The old frame adapter rejected a null result destination after evaluating the arguments.
    if call.value_address(CallValue::Return, 0).is_err() {
        return Err(RuntimeError::new("Null canonical ADecal.AttachDecal result"));
    }
    // The source initializes the UObject result before any callback can fail.
    unsafe {
        call.set_object(CallValue::Return, 0, ptr::null_mut())?;
    }
    let texture = unsafe { decal_owner::attach(access, object.cast::<ADecal>(), distance, direction)? };
    unsafe { call.set_object(CallValue::Return, 0, texture.cast())? };
    Ok(())
}

unsafe fn detach_decal(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { decal_owner::detach(access, object.cast::<ADecal>()) }
}
