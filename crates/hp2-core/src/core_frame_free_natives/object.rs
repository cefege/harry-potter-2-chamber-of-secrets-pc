//! Object, name and class identity natives.

use super::{ARG0, ARG1, RETURN};
use crate::core_access::{CoreAccess, RuntimeResult};
use crate::vm_string;
use hp2_abi::engine::generated::{UClass, UField, UObject};

use crate::script_call::NativeCall;

/// `EqualEqual_ObjectObject`/`NotEqual_ObjectObject`: full-width pointer identity.
pub(super) unsafe fn object_identity<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.object(ARG0, 0)?;
    let b = call.object(ARG1, 0)?;
    call.set_boolean(RETURN, 0, vm_string::identity(OP, a as usize, b as usize) != 0)
}

/// `EqualEqual_NameName`/`NotEqual_NameName`: 32-bit name index identity.
pub(super) unsafe fn name_identity<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = i32::from_ne_bytes(call.name(ARG0, 0)?);
    let b = i32::from_ne_bytes(call.name(ARG1, 0)?);
    call.set_boolean(RETURN, 0, vm_string::identity(OP, a as usize, b as usize) != 0)
}

/// `ClassIsChildOf(TestClass, ParentClass)`: null on either side is false.
pub(super) unsafe fn class_is_child_of(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let child = call.object(ARG0, 0)?;
    let parent = call.object(ARG1, 0)?;
    // SAFETY: both pointers are live objects supplied by the caller; null is excluded first.
    let related = !child.is_null()
        && !parent.is_null()
        && unsafe { crate::object_model::is_child_of(child.cast(), parent.cast()) };
    call.set_boolean(RETURN, 0, related)
}

/// `IsA(ClassName)`: walks the receiver's class chain comparing name text.
pub(super) unsafe fn is_a(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let wanted = access.name_text(i32::from_ne_bytes(call.name(ARG0, 0)?))?;
    // SAFETY: the receiver is a live canonical object.
    let mut class = unsafe { (*object).class.cast::<UClass>() };
    let mut found = false;
    while !class.is_null() {
        // SAFETY: class chains consist of live canonical classes.
        let name = i32::from_ne_bytes(unsafe { (*class.cast::<UObject>()).name });
        if access.name_text(name)? == wanted {
            found = true;
            break;
        }
        // SAFETY: as above.
        class = unsafe { (*class.cast::<UField>()).super_field.cast() };
    }
    call.set_boolean(RETURN, 0, found)
}
