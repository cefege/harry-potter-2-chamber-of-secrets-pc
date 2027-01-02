//! FString natives over typed arguments.
//!
//! The kernels read the argument arrays' full counted storage, so the handlers hand them
//! views of the bridge-owned argument copies instead of the NUL-truncated `NativeCall::string`
//! snapshot. Embedded NULs, `num == 0` and allocation failure keep their original behavior.

use super::{ARG0, ARG1, ARG2, RETURN};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::core_vm::DirectStringStorage;
use crate::script_call::{CallValue, NativeCall};
use crate::vm_string::{self, Hp2VmStringView};
use hp2_abi::engine::generated::{TArrayRaw, UObject};

fn string_address(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<*mut TArrayRaw> {
    let slot = call.value_address(value, 0)?;
    if slot.field.kind != "Core.StrProperty" || slot.extent != size_of::<TArrayRaw>() {
        return Err(RuntimeError::new("native call value is not a String"));
    }
    Ok(slot.address.cast())
}

/// View of an argument string, or of an empty string for an operand this native lacks.
fn operand(call: &NativeCall<'_>, value: Option<CallValue>) -> RuntimeResult<Hp2VmStringView> {
    match value {
        // SAFETY: the checked slot is the bridge's initialized FString copy.
        Some(value) => Ok(unsafe { vm_string::view(string_address(call, value)?) }),
        None => {
            let mut empty = TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 };
            // SAFETY: an empty header owns no storage.
            Ok(unsafe { vm_string::view(&raw mut empty) })
        }
    }
}

/// `Concat_StrStr`, `At_StrStr`, `Mid`, `Left`, `Right`, `Caps` and `Chr`.
pub(super) unsafe fn string_result<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mut index = 0_i32;
    let mut count = if OP == 127 { 65535_i32 } else { 0_i32 };
    let (a, b) = match OP {
        112 | 168 => (Some(ARG0), Some(ARG1)),
        127 => {
            index = call.int(ARG1, 0)?;
            if call.is_present(2)? {
                count = call.int(ARG2, 0)?;
            }
            (Some(ARG0), None)
        }
        128 | 234 => {
            count = call.int(ARG1, 0)?;
            (Some(ARG0), None)
        }
        235 => (Some(ARG0), None),
        236 => {
            index = call.int(ARG0, 0)?;
            (None, None)
        }
        _ => unreachable!("invalid string result native"),
    };
    let a_view = operand(call, a)?;
    let b_view = operand(call, b)?;
    let result = string_address(call, RETURN)?;
    // The return slot is a constructed empty FString whether or not the kernel completes, so the
    // owner destroys whatever a failed allocation left behind.
    // SAFETY: the header holds no storage yet and the single String element is now owned.
    unsafe { call.mark_return_initialized() };
    // SAFETY: views describe bridge-owned argument copies disjoint from the result header.
    unsafe { vm_string::string_with(OP, a_view, b_view, index, count, result, &DirectStringStorage) }
}

/// Comparison, `Len`, `InStr` and `Asc`: an INT or boolean result.
pub(super) unsafe fn string_scalar<const OP: u32>(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a_view = operand(call, Some(ARG0))?;
    let b_view = operand(call, if matches!(OP, 125 | 237) { None } else { Some(ARG1) })?;
    let mut result = 0_i32;
    // SAFETY: views describe bridge-owned argument copies; the result is a local INT.
    unsafe { vm_string::scalar(OP, a_view, b_view, &raw mut result) };
    if matches!(OP, 125 | 126 | 237) {
        call.set_int(RETURN, 0, result)
    } else {
        call.set_boolean(RETURN, 0, result != 0)
    }
}
