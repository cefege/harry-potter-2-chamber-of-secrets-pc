//! Canonical Engine file, texture import and platform query natives.
//!
//! Every entry is a frame-free `NativeCall` handler: the call owner constructs and releases the
//! FString parameter storage on success and on error, so handlers only borrow the slots.
use hp2_abi::engine::generated::{AActor, TArrayRaw, ULevel, UObject, UViewport};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    native_text,
    script_call::{CallValue, NativeCall},
};

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 9] = [
    FrameFreeNativeSpec {
        class_name: "Engine.GameInfo",
        function_name: "GetNetworkNumber",
        native_index: None,
        handler: network_number,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "CreateTextureFromScreenShot",
        native_index: Some(322),
        handler: screen_shot,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "CreateTextureFromBMP",
        native_index: Some(321),
        handler: from_bmp,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SaveObjectAsFile",
        native_index: Some(323),
        handler: save_object,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "LoadObjectAsFile",
        native_index: Some(324),
        handler: load_object,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SaveGameSaveInfo",
        native_index: Some(325),
        handler: save_info,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "LoadGameSaveInfo",
        native_index: Some(326),
        handler: load_info,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "IsOSVer2kOrXP",
        native_index: Some(327),
        handler: is_windows_version,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "IsSoftwareRendering",
        native_index: Some(329),
        handler: is_software_rendering,
        default_for: None,
    },
];

/// The call's FString argument slot (a canonical `TArrayRaw` owned by the call).
fn string_slot(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<*const TArrayRaw> {
    Ok(call.value_address(CallValue::Argument(argument), 0)?.address.cast_const().cast())
}

/// These natives publish their bool as the single byte the frame adapters wrote
/// (`bool` at the result pointer), not as `set_boolean`'s whole 0/1 word; neighbouring
/// result bytes belong to the caller and stay untouched.
fn return_byte_bool(call: &mut NativeCall<'_>, value: bool) -> RuntimeResult<()> {
    let slot = call.value_address(CallValue::Return, 0)?;
    // SAFETY: the return slot is at least one byte (a four-byte bool word) and writable by contract;
    // marking it initialized follows the successful write.
    unsafe {
        slot.address.write(u8::from(value));
        call.mark_return_initialized();
    }
    Ok(())
}

unsafe fn network_number(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let level = (*object.cast::<AActor>()).x_level.cast::<ULevel>();
        if level.is_null() {
            return Err(RuntimeError::new("GetNetworkNumber GameInfo has no Level"));
        }
        let driver = (*level).base.net_driver.cast::<hp2_abi::engine::generated::UNetDriver>();
        let text = if driver.is_null() {
            &[][..]
        } else {
            crate::network_owner::low_level_network_number(access, driver)?
        };
        let result = call.value_address(CallValue::Return, 0)?.address;
        access.write_vm_fstring_result(result.cast(), native_text::tchar_units(text))?;
        // SAFETY: the write above assigned a complete canonical FString to the return slot.
        call.mark_return_initialized();
        Ok(())
    }
}
unsafe fn is_windows_version(
    _: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // UnScript.cpp's non-MSVC branch is unconditionally false.
    return_byte_bool(call, false)
}
unsafe fn is_software_rendering(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let value =
        access.config_get_units(hp2_core::lit!("Engine.Engine"), hp2_core::lit!("GameRenderDevice"))?;
    let software = if let Some(mut value) = value {
        value.push(0);
        unsafe {
            hp2_core::ansi::stricmp(
                value.as_ptr().cast(),
                hp2_core::lit!("SoftDrv.SoftwareRenderDevice").as_ptr().cast(),
            ) == 0
        }
    } else {
        false
    };
    hp2_core::ansi_trace::with_process_state(|state| unsafe {
        hp2_core::ansi_trace::record_software_rendering(state, object.cast(), software)
    });
    let observer = {
        let state = access
            .owner_context::<crate::core_owner::EngineState>()
            .ok_or_else(|| RuntimeError::new("Software rendering query has no Engine owner"))?;
        state.spawn_instrumentation.borrow().clone()
    };
    if let Some(observer) = observer {
        observer.on_spawn_instrumentation(
            access,
            crate::core_owner::SpawnInstrumentationEvent::SoftwareRendering {
                actor: object.cast(),
                software,
            },
        )?;
    }
    return_byte_bool(call, software)
}
unsafe fn screen_shot(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let viewport = call.object(CallValue::Argument(0), 0)?.cast::<UViewport>();
        let texture = crate::texture_owner::image::from_screen_shot(access, call, viewport)?;
        call.set_object(CallValue::Return, 0, texture)
    }
}
unsafe fn from_bmp(access: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe {
        let texture =
            crate::texture_owner::image::from_bmp(access, string_slot(call, 0)?, string_slot(call, 1)?)?;
        call.set_object(CallValue::Return, 0, texture)
    }
}
unsafe fn transfer(
    access: CoreAccess<'_>,
    call: &mut NativeCall<'_>,
    operation: crate::actor_files::FileOperation,
) -> RuntimeResult<()> {
    unsafe {
        let path = string_slot(call, 0)?;
        let object = call.object(CallValue::Argument(1), 0)?;
        let success = crate::actor_files_owner::transfer_file(access, operation, path, object)?;
        return_byte_bool(call, success)
    }
}
unsafe fn save_object(a: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe { transfer(a, call, crate::actor_files::FileOperation::SaveObject) }
}
unsafe fn load_object(a: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe { transfer(a, call, crate::actor_files::FileOperation::LoadObject) }
}
unsafe fn save_info(a: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe { transfer(a, call, crate::actor_files::FileOperation::SaveInfo) }
}
unsafe fn load_info(a: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe { transfer(a, call, crate::actor_files::FileOperation::LoadInfo) }
}
