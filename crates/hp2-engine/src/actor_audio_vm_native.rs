//! Frame-free handlers for Actor sound and music natives.
//!
//! The interpreted bridge and compiled callers share these handlers over a marshalled
//! `NativeCall`. The receiver-derived `PlaySound` family defaults resolve through `default_for`
//! at the omission point, in the original `P_GET_*_OPTX` order.

use hp2_abi::engine::generated::{AActor, TArrayRaw, UObject};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use std::ffi::c_void;

/// Immutable Actor audio registrations for the Engine native registry.
pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 8] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "PlaySound",
        native_index: Some(264),
        handler: play_sound,
        default_for: Some(play_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "PlayOwnedSound",
        native_index: None,
        handler: play_owned_sound,
        default_for: Some(play_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "DemoPlaySound",
        native_index: None,
        handler: demo_play_sound,
        default_for: Some(play_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "PlayMusic",
        native_index: None,
        handler: play_music,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "StopMusic",
        native_index: None,
        handler: stop_music,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "StopAllMusic",
        native_index: None,
        handler: stop_all_music,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "ModifySound",
        native_index: Some(567),
        handler: modify_sound,
        default_for: Some(modify_sound_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "StopSound",
        native_index: Some(568),
        handler: stop_sound,
        default_for: Some(stop_sound_default),
    },
];

/// EngineClasses.h: TransientSoundVolume/Radius/Pitch occupy AActor's opaque 652..664 ABI region.
const TRANSIENT_DEFAULTS: usize = 652;

/// Resolves a `PlaySound`-family optional at its omission point.
///
/// Slot defaults to 1; volume, radius and pitch default to the receiver's current transient
/// values (pitch is stored scaled by 64); the booleans default to false.
///
/// # Safety
/// `object` is the live receiver and `slot` is the omitted argument's initialized storage.
unsafe fn play_default(
    _: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null actor audio receiver"));
    }
    let defaults = unsafe { object.cast::<u8>().add(TRANSIENT_DEFAULTS).cast::<f32>() };
    unsafe {
        match argument {
            1 => slot.write(1),
            2 => slot.cast::<f32>().write_unaligned(defaults.read_unaligned()),
            4 => slot.cast::<f32>().write_unaligned(defaults.add(1).read_unaligned()),
            5 => slot.cast::<f32>().write_unaligned(defaults.add(2).read_unaligned() / 64.0),
            _ => {}
        }
    }
    Ok(())
}

/// `ModifySound`'s omitted `Slot` is 1.
///
/// # Safety
/// `slot` is the omitted argument's initialized byte storage.
unsafe fn modify_sound_default(
    _: CoreAccess<'_>,
    _: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if argument == 3 {
        unsafe { slot.write(1) };
    }
    Ok(())
}

/// `StopSound`'s omitted `Slot` is 1.
///
/// # Safety
/// `slot` is the omitted argument's initialized byte storage.
unsafe fn stop_sound_default(
    _: CoreAccess<'_>,
    _: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if argument == 1 {
        unsafe { slot.write(1) };
    }
    Ok(())
}

unsafe fn play(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &NativeCall<'_>,
    kind: u32,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null actor audio receiver"));
    }
    let args = crate::actor_audio::Hp2ActorAudioSound {
        sound: call.object(CallValue::Argument(0), 0)?.cast(),
        slot: call.byte(CallValue::Argument(1), 0)?,
        volume: call.float(CallValue::Argument(2), 0)?,
        no_override: i32::from(call.boolean(CallValue::Argument(3), 0)?),
        radius: call.float(CallValue::Argument(4), 0)?,
        pitch: call.float(CallValue::Argument(5), 0)?,
        disable_3d: i32::from(call.boolean(CallValue::Argument(6), 0)?),
        looping: i32::from(call.boolean(CallValue::Argument(7), 0)?),
    };
    // Preserve PlaySound's legacy caller-word test for function, state, and class nodes.
    let caller = if kind == 1 {
        call.caller().map_or(std::ptr::null_mut(), |caller| caller.node)
    } else {
        std::ptr::null_mut()
    };
    unsafe {
        crate::actor_audio_core::play_sound(access, object.cast::<AActor>(), caller, kind, &args)?;
        // Always-on subtitles: spoken `AllDialog` lines without a script-requested subtitle.
        if kind != 0 {
            crate::ui_accessibility::on_play_sound(access, object, args.sound)?;
        }
        Ok(())
    }
}

unsafe fn play_sound(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { play(access, object, call, 1) }
}
unsafe fn play_owned_sound(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { play(access, object, call, 2) }
}
unsafe fn demo_play_sound(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { play(access, object, call, 0) }
}

/// The checked address of a string argument's FString header.
fn string_slot(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<*mut c_void> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.field.kind != "Core.StrProperty" || slot.extent != size_of::<TArrayRaw>() {
        return Err(RuntimeError::new("native call value kind or width mismatch"));
    }
    Ok(slot.address.cast())
}

unsafe fn play_music(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let song = string_slot(call, 0)?;
    let fade = call.float(CallValue::Argument(1), 0)?;
    let mut handle = 0_i32;
    unsafe {
        crate::actor_audio_core::audio_command(
            access,
            object.cast(),
            0,
            song,
            0,
            0,
            0,
            fade,
            &raw mut handle,
        )?;
    }
    call.set_int(CallValue::Return, 0, handle)
}
unsafe fn stop_music(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let handle = call.int(CallValue::Argument(0), 0)?;
    let fade = call.float(CallValue::Argument(1), 0)?;
    unsafe {
        crate::actor_audio_core::audio_command(
            access,
            object.cast(),
            1,
            std::ptr::null_mut(),
            0,
            0,
            handle,
            fade,
            std::ptr::null_mut(),
        )
    }
}
unsafe fn stop_all_music(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let fade = call.float(CallValue::Argument(0), 0)?;
    unsafe {
        crate::actor_audio_core::audio_command(
            access,
            object.cast(),
            2,
            std::ptr::null_mut(),
            0,
            0,
            0,
            fade,
            std::ptr::null_mut(),
        )
    }
}
unsafe fn modify_sound(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let parameter = call.byte(CallValue::Argument(0), 0)?;
    let value = call.float(CallValue::Argument(1), 0)?;
    let sound = call.object(CallValue::Argument(2), 0)?.cast::<c_void>();
    let slot = call.byte(CallValue::Argument(3), 0)?;
    let mut playing = 0_i32;
    unsafe {
        crate::actor_audio_core::audio_command(
            access,
            object.cast(),
            3,
            sound,
            slot,
            parameter,
            0,
            value,
            &raw mut playing,
        )?;
    }
    call.set_boolean(CallValue::Return, 0, playing != 0)
}
unsafe fn stop_sound(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let sound = call.object(CallValue::Argument(0), 0)?.cast::<c_void>();
    let slot = call.byte(CallValue::Argument(1), 0)?;
    let fade = call.float(CallValue::Argument(2), 0)?;
    unsafe {
        crate::actor_audio_core::audio_command(
            access,
            object.cast(),
            4,
            sound,
            slot,
            0,
            0,
            fade,
            std::ptr::null_mut(),
        )
    }
}
