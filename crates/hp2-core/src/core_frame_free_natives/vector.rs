//! Vector and rotator natives over typed arguments.
//!
//! `NativeCall` has typed accessors for `Vector` only; rotators and the multi-vector natives go
//! through the checked `value_address`. Every handler applies the pure `vm_vector` kernels.

use super::{ARG0, ARG1, RETURN, live_address};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::math::{self, FRotator};
use crate::script_call::{CallValue, NativeCall};
use crate::vm_vector;
use hp2_abi::FVector;
use hp2_abi::engine::generated::UObject;

pub(super) const VECTOR: &str = "Core.Object.Vector";
pub(super) const ROTATOR: &str = "Core.Object.Rotator";
const ZERO: FVector = FVector { x: 0.0, y: 0.0, z: 0.0 };

fn rotator_slot(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<*mut u8> {
    if value == RETURN && !call.return_is_initialized() {
        return Err(RuntimeError::new("native call return is not initialized"));
    }
    let slot = call.value_address(value, 0)?;
    if slot.field.kind != "Core.StructProperty"
        || slot.extent != size_of::<FRotator>()
        || !slot.field.type_identity.is_some_and(|identity| identity.eq_ignore_ascii_case(ROTATOR))
    {
        return Err(RuntimeError::new("native call value is not a Rotator"));
    }
    Ok(slot.address)
}

/// Reads a `Rotator` argument; its three INTs may be packed.
pub(super) fn rotator(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<FRotator> {
    // SAFETY: the checked slot holds an initialized twelve-byte Rotator.
    Ok(unsafe { rotator_slot(call, value)?.cast::<FRotator>().read_unaligned() })
}

/// Writes a complete `Rotator`, publishing a separate output-only result.
pub(super) fn set_rotator(call: &mut NativeCall<'_>, value: CallValue, data: FRotator) -> RuntimeResult<()> {
    let address = rotator_slot_for_write(call, value)?;
    // SAFETY: Rotator has no managed fields; its complete packed value is writable.
    unsafe { address.cast::<FRotator>().write_unaligned(data) };
    if value == RETURN {
        // SAFETY: the single Rotator element of the return is now completely written.
        unsafe { call.mark_return_initialized() };
    }
    Ok(())
}

fn rotator_slot_for_write(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<*mut u8> {
    let slot = call.value_address(value, 0)?;
    if slot.field.kind != "Core.StructProperty"
        || slot.extent != size_of::<FRotator>()
        || !slot.field.type_identity.is_some_and(|identity| identity.eq_ignore_ascii_case(ROTATOR))
    {
        return Err(RuntimeError::new("native call value is not a Rotator"));
    }
    Ok(slot.address)
}

/// `Vector` natives taking one vector.
pub(super) unsafe fn vector_unary<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.vector(ARG0, 0)?;
    call.set_vector(RETURN, 0, vm_vector::vector(OP, a, ZERO, 0.0))
}

/// `Multiply_VectorFloat`/`Divide_VectorFloat`: a vector then a float.
pub(super) unsafe fn vector_scalar<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.vector(ARG0, 0)?;
    let s = call.float(ARG1, 0)?;
    call.set_vector(RETURN, 0, vm_vector::vector(OP, a, ZERO, s))
}

/// `Multiply_FloatVector`: the float is declared first.
pub(super) unsafe fn scalar_vector<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let s = call.float(ARG0, 0)?;
    let a = call.vector(ARG1, 0)?;
    call.set_vector(RETURN, 0, vm_vector::vector(OP, a, ZERO, s))
}

/// Binary vector natives with a vector result.
pub(super) unsafe fn vector_binary<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.vector(ARG0, 0)?;
    let b = call.vector(ARG1, 0)?;
    call.set_vector(RETURN, 0, vm_vector::vector(OP, a, b, 0.0))
}

/// `EqualEqual_VectorVector`/`NotEqual_VectorVector`.
pub(super) unsafe fn vector_compare<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.vector(ARG0, 0)?;
    let b = call.vector(ARG1, 0)?;
    call.set_boolean(RETURN, 0, vm_vector::vector_compare(OP, a, b) != 0)
}

/// `Dot_VectorVector` (two operands) and `VSize` (one operand).
pub(super) unsafe fn vector_float<const OP: u32, const COUNT: usize>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.vector(ARG0, 0)?;
    let b = if COUNT > 1 { call.vector(ARG1, 0)? } else { ZERO };
    call.set_float(RETURN, 0, vm_vector::vector_float(OP, a, b))
}

/// `LessLess_VectorRotator`/`GreaterGreater_VectorRotator`.
pub(super) unsafe fn rotate<const UNROTATE: bool>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let vector = call.vector(ARG0, 0)?;
    let rotation = rotator(call, ARG1)?;
    call.set_vector(RETURN, 0, vm_vector::rotate(vector, rotation, UNROTATE, math::trig_table()))
}

/// `MultiplyEqual`/`DivideEqual` on a `Vector` by float, `AddEqual`/`SubtractEqual`/
/// `MultiplyEqual_VectorVector` by vector.
pub(super) unsafe fn vector_assign<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let (rhs, scalar) =
        if OP == 221 || OP == 222 { (ZERO, call.float(ARG1, 0)?) } else { (call.vector(ARG1, 0)?, 0.0) };
    let target = live_address(call, 0, "Core.StructProperty", Some(VECTOR), size_of::<FVector>())?;
    // SAFETY: the address was validated as a twelve-byte Vector; kernels use local copies.
    let mut local = unsafe { target.cast::<FVector>().read_unaligned() };
    let mut result = local;
    // SAFETY: both slots are live aligned locals; the right-hand operand is a value.
    unsafe { vm_vector::vector_assign(OP, &raw mut local, &rhs, scalar, &raw mut result) };
    call.set_vector(ARG0, 0, local)?;
    call.set_vector(RETURN, 0, result)
}

/// `EqualEqual_RotatorRotator`/`NotEqual_RotatorRotator`.
pub(super) unsafe fn rotator_compare<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = rotator(call, ARG0)?;
    let b = rotator(call, ARG1)?;
    call.set_boolean(RETURN, 0, vm_vector::rotator_compare(OP, a, b) != 0)
}

/// `Add_RotatorRotator`/`Subtract_RotatorRotator`.
pub(super) unsafe fn rotator_binary<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = rotator(call, ARG0)?;
    let b = rotator(call, ARG1)?;
    set_rotator(call, RETURN, vm_vector::rotator(OP, a, b, 0.0))
}

/// `Multiply_RotatorFloat`/`Divide_RotatorFloat`: a rotator then a float.
pub(super) unsafe fn rotator_scalar<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = rotator(call, ARG0)?;
    let s = call.float(ARG1, 0)?;
    set_rotator(call, RETURN, vm_vector::rotator(OP, a, FRotator::default(), s))
}

/// `Multiply_FloatRotator`: the float is declared first.
pub(super) unsafe fn scalar_rotator<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let s = call.float(ARG0, 0)?;
    let a = rotator(call, ARG1)?;
    set_rotator(call, RETURN, vm_vector::rotator(OP, a, FRotator::default(), s))
}

/// Rotator compound assignments: by float (290/291) or by rotator (318/319).
pub(super) unsafe fn rotator_assign<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let (rhs, scalar) = if OP == 290 || OP == 291 {
        (FRotator::default(), call.float(ARG1, 0)?)
    } else {
        (rotator(call, ARG1)?, 0.0)
    };
    let target = live_address(call, 0, "Core.StructProperty", Some(ROTATOR), size_of::<FRotator>())?;
    // SAFETY: the address was validated as a twelve-byte Rotator; kernels use local copies.
    let mut local = unsafe { target.cast::<FRotator>().read_unaligned() };
    let mut result = local;
    // SAFETY: both slots are live aligned locals; the right-hand operand is a value.
    unsafe { vm_vector::rotator_assign(OP, &raw mut local, &rhs, scalar, &raw mut result) };
    set_rotator(call, ARG0, local)?;
    set_rotator(call, RETURN, result)
}

/// `Object.Normalize(Rotator) -> Rotator`: each component narrowed to its signed 16-bit angle.
pub(super) unsafe fn normalize(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let rotation = rotator(call, ARG0)?;
    set_rotator(call, RETURN, vm_vector::rotator(1031, rotation, FRotator::default(), 0.0))
}

/// `GetAxes`/`GetUnAxes(Rotator, out X, out Y, out Z)`: X, Y, Z publish in order.
pub(super) unsafe fn axes<const UNAXES: bool>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let rotation = rotator(call, ARG0)?;
    let coordinates = vm_vector::axes(rotation, UNAXES, math::trig_table());
    call.set_vector(CallValue::Argument(1), 0, coordinates.x_axis)?;
    call.set_vector(CallValue::Argument(2), 0, coordinates.y_axis)?;
    call.set_vector(CallValue::Argument(3), 0, coordinates.z_axis)
}

/// `Invert(out X, out Y, out Z)`: all three rows are read before any is published.
pub(super) unsafe fn invert(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mut rows = [ZERO; 3];
    for (index, row) in rows.iter_mut().enumerate() {
        let address = live_address(call, index, "Core.StructProperty", Some(VECTOR), size_of::<FVector>())?;
        // SAFETY: the address was validated as a twelve-byte Vector.
        *row = unsafe { address.cast::<FVector>().read_unaligned() };
    }
    let [mut x, mut y, mut z] = rows;
    // SAFETY: three distinct live aligned locals.
    unsafe { vm_vector::invert(&raw mut x, &raw mut y, &raw mut z) };
    call.set_vector(CallValue::Argument(0), 0, x)?;
    call.set_vector(CallValue::Argument(1), 0, y)?;
    call.set_vector(CallValue::Argument(2), 0, z)
}
