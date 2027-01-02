//! Boolean, byte, integer and float natives over typed arguments.
//!
//! Every handler is a thin typed wrapper over the pure kernels in `vm_scalar`; the operand
//! order and result widths are those of the original `P_GET_*` sequence for the declaration.

use super::{ARG0, ARG1, RETURN, live_address};
use crate::core_access::{CoreAccess, RuntimeResult};
use crate::script_call::{CallValue, NativeCall};
use crate::vm_scalar;
use hp2_abi::engine::generated::UObject;

/// `Not_PreBool` and `XorXor`-style natives reading the `u32` boolean kernel: `OP` selects it.
pub(super) unsafe fn boolean<const OP: u32, const COUNT: usize>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = u32::from(call.boolean(ARG0, 0)?);
    let b = if COUNT > 1 { u32::from(call.boolean(ARG1, 0)?) } else { 0 };
    call.set_boolean(RETURN, 0, vm_scalar::boolean(OP, a, b) != 0)
}

/// `AndAnd_BoolBool`/`OrOr_BoolBool` as declared functions: both operands are already evaluated.
///
/// Bytecode reaches these opcodes through the lazy short-circuit path in `vm_owner`, which
/// skips the right operand; a declared-function caller supplies both values eagerly.
pub(super) unsafe fn short_circuit<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.boolean(ARG0, 0)?;
    let b = call.boolean(ARG1, 0)?;
    call.set_boolean(RETURN, 0, if OP == 130 { a && b } else { a || b })
}

/// One through three integer operands and an integer result.
pub(super) unsafe fn integer<const OP: u32, const COUNT: usize>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mut values = [0_i32; 3];
    for (index, value) in values.iter_mut().enumerate().take(COUNT) {
        *value = call.int(CallValue::Argument(index), 0)?;
    }
    call.set_int(RETURN, 0, vm_scalar::integer(OP, values[0], values[1], values[2]))
}

/// Binary integer comparison with a boolean result.
pub(super) unsafe fn integer_compare<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.int(ARG0, 0)?;
    let b = call.int(ARG1, 0)?;
    call.set_boolean(RETURN, 0, vm_scalar::integer(OP, a, b, 0) != 0)
}

/// One through three float operands and a float result.
pub(super) unsafe fn float<const OP: u32, const COUNT: usize>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mut values = [0.0_f32; 3];
    for (index, value) in values.iter_mut().enumerate().take(COUNT) {
        *value = call.float(CallValue::Argument(index), 0)?;
    }
    call.set_float(RETURN, 0, vm_scalar::float(OP, values[0], values[1], values[2]))
}

/// Binary float comparison with a boolean result.
pub(super) unsafe fn float_compare<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = call.float(ARG0, 0)?;
    let b = call.float(ARG1, 0)?;
    call.set_boolean(RETURN, 0, vm_scalar::float_compare(OP, a, b) != 0)
}

// ---- reference natives -------------------------------------------------------------------
//
// The original captured the lvalue's address, evaluated the right-hand side (which can mutate
// that lvalue), then read and wrote the live value. The bridge copies the lvalue into the
// parameter slot when the argument is stepped and copies the slot back after the handler, so
// each handler reads the live caller destination, computes on a local, and leaves the new live
// value in the slot: the copyback then cannot restore a stale snapshot.

/// Reads the live out value, applies `kernel` to a local copy and publishes `(value, result)`.
unsafe fn assign<T: Copy>(
    call: &mut NativeCall<'_>,
    kind: &'static str,
    size: usize,
    kernel: impl FnOnce(*mut T, *mut T),
    publish: impl FnOnce(&mut NativeCall<'_>, T, T) -> RuntimeResult<()>,
) -> RuntimeResult<()> {
    let target = live_address(call, 0, kind, None, size)?.cast::<T>();
    // SAFETY: the address was validated against the declared out property's kind and width.
    let mut local = unsafe { target.read_unaligned() };
    let mut result = local;
    kernel(&raw mut local, &raw mut result);
    publish(call, local, result)
}

/// `Byte` compound assignment, pre/post increment and decrement.
pub(super) unsafe fn byte_assign<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let rhs = if OP <= 136 { call.byte(ARG1, 0)? } else { 0 };
    unsafe {
        assign::<u8>(
            call,
            "Core.ByteProperty",
            1,
            |target, result| vm_scalar::byte_assign(OP, target, rhs, result),
            |call, target, result| {
                call.set_byte(ARG0, 0, target)?;
                call.set_byte(RETURN, 0, result)
            },
        )
    }
}

/// `Int` compound assignment (float or integer right-hand side), pre/post increment/decrement.
pub(super) unsafe fn integer_assign<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let (integer_rhs, float_rhs) = match OP {
        159 | 160 => (0, call.float(ARG1, 0)?),
        161 | 162 => (call.int(ARG1, 0)?, 0.0),
        _ => (0, 0.0),
    };
    unsafe {
        assign::<i32>(
            call,
            "Core.IntProperty",
            4,
            |target, result| vm_scalar::integer_assign(OP, target, integer_rhs, float_rhs, result),
            |call, target, result| {
                call.set_int(ARG0, 0, target)?;
                call.set_int(RETURN, 0, result)
            },
        )
    }
}

/// `Float` compound assignment.
pub(super) unsafe fn float_assign<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let rhs = call.float(ARG1, 0)?;
    unsafe {
        assign::<f32>(
            call,
            "Core.FloatProperty",
            4,
            |target, result| vm_scalar::float_assign(OP, target, rhs, result),
            |call, target, result| {
                call.set_float(ARG0, 0, target)?;
                call.set_float(RETURN, 0, result)
            },
        )
    }
}
