//! Canonical console, platform, and miscellaneous script-native entry points.
//!
//! Every entry is a frame-free `NativeCall` handler. The call owner constructs and releases
//! FString/TArray parameter storage on success and on error; handlers only borrow the slots
//! and write raw FString returns, publishing them with `mark_return_initialized`.
use hp2_abi::{
    FVector,
    engine::generated::{TArrayRaw, UGesture, UObject},
};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeResult},
    script_call::{CallValue, NativeCall},
    vm_string,
};
use std::{ffi::c_void, ptr};

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 21] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Wind",
        function_name: "GetWind",
        native_index: Some(425),
        handler: get_wind,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Gesture",
        function_name: "CompareGesture",
        native_index: Some(426),
        handler: compare_gesture,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Gesture",
        function_name: "CompareGesturePoint",
        native_index: Some(427),
        handler: compare_gesture_point,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "ConsoleCommand",
        native_index: None,
        handler: actor_console_command,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Error",
        native_index: Some(233),
        handler: actor_error,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.LevelInfo",
        function_name: "GetLocalURL",
        native_index: None,
        handler: local_url,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.LevelInfo",
        function_name: "GetAddressURL",
        native_index: None,
        handler: address_url,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "ClientTravel",
        native_index: None,
        handler: client_travel,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "GetPlayerNetworkAddress",
        native_index: None,
        handler: network_address,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "CopyToClipboard",
        native_index: None,
        handler: copy_clipboard,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "PasteFromClipboard",
        native_index: None,
        handler: paste_clipboard,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "ClientHearSound",
        native_index: None,
        handler: client_hear_sound,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetCurrentKeyState",
        native_index: Some(330),
        handler: current_key_state,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "AutonomousPhysics",
        native_index: Some(3971),
        handler: autonomous_physics,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Console",
        function_name: "ConsoleCommand",
        native_index: None,
        handler: console_command,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Console",
        function_name: "CreateNativeFont",
        native_index: None,
        handler: create_native_font,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Console",
        function_name: "SaveTimeDemo",
        native_index: None,
        handler: save_time_demo,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "ConsoleCommand",
        native_index: None,
        handler: player_console_command,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "CheckValidSkinPackage",
        native_index: None,
        handler: check_valid_skin_package,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "ScreenToWorld",
        native_index: Some(542),
        handler: screen_to_world,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "MoveCacheEntry",
        native_index: None,
        handler: move_cache_entry,
        default_for: None,
    },
];

/// The call's FString argument slot (a canonical `TArrayRaw` owned by the call).
fn string_slot(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<*mut TArrayRaw> {
    Ok(call.value_address(CallValue::Argument(argument), 0)?.address.cast())
}
/// NUL-terminated TCHAR data of a string argument (`vm_string::view` keeps empty strings readable).
unsafe fn string_text(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<*const c_void> {
    Ok(unsafe { vm_string::view(string_slot(call, argument)?).data })
}
/// Code units of a string argument, as the file owners take them.
unsafe fn string_units<'a>(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<&'a [u32]> {
    let slot = string_slot(call, argument)?;
    Ok(hp2_core::native_text::code_units(unsafe {
        hp2_core::native_text::fstring_units(slot.cast_const().cast())
    }))
}
/// The return FString slot, which the call owner holds as a constructed (empty) string.
fn string_return(call: &NativeCall<'_>) -> RuntimeResult<*mut c_void> {
    Ok(call.value_address(CallValue::Return, 0)?.address.cast())
}
/// Publishes a raw return the native assigned completely.
fn publish_return(call: &NativeCall<'_>) {
    // SAFETY: callers invoke this only after a complete canonical write to the effective return.
    unsafe { call.mark_return_initialized() }
}

unsafe fn get_wind(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let location = call.vector(CallValue::Argument(0), 0)?;
        let value = crate::wind_owner::get_wind(access, object.cast(), &location, |level, end, start| {
            crate::collision_owner::model_fast_line_check((*level.as_ptr()).model.cast(), *end, *start)
        })?;
        call.set_vector(CallValue::Return, 0, value)
    }
}

unsafe fn vectors<'a>(array: TArrayRaw) -> &'a [FVector] {
    if array.data.is_null() || array.num <= 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(array.data.cast(), array.num as usize) }
    }
}

unsafe fn compare_gesture_point(
    _: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let point = call.vector(CallValue::Argument(0), 0)?;
        let _accuracy = call.float(CallValue::Argument(1), 0)?;
        let points = vectors(ptr::addr_of!((*object.cast::<UGesture>()).points).read_unaligned());
        call.set_float(CallValue::Return, 0, crate::gesture::compare_gesture_point(points, point))
    }
}

unsafe fn compare_gesture(
    _: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let mouse =
            call.value_address(CallValue::Argument(0), 0)?.address.cast::<TArrayRaw>().read_unaligned();
        let accuracy = call.float(CallValue::Argument(1), 0)?;
        let points = vectors(ptr::addr_of!((*object.cast::<UGesture>()).points).read_unaligned());
        call.set_float(
            CallValue::Return,
            0,
            crate::gesture::compare_gesture(points, vectors(mouse), accuracy),
        )
    }
}

/// `Actor.ConsoleCommand`: no override initializes Result before the command target runs.
unsafe fn actor_console_command(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let text = string_text(call, 0)?;
        crate::script_console_owner::console_command(access, object.cast(), text, string_return(call)?)?;
    }
    publish_return(call);
    Ok(())
}
unsafe fn actor_error(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let text = string_text(call, 0)?;
        crate::script_console_owner::error(access, object.cast(), call, text)
    }
}
unsafe fn copy_clipboard(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::script_console_owner::clipboard_copy(access, string_text(call, 0)?) }
}
unsafe fn paste_clipboard(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::script_console_owner::clipboard_paste(access, string_return(call)?)? };
    publish_return(call);
    Ok(())
}
unsafe fn local_url(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::script_console_owner::level_url(access, object.cast(), string_return(call)?, false)? };
    publish_return(call);
    Ok(())
}
unsafe fn address_url(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::script_console_owner::level_url(access, object.cast(), string_return(call)?, true)? };
    publish_return(call);
    Ok(())
}
unsafe fn network_address(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::script_console_owner::network_address(access, object.cast(), string_return(call)?)? };
    publish_return(call);
    Ok(())
}
unsafe fn client_travel(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let url = string_text(call, 0)?;
        let travel = call.byte(CallValue::Argument(1), 0)?;
        let items = i32::from(call.boolean(CallValue::Argument(2), 0)?);
        crate::script_console_owner::client_travel(access, object.cast(), url, items, travel)
    }
}
unsafe fn client_hear_sound(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let actor = call.object(CallValue::Argument(0), 0)?.cast::<c_void>();
        let id = call.int(CallValue::Argument(1), 0)?;
        let sound = call.object(CallValue::Argument(2), 0)?.cast::<c_void>();
        let location = call.vector(CallValue::Argument(3), 0)?;
        let parameters = call.vector(CallValue::Argument(4), 0)?;
        let disable = i32::from(call.boolean(CallValue::Argument(5), 0)?);
        let looping = i32::from(call.boolean(CallValue::Argument(6), 0)?);
        crate::script_console_owner::client_hear_sound(
            access,
            object.cast(),
            actor,
            id,
            sound,
            location,
            parameters,
            disable,
            looping,
        )
    }
}
unsafe fn current_key_state(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let key = call.byte(CallValue::Argument(0), 0)?;
        let value = crate::input::current_key_state_with(
            key,
            || -> RuntimeResult<*mut hp2_abi::engine::generated::UViewport> {
                let pawn = access.native_class("Engine.PlayerPawn")?;
                if !hp2_core::object_model::is_a(object.cast(), pawn.cast()) {
                    return Ok(ptr::null_mut());
                }
                let player = (*object.cast::<hp2_abi::engine::generated::APlayerPawn>()).player;
                let viewport = access.native_class("Engine.Viewport")?;
                Ok(if hp2_core::object_model::is_a(player, viewport.cast()) {
                    player.cast()
                } else {
                    ptr::null_mut()
                })
            },
        )?;
        call.set_boolean(CallValue::Return, 0, value != 0)
    }
}
unsafe fn autonomous_physics(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let delta = call.float(CallValue::Argument(0), 0)?;
        crate::physic::exec_autonomous_physics_with(object.cast(), delta, |actor, delta| {
            crate::actor_physics_owner::perform_physics(access, actor, delta)
        })
    }
}

unsafe fn console_command(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let text = string_text(call, 0)?;
        let value = crate::console_owner::exec_command(access, object.cast(), text.cast())?;
        call.set_boolean(CallValue::Return, 0, value)
    }
}
unsafe fn create_native_font(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let name = string_text(call, 0)?;
        let height = call.int(CallValue::Argument(1), 0)?;
        let font = crate::console::create_native_font_with(
            object.cast(),
            name,
            height,
            |viewport, name, height| {
                crate::platform_owner::create_native_font(access, viewport.cast(), name.cast(), height)
            },
        )?;
        call.set_object(CallValue::Return, 0, font.cast())
    }
}
unsafe fn save_time_demo(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let value = string_slot(call, 0)?;
        crate::console::save_time_demo_with(value.cast_const().cast(), |string, _filename| {
            let text = hp2_core::native_text::fstring_units(string.cast());
            let mut filename = access.data_root().join("System");
            filename.push(crate::console::FPS_FILENAME);
            // Source execSaveTimeDemo discards appSaveStringToFile's success boolean.
            hp2_core::file_persistence::save_text_to_path(&filename, text);
            Ok(())
        })
    }
}

unsafe fn player_console_command(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let text = string_text(call, 0)?;
        let result = string_return(call)?;
        // This override initializes Result before either command target runs.
        access.write_vm_fstring_result(result.cast(), &[])?;
        publish_return(call);
        crate::script_console_owner::player_console_command(access, object.cast(), text, result)
    }
}

unsafe fn check_valid_skin_package(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let value = crate::pawn_native_files_owner::check_valid_skin_package(
            access,
            string_units(call, 0)?,
            string_units(call, 1)?,
        )?;
        call.set_boolean(CallValue::Return, 0, value)
    }
}

unsafe fn screen_to_world(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let screen = call.vector(CallValue::Argument(0), 0)?;
        let result = call.value_address(CallValue::Return, 0)?.address.cast::<FVector>();
        crate::pawn_native_files_owner::screen_to_world(access, object.cast(), screen, result)?;
    }
    publish_return(call);
    Ok(())
}

unsafe fn move_cache_entry(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let (guid, filename) = (string_units(call, 0)?, string_units(call, 1)?);
        call.set_boolean(CallValue::Return, 0, false)?;
        let moved = crate::pawn_native_files_owner::move_cache_entry(access, guid, filename)?;
        call.set_boolean(CallValue::Return, 0, moved)
    }
}
