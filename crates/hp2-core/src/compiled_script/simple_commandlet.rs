//! Frozen retail SimpleCommandlet behavior.

use super::hello_world_commandlet::{append_number, literal, log, message, string_value};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::name_owner::FindName;
use crate::script_binding::{ScriptFieldDescriptor, ScriptSignature};
use crate::script_call::{CallStorage, CallValue, NativeCall};
use crate::vm_string::{self, Hp2VmStringView};
use hp2_abi::engine::generated::{TArrayRaw, UFunction, UObject};
use std::ptr;

const TEST_SIGNATURE: ScriptSignature = ScriptSignature {
    properties_size: 4,
    properties_align: 4,
    parms_size: 4,
    num_parms: 1,
    return_value_offset: 0,
    function_flags: 2,
    fields: &[ScriptFieldDescriptor {
        identity: "Core.SimpleCommandlet.TestFunction.ReturnValue",
        kind: "Core.IntProperty",
        offset: 0,
        element_size: 4,
        array_dim: 1,
        property_flags: 1408,
        bit_mask: 0,
        type_identity: None,
        inner: None,
        fixed_count: None,
    }],
};

unsafe fn test_call(access: CoreAccess<'_>, receiver: *mut UObject) -> RuntimeResult<i32> {
    let name = access.intern_str("TestFunction", FindName::Find)?;
    let function = unsafe { access.find_object_function_by_name(receiver, name, false)? };
    let mut parameters = 0i32;
    let mut result = 0i32;
    let mut call = unsafe {
        NativeCall::new(
            &TEST_SIGNATURE,
            CallStorage { address: (&raw mut parameters).cast(), len: 4 },
            Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
            &[],
            &[],
        )?
    };
    unsafe {
        access.execute_script_function(receiver, function, &mut call)?;
    }
    Ok(result)
}

fn say_number(access: CoreAccess<'_>, prefix: &[crate::ansi::Tchar], value: i32) -> RuntimeResult<()> {
    let mut text = message(prefix, 11);
    append_number(&mut text, |buffer| crate::ansi::format_int(value, buffer));
    log(access, &text)
}

unsafe fn value_operation<T>(
    access: CoreAccess<'_>,
    op: u32,
    source: *mut TArrayRaw,
    index: i32,
    count: i32,
    consume: impl FnOnce(*const TArrayRaw) -> RuntimeResult<T>,
) -> RuntimeResult<T> {
    let mut result = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
    let empty = [0u32];
    let a = unsafe { vm_string::view(source) };
    let b = Hp2VmStringView { data: empty.as_ptr().cast(), num: 0 };
    let outcome = unsafe {
        vm_string::string(op, a, b, index, count, &raw mut result, crate::array_storage::system_allocator())
    }
    .map_err(|status| RuntimeError::new("Core VM array operation failed").with_context(&status.to_string()))
    .and_then(|()| consume(&raw const result));
    let cleanup = unsafe { access.destroy_owned_fstring(&raw mut result) };
    match (outcome, cleanup) {
        (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        (Ok(value), Ok(())) => Ok(value),
    }
}

/// Executes the frozen retail TestFunction and publishes its integer return.
///
/// # Safety
/// The common call owner supplies the validated retail call layout.
pub unsafe fn test_function(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    call.set_int(CallValue::Return, 0, 666)
}

/// Executes the frozen retail SimpleCommandlet.Main.
///
/// # Safety
/// The caller supplies a live receiver and validated retail local storage.
pub unsafe fn main(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    log(access, literal(&const { crate::ansi::wide(b"Simple commandlet says hi.") }))?;
    log(access, literal(&const { crate::ansi::wide(b"Testing function calling.") }))?;
    let value = unsafe { test_call(access, receiver)? };
    call.set_int(CallValue::Local(2), 0, value)?;
    say_number(
        access,
        &const { crate::ansi::wide(b"Function call returned ") },
        call.int(CallValue::Local(2), 0)?,
    )?;
    log(access, literal(&const { crate::ansi::wide(b"Testing cast to int.") }))?;
    call.set_float(CallValue::Local(3), 0, 3.0)?;
    call.set_int(
        CallValue::Local(2),
        0,
        crate::vm_convert::float_to_int(call.float(CallValue::Local(3), 0)?),
    )?;
    // One final message buffer covers the maximum Float32 %f plus Int32 text.
    let mut text = message(&const { crate::ansi::wide(b"Temp is cast from ") }, 64);
    let float_value = call.float(CallValue::Local(3), 0)?;
    append_number(&mut text, |buffer| crate::ansi::format_float(float_value, buffer));
    text.extend_from_slice(literal(&const { crate::ansi::wide(b" to ") }));
    let int_value = call.int(CallValue::Local(2), 0)?;
    append_number(&mut text, |buffer| crate::ansi::format_int(int_value, buffer));
    log(access, &text)?;
    log(access, literal(&const { crate::ansi::wide(b"Testing min()") }))?;
    let value = unsafe { test_call(access, receiver)? };
    call.set_int(CallValue::Local(2), 0, 32.min(value))?;
    say_number(
        access,
        &const { crate::ansi::wide(b"Temp is min(32, 666): ") },
        call.int(CallValue::Local(2), 0)?,
    )?;
    let first = call.value_address(CallValue::Local(4), 0)?.address.cast::<TArrayRaw>();
    unsafe {
        access.assign_fstring(first, &[119, 111, 111, 107, 105, 101, 0])?;
    }
    let text = unsafe {
        value_operation(access, 128, first, 0, 3, |value| {
            let suffix = string_value(value);
            let mut text = message(&const { crate::ansi::wide(b"3 is a ") }, suffix.len());
            text.extend_from_slice(suffix);
            Ok(text)
        })?
    };
    log(access, &text)?;
    let second = call.value_address(CallValue::Local(5), 0)?.address.cast::<TArrayRaw>();
    unsafe {
        access.assign_fstring(second, &[115, 107, 121, 119, 97, 108, 107, 101, 114, 0])?;
    }
    let needle = [97u32, 0];
    let mut index = 0;
    unsafe {
        vm_string::scalar(
            126,
            vm_string::view(second),
            Hp2VmStringView { data: needle.as_ptr().cast(), num: 2 },
            &raw mut index,
        );
    }
    unsafe {
        value_operation(access, 127, second, index, 65535, |value| {
            let raw = value.read_unaligned();
            let units = if raw.num > 0 {
                std::slice::from_raw_parts(raw.data.cast::<u32>(), raw.num as usize)
            } else {
                &[0]
            };
            access.assign_fstring(second, units)
        })?;
    }
    let suffix = unsafe { string_value(second) };
    let mut text = message(&const { crate::ansi::wide(b"otherstring: ") }, suffix.len());
    text.extend_from_slice(suffix);
    log(access, &text)
}
