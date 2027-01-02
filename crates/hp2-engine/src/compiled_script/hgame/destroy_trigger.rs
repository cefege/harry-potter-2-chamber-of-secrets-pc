//! Ordinary Rust bodies for the frozen retail DestroyTrigger functions.
//! Registration and receiver offsets are generated from reviewed package metadata.

use super::super::generated_accessors::{
    FIELD_ENGINE_TRIGGER_MESSAGE_72017F1F823D_OFFSET as MESSAGE,
    FIELD_HGAME_DESTROYTRIGGER_BACTIVATEDBYTRIGGER_BFA6C998C2EF_MASK as ACTIVATED_MASK,
    FIELD_HGAME_DESTROYTRIGGER_BACTIVATEDBYTRIGGER_BFA6C998C2EF_OFFSET as ACTIVATED,
    FIELD_HGAME_DESTROYTRIGGER_EVENTS_34E92B7749A4_OFFSET as EVENTS,
};
use hp2_core::script_binding::{ScriptFieldDescriptor, ScriptSignature};

const fn field(
    identity: &'static str,
    kind: &'static str,
    offset: usize,
    element_size: usize,
    array_dim: usize,
    property_flags: u64,
    bit_mask: u32,
    type_identity: Option<&'static str>,
) -> ScriptFieldDescriptor {
    ScriptFieldDescriptor {
        identity,
        kind,
        offset,
        element_size,
        array_dim,
        property_flags,
        bit_mask,
        type_identity,
        inner: None,
        fixed_count: None,
    }
}

/// Canonical caller ABI for virtual Engine.Trigger.IsRelevant.
pub const IS_RELEVANT_SIGNATURE: ScriptSignature = ScriptSignature {
    properties_size: 12,
    properties_align: 4,
    parms_size: 12,
    num_parms: 2,
    return_value_offset: 8,
    function_flags: 2,
    fields: &[
        field(
            "Engine.Trigger.IsRelevant.Other",
            "Core.ObjectProperty",
            0,
            8,
            1,
            128,
            0,
            Some("Engine.Actor"),
        ),
        field("Engine.Trigger.IsRelevant.ReturnValue", "Core.BoolProperty", 8, 4, 1, 1408, 1, None),
    ],
};

/// Canonical caller ABI for virtual Engine.Pawn.ClientMessage.
pub const CLIENT_MESSAGE_SIGNATURE: ScriptSignature = ScriptSignature {
    properties_size: 24,
    properties_align: 4,
    parms_size: 24,
    num_parms: 3,
    return_value_offset: u16::MAX,
    function_flags: 2240,
    fields: &[
        field("Engine.Pawn.ClientMessage.S", "Core.StrProperty", 0, 16, 1, 4196480, 0, None),
        field("Engine.Pawn.ClientMessage.Type", "Core.NameProperty", 16, 4, 1, 144, 0, None),
        field("Engine.Pawn.ClientMessage.bBeep", "Core.BoolProperty", 20, 4, 1, 144, 1, None),
    ],
};

use crate::{actor_iterator::AllActorsCursor, level_lifecycle_owner};
use hp2_abi::engine::generated::{AActor, TArrayRaw, UFunction, UObject};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, CallValue, NativeCall};
use std::{ffi::c_void, ptr, ptr::NonNull};

unsafe fn warning(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    offset: u32,
    property: &str,
) -> RuntimeResult<()> {
    let text: Vec<u32> = format!("Accessed None: {property}").chars().map(u32::from).collect();
    unsafe { access.log_script(receiver, function.cast(), offset, "Log", &text) }
}

unsafe fn destroy(access: CoreAccess<'_>, actor: *mut AActor) -> RuntimeResult<()> {
    let level = unsafe { ptr::addr_of!((*actor).x_level).read_unaligned() };
    unsafe {
        level_lifecycle_owner::destroy_actor(access, level.cast(), actor, false)?;
    }
    Ok(())
}
unsafe fn event_at(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    call: &NativeCall<'_>,
    index_local: usize,
    offset: u32,
) -> RuntimeResult<i32> {
    let index = call.int(CallValue::Local(index_local), 0)?;
    let bounded = if !(0..8).contains(&index) {
        let text: Vec<u32> =
            format!("Accessed array out of bounds ({index}/8)").chars().map(u32::from).collect();
        unsafe {
            access.log_script(receiver, function.cast(), offset, "Log", &text)?;
        }
        index.clamp(0, 7)
    } else {
        index
    };
    // The receiver descriptor validates both the base offset and array extent.
    Ok(unsafe { receiver.cast::<u8>().add(EVENTS + bounded as usize * 4).cast::<i32>().read_unaligned() })
}

unsafe fn targets(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
    actor_local: usize,
    index_local: usize,
    null_offset: u32,
) -> RuntimeResult<()> {
    call.set_int(CallValue::Local(index_local), 0, 0)?;
    while call.int(CallValue::Local(index_local), 0)? < 8 {
        let first_offset = match null_offset {
            0x52 => 0x2b,
            0x49 => 0x22,
            _ => 0x30,
        };
        if unsafe { event_at(access, receiver, function, call, index_local, first_offset)? } != 0 {
            let second_offset = match null_offset {
                0x52 => 0x49,
                0x49 => 0x40,
                _ => 0x4e,
            };
            let tag = unsafe { event_at(access, receiver, function, call, index_local, second_offset)? };
            let requestor = NonNull::new(receiver.cast::<AActor>())
                .ok_or_else(|| RuntimeError::new("Null canonical AllActors receiver"))?;
            let mut cursor = AllActorsCursor::new(requestor, ptr::null_mut(), tag);
            let out = call.value_address(CallValue::Local(actor_local), 0)?.address.cast::<*mut c_void>();
            while unsafe { cursor.next(access, out)? } {
                let actor = call.object(CallValue::Local(actor_local), 0)?.cast::<AActor>();
                if actor.is_null() {
                    unsafe {
                        warning(access, receiver, function, null_offset, "A")?;
                    }
                } else {
                    unsafe {
                        destroy(access, actor)?;
                    }
                }
            }
        }
        let next = call.int(CallValue::Local(index_local), 0)?.wrapping_add(1);
        call.set_int(CallValue::Local(index_local), 0, next)?;
    }
    Ok(())
}

/// Runs the retail Trigger body with its canonical, rooted call storage.
///
/// # Safety
/// The common call owner must supply the validated retail binding and live receiver.
pub unsafe fn trigger(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let flags = unsafe { receiver.cast::<u8>().add(ACTIVATED).cast::<u32>().read_unaligned() };
    if flags & ACTIVATED_MASK != 0 {
        unsafe {
            targets(access, receiver, function, call, 2, 3, 0x52)?;
        }
    }
    Ok(())
}

unsafe fn relevant(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    other: *mut UObject,
) -> RuntimeResult<bool> {
    let name = access.intern_str("IsRelevant", FindName::Find)?;
    let function = unsafe { access.find_object_function_by_name(receiver, name, false)? };
    let mut parameters = [0u64; 2];
    unsafe {
        parameters.as_mut_ptr().cast::<*mut UObject>().write_unaligned(other);
    }
    let mut result = 0u32;
    let mut call = unsafe {
        NativeCall::new(
            &IS_RELEVANT_SIGNATURE,
            CallStorage { address: parameters.as_mut_ptr().cast(), len: 12 },
            Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
            &[true],
            &[],
        )?
    };
    unsafe {
        access.execute_script_function(receiver, function, &mut call)?;
    }
    Ok(result != 0)
}

/// Runs the retail Touch body, including virtual relevance dispatch.
///
/// # Safety
/// The common call owner must supply the validated retail binding and live receiver.
pub unsafe fn touch(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let other = call.object(CallValue::Argument(0), 0)?;
    if unsafe { relevant(access, receiver, other)? } {
        unsafe {
            targets(access, receiver, function, call, 1, 2, 0x57)?;
            destroy(access, receiver.cast())?;
        }
    }
    Ok(())
}

unsafe fn message_nonempty(source: *const TArrayRaw) -> bool {
    let value = unsafe { source.read_unaligned() };
    value.num != 0 && unsafe { value.data.cast::<u32>().read_unaligned() } != 0
}

#[repr(C)]
struct MessageArguments {
    message: TArrayRaw,
    kind: i32,
    beep: u32,
}

unsafe fn client_message(
    access: CoreAccess<'_>,
    recipient: *mut UObject,
    source: *const TArrayRaw,
) -> RuntimeResult<()> {
    let mut parameters =
        MessageArguments { message: TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 }, kind: 0, beep: 0 };
    let outcome = unsafe {
        (|| {
            access.copy_owned_fstring(&raw mut parameters.message, source)?;
            let name = access.intern_str("ClientMessage", FindName::Find)?;
            let function = access.find_object_function_by_name(recipient, name, false)?;
            let mut call = NativeCall::new(
                &CLIENT_MESSAGE_SIGNATURE,
                CallStorage { address: (&raw mut parameters).cast(), len: 24 },
                None,
                &[true, false, false],
                &[],
            )?;
            access.execute_script_function(recipient, function, &mut call)
        })()
    };
    let cleanup = unsafe { access.destroy_owned_fstring(&raw mut parameters.message) };
    match (outcome, cleanup) {
        (Err(error), _) | (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

/// Runs the retail PassThru body and its ordered message and destruction effects.
///
/// # Safety
/// The common call owner must supply the validated retail binding and live receiver.
pub unsafe fn pass_thru(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        targets(access, receiver, function, call, 1, 2, 0x49)?;
    }
    let message = unsafe { receiver.cast::<u8>().add(MESSAGE).cast::<TArrayRaw>() };
    if unsafe { message_nonempty(message) } {
        let other = call.object(CallValue::Argument(0), 0)?;
        let instigator = if other.is_null() {
            unsafe {
                warning(access, receiver, function, 0x6e, "Other")?;
            }
            ptr::null_mut()
        } else {
            unsafe { ptr::addr_of!((*other.cast::<AActor>()).instigator).read_unaligned() }
        };
        if instigator.is_null() {
            unsafe {
                warning(
                    access,
                    receiver,
                    function,
                    0x76,
                    if other.is_null() { "Unknown" } else { "Instigator" },
                )?;
            }
        } else {
            unsafe {
                client_message(access, instigator.cast(), message)?;
            }
        }
    }
    unsafe { destroy(access, receiver.cast()) }
}
