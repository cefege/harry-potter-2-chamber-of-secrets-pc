//! Handwritten bodies for frozen retail Engine.LocalMessage.
use hp2_abi::engine::generated::{TArrayRaw, UFunction, UObject};
use hp2_core::{
    core_access::{CoreAccess, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use hp2_core::{
    name_owner::FindName,
    script_binding::{ScriptFieldDescriptor, ScriptSignature},
    script_call::CallStorage,
    script_runtime::ScriptRootRegion,
};
use std::ptr;

const fn field(
    identity: &'static str,
    kind: &'static str,
    offset: usize,
    size: usize,
    flags: u64,
    ty: Option<&'static str>,
) -> ScriptFieldDescriptor {
    ScriptFieldDescriptor {
        identity,
        kind,
        offset,
        element_size: size,
        array_dim: 1,
        property_flags: flags,
        bit_mask: 0,
        type_identity: ty,
        inner: None,
        fixed_count: None,
    }
}
const LOCALIZED: ScriptSignature = ScriptSignature {
    properties_size: 52,
    properties_align: 4,
    parms_size: 52,
    num_parms: 6,
    return_value_offset: u16::MAX,
    function_flags: 256,
    fields: &[
        field(
            "Engine.HUD.LocalizedMessage.Message",
            "Core.ClassProperty",
            0,
            8,
            128,
            Some("Engine.LocalMessage"),
        ),
        field("Engine.HUD.LocalizedMessage.Switch", "Core.IntProperty", 8, 4, 144, None),
        field(
            "Engine.HUD.LocalizedMessage.RelatedPRI_1",
            "Core.ObjectProperty",
            12,
            8,
            144,
            Some("Engine.PlayerReplicationInfo"),
        ),
        field(
            "Engine.HUD.LocalizedMessage.RelatedPRI_2",
            "Core.ObjectProperty",
            20,
            8,
            144,
            Some("Engine.PlayerReplicationInfo"),
        ),
        field(
            "Engine.HUD.LocalizedMessage.OptionalObject",
            "Core.ObjectProperty",
            28,
            8,
            144,
            Some("Core.Object"),
        ),
        field("Engine.HUD.LocalizedMessage.CriticalString", "Core.StrProperty", 36, 16, 4194448, None),
    ],
};
const BEEP: ScriptSignature = ScriptSignature {
    properties_size: 0,
    properties_align: 4,
    parms_size: 0,
    num_parms: 0,
    return_value_offset: u16::MAX,
    function_flags: 256,
    fields: &[],
};
const GET_STRING: ScriptSignature = ScriptSignature {
    properties_size: 44,
    properties_align: 4,
    parms_size: 44,
    num_parms: 5,
    return_value_offset: 28,
    function_flags: 8194,
    fields: &[
        field("Engine.LocalMessage.GetString.Switch", "Core.IntProperty", 0, 4, 144, None),
        field(
            "Engine.LocalMessage.GetString.RelatedPRI_1",
            "Core.ObjectProperty",
            4,
            8,
            144,
            Some("Engine.PlayerReplicationInfo"),
        ),
        field(
            "Engine.LocalMessage.GetString.RelatedPRI_2",
            "Core.ObjectProperty",
            12,
            8,
            144,
            Some("Engine.PlayerReplicationInfo"),
        ),
        field(
            "Engine.LocalMessage.GetString.OptionalObject",
            "Core.ObjectProperty",
            20,
            8,
            144,
            Some("Core.Object"),
        ),
        field("Engine.LocalMessage.GetString.ReturnValue", "Core.StrProperty", 28, 16, 4195712, None),
    ],
};
const ADD_STRING: ScriptSignature = ScriptSignature {
    properties_size: 16,
    properties_align: 4,
    parms_size: 16,
    num_parms: 1,
    return_value_offset: u16::MAX,
    function_flags: 2050,
    fields: &[field("Engine.Console.AddString.Msg", "Core.StrProperty", 0, 16, 4196480, None)],
};

unsafe fn empty_string(access: CoreAccess<'_>, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let result = call.value_address(CallValue::Return, 0)?.address.cast::<TArrayRaw>();
    if !call.return_is_initialized() {
        // SAFETY: the validated return slot has space for a canonical FString.
        unsafe {
            result.write_unaligned(TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 });
        }
        // SAFETY: the empty FString is fully initialized.
        unsafe {
            call.mark_return_initialized();
        }
    }
    // SAFETY: the call owner keeps this initialized result writable until return.
    unsafe { access.write_vm_fstring_result(result, &[]) }
}

/// # Safety
/// The call owner provides validated storage for the frozen function.
pub unsafe fn get_string(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { empty_string(access, call) }
}

/// # Safety
/// The call owner provides validated storage for the frozen function.
pub unsafe fn assemble_string(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { empty_string(access, call) }
}

unsafe fn defaults(access: CoreAccess<'_>, receiver: *mut UObject) -> RuntimeResult<*mut u8> {
    // DefaultVariable is resolved against the receiver's actual class, including subclasses.
    let class = unsafe { (*receiver).class };
    Ok(unsafe { access.default_object(class.cast())? }.cast())
}

/// # Safety
/// The call owner supplies a live receiver and validated retail field layout.
pub unsafe fn get_color(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let source = unsafe { defaults(access, receiver)?.add(908) };
    let result = call.value_address(CallValue::Return, 0)?.address;
    // SAFETY: the frozen layout declares a four-byte Color at this offset and return.
    unsafe {
        result.cast::<u32>().write_unaligned(source.cast::<u32>().read_unaligned());
        call.mark_return_initialized();
    }
    Ok(())
}

/// # Safety
/// The call owner supplies a live receiver and validated retail field layout.
pub unsafe fn get_offset(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // SAFETY: the frozen layout declares YPos as a float at offset 916.
    let value = unsafe { defaults(access, receiver)?.add(916).cast::<f32>().read_unaligned() };
    call.set_float(CallValue::Return, 0, value)
}

unsafe fn invoke(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    name: &str,
    signature: &'static ScriptSignature,
    storage: *mut u8,
    present: &[bool],
) -> RuntimeResult<()> {
    let name = access.intern_str(name, FindName::Find)?;
    let function = unsafe { access.find_object_function_by_name(receiver, name, false)? };
    let mut nested = unsafe {
        NativeCall::new(
            signature,
            CallStorage { address: storage, len: usize::from(signature.parms_size) },
            None,
            present,
            &[],
        )?
    };
    unsafe { access.execute_script_function(receiver, function, &mut nested) }
}

unsafe fn player_object(player: *mut UObject, offset: usize) -> *mut UObject {
    unsafe { player.cast::<u8>().add(offset).cast::<*mut UObject>().read_unaligned() }
}

unsafe fn warn_none(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    offset: u32,
) -> RuntimeResult<()> {
    let text = &const { hp2_core::ansi::wide(b"Accessed None: P") };
    // SAFETY: supported TCHARs and u32 have identical width/alignment; this
    // immutable static view preserves the diagnostic code units without a copy.
    let text = unsafe { std::slice::from_raw_parts(text.as_ptr().cast(), text.len()) };
    unsafe { access.log_script(receiver, function.cast(), offset, "Log", text) }
}

unsafe fn forward_arguments(call: &NativeCall<'_>, storage: *mut u8, base: usize) -> RuntimeResult<()> {
    unsafe {
        storage.add(base).cast::<i32>().write_unaligned(call.int(CallValue::Argument(1), 0)?);
        for index in 0..3 {
            storage
                .add(base + 4 + index * 8)
                .cast::<*mut UObject>()
                .write_unaligned(call.object(CallValue::Argument(index + 2), 0)?);
        }
    }
    Ok(())
}

/// # Safety
/// The call owner supplies live canonical receiver and parameter storage.
pub unsafe fn client_receive(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let player = call.object(CallValue::Argument(0), 0)?;
    let hud = if player.is_null() {
        unsafe {
            warn_none(access, receiver, function, 10)?;
        }
        ptr::null_mut()
    } else {
        unsafe { player_object(player, 2000) }
    };
    if !hud.is_null() {
        let mut args = [0u64; 7];
        let bytes = args.as_mut_ptr().cast::<u8>();
        let class = unsafe { defaults(access, receiver)?.add(64).cast::<*mut UObject>().read_unaligned() };
        unsafe {
            bytes.cast::<*mut UObject>().write_unaligned(class);
            forward_arguments(call, bytes, 8)?;
            invoke(
                access,
                hud,
                "LocalizedMessage",
                &LOCALIZED,
                bytes,
                &[true, true, true, true, true, false],
            )?;
        }
    }
    let flags = unsafe { defaults(access, receiver)?.add(888).cast::<u32>().read_unaligned() };
    if flags & 32 != 0 {
        let player = call.object(CallValue::Argument(0), 0)?;
        let beep = if player.is_null() {
            unsafe {
                warn_none(access, receiver, function, 88)?;
            }
            false
        } else {
            unsafe { player.cast::<u8>().add(2164).cast::<u32>().read_unaligned() & 16 != 0 }
        };
        if beep {
            unsafe {
                invoke(access, player, "PlayBeepSound", &BEEP, ptr::null_mut(), &[])?;
            }
        }
    }
    let flags = unsafe { defaults(access, receiver)?.add(888).cast::<u32>().read_unaligned() };
    if flags & 8 != 0 {
        let player = call.object(CallValue::Argument(0), 0)?;
        let client = if player.is_null() {
            unsafe {
                warn_none(access, receiver, function, 133)?;
            }
            ptr::null_mut()
        } else {
            unsafe { player_object(player, 1912) }
        };
        if !client.is_null() {
            let console = unsafe { player_object(client, 96) };
            if !console.is_null() {
                // The receiver for AddString is evaluated before its GetString argument.
                let mut console_root = console;
                unsafe {
                    access.with_script_roots(
                        &[ScriptRootRegion::Object { slot: &raw mut console_root }],
                        || {
                            let mut args = [0u64; 6];
                            let bytes = args.as_mut_ptr().cast::<u8>();
                            forward_arguments(call, bytes, 0)?;
                            let result = bytes.add(28).cast::<TArrayRaw>();
                            let outcome = (|| {
                                invoke(
                                    access,
                                    receiver,
                                    "GetString",
                                    &GET_STRING,
                                    bytes,
                                    &[true, true, true, true],
                                )?;
                                invoke(access, console_root, "AddString", &ADD_STRING, result.cast(), &[true])
                            })();
                            let cleanup = access.destroy_owned_fstring(result);
                            match (outcome, cleanup) {
                                (Err(error), _) | (Ok(()), Err(error)) => Err(error),
                                (Ok(()), Ok(())) => Ok(()),
                            }
                        },
                    )?;
                }
            }
        }
    }
    Ok(())
}
