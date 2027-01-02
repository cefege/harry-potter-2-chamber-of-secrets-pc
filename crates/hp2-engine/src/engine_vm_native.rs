//! Direct canonical handlers for Engine script natives.

use hp2_abi::engine::generated::{AActor, APlayerPawn, TArrayRaw, UGameEngine, ULevel, UObject};
use hp2_core::{
    canonical_vm_native::{FrameFreeNativeSpec, FrameFreeReference},
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    native_text::{code_units, tchar_units},
    script_call::{CallValue, NativeCall},
};
use std::{ffi::c_void, ptr};

/// Frame-free catalogs, one per migrated module. Registration order is not significant.
pub static ENGINE_FRAME_FREE_CATALOGS: [&[FrameFreeNativeSpec]; 13] = [
    &FRAME_FREE_NATIVES,
    &crate::pawn_path_vm_native::FRAME_FREE_NATIVES,
    &crate::pawn_move_vm_native::FRAME_FREE_NATIVES,
    &crate::actor_script_vm_native::FRAME_FREE_NATIVES,
    &crate::canvas_vm_native::FRAME_FREE_NATIVES,
    &crate::stat_log_vm_native::FRAME_FREE_NATIVES,
    &crate::console_vm_native::FRAME_FREE_NATIVES,
    &crate::actor_file_vm_native::FRAME_FREE_NATIVES,
    &crate::actor_audio_vm_native::FRAME_FREE_NATIVES,
    &crate::scripted_texture_vm_native::FRAME_FREE_NATIVES,
    &crate::decal_vm_native::FRAME_FREE_NATIVES,
    &crate::trace_texture_vm_native::FRAME_FREE_NATIVES,
    &crate::actor_iterator_vm_native::FRAME_FREE_NATIVES,
];

/// Frame-free natives declared in this file.
pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 53] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetCollision",
        native_index: Some(262),
        handler: set_collision,
        default_for: Some(set_collision_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "EAdjustJump",
        native_index: Some(523),
        handler: pawn_adjust_jump,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetBase",
        native_index: Some(298),
        handler: set_base,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetOwner",
        native_index: Some(272),
        handler: set_owner,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Move",
        native_index: Some(266),
        handler: move_actor,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Destroy",
        native_index: Some(279),
        handler: destroy_actor,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Spawn",
        native_index: Some(278),
        handler: spawn_actor,
        default_for: Some(spawn_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetRotation",
        native_index: Some(299),
        handler: set_rotation,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "MoveSmooth",
        native_index: Some(3969),
        handler: move_smooth,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetLocation",
        native_index: Some(267),
        handler: set_location,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetCollisionSize",
        native_index: Some(283),
        handler: set_collision_size,
        default_for: Some(set_collision_size_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetTimer",
        native_index: Some(280),
        handler: set_timer,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SaveGameExists",
        native_index: Some(3972),
        handler: save_game_exists,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "SetPhysics",
        native_index: Some(3970),
        handler: set_physics,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "FastTrace",
        native_index: Some(548),
        handler: fast_trace,
        default_for: Some(fast_trace_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Trace",
        native_index: Some(277),
        handler: trace,
        default_for: Some(trace_default),
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetWorldCollisionBox",
        native_index: Some(286),
        handler: get_world_collision_box,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetRenderExtent",
        native_index: Some(274),
        handler: get_render_extent,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "LinkSkelAnim",
        native_index: None,
        handler: link_skel_anim,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetSoundDuration",
        native_index: None,
        handler: get_sound_duration,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.WarpZoneInfo",
        function_name: "Warp",
        native_index: Some(314),
        handler: warp,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.WarpZoneInfo",
        function_name: "UnWarp",
        native_index: Some(315),
        handler: un_warp,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Multiply_ColorFloat",
        native_index: Some(552),
        handler: multiply_color_float,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Multiply_FloatColor",
        native_index: Some(550),
        handler: multiply_float_color,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Add_ColorColor",
        native_index: Some(551),
        handler: add_color_color,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Subtract_ColorColor",
        native_index: Some(549),
        handler: subtract_color_color,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "GetDefaultURL",
        native_index: None,
        handler: get_default_url,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "UpdateURL",
        native_index: Some(546),
        handler: update_url,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "GetEntryLevel",
        native_index: None,
        handler: get_entry_level,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.PlayerPawn",
        function_name: "ResetKeyboard",
        native_index: Some(544),
        handler: reset_keyboard,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetURLMap",
        native_index: Some(547),
        handler: get_url_map,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetMapName",
        native_index: Some(539),
        handler: get_map_name,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetNextInt",
        native_index: None,
        handler: get_next_int,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetNextIntDesc",
        native_index: None,
        handler: get_next_int_desc,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetCacheEntry",
        native_index: None,
        handler: get_cache_entry,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetNextSkin",
        native_index: Some(545),
        handler: get_next_skin,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.GameInfo",
        function_name: "ParseKillMessage",
        native_index: None,
        handler: parse_kill_message,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ParticleFX",
        function_name: "NumParticles",
        native_index: Some(431),
        handler: particle_count,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ParticleFX",
        function_name: "AddParticle",
        native_index: Some(432),
        handler: particle_add,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ParticleFX",
        function_name: "SetParticleParams",
        native_index: Some(434),
        handler: particle_set_params,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ParticleFX",
        function_name: "RecomputeDeltas",
        native_index: Some(435),
        handler: particle_recompute,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "PickTarget",
        native_index: Some(531),
        handler: pawn_pick_target,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "PickAnyTarget",
        native_index: Some(534),
        handler: pawn_pick_any_target,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "AddPawn",
        native_index: Some(529),
        handler: pawn_add,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "RemovePawn",
        native_index: Some(530),
        handler: pawn_remove,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "WaitForLanding",
        native_index: Some(527),
        handler: pawn_wait_for_landing,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "StopWaiting",
        native_index: None,
        handler: pawn_stop_waiting,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "FindStairRotation",
        native_index: Some(524),
        handler: pawn_find_stair_rotation,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "PickWallAdjust",
        native_index: Some(526),
        handler: pawn_pick_wall_adjust,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "LineOfSightTo",
        native_index: Some(514),
        handler: pawn_line_of_sight,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "CanSee",
        native_index: Some(533),
        handler: pawn_can_see,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "pointReachable",
        native_index: Some(521),
        handler: pawn_point_reachable,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ParticleFX",
        function_name: "GetParticleParams",
        native_index: Some(433),
        handler: particle_get_params,
        default_for: None,
    },
];

/// Index of `GetParticleParams` in `FRAME_FREE_NATIVES` (the last entry).
const GET_PARTICLE_PARAMS: usize = 52;

/// `GetParticleParams` writes its retail by-value `Params` (flags 0x80, not `out`) through the caller's variable
/// (the original implicit `P_GET_STRUCT_REF`): argument ordinal 1 is a caller-lvalue reference.
pub static ENGINE_FRAME_FREE_REFERENCES: [FrameFreeReference; 1] =
    [FrameFreeReference { spec: &FRAME_FREE_NATIVES[GET_PARTICLE_PARAMS], arguments: 1 << 1 }];

const ROTATOR: &str = "Core.Object.Rotator";
const COLOR: &str = "Core.Object.Color";
const BOUNDING_BOX: &str = "Core.Object.BoundingBox";
const PARTICLE_PARAMS: &str = "Engine.ParticleFX.ParticleParams";

/// Checked address of a by-value or out struct element of exactly `T`'s width.
///
/// # Errors
/// The element is not a struct of `identity`, or its reflected width is not `size_of::<T>()`.
pub(crate) fn struct_slot<T>(
    call: &NativeCall<'_>,
    value: CallValue,
    identity: &str,
) -> RuntimeResult<*mut T> {
    let slot = call.value_address(value, 0)?;
    if slot.field.kind != "Core.StructProperty"
        || slot.extent != std::mem::size_of::<T>()
        || !slot.field.type_identity.is_some_and(|actual| actual.eq_ignore_ascii_case(identity))
    {
        return Err(RuntimeError::new("native call value kind or width mismatch"));
    }
    Ok(slot.address.cast())
}

/// Reads a plain-data struct argument without changing its bits.
///
/// # Safety
/// `T` is the plain-data ABI mirror of the reflected struct `identity`.
pub(crate) unsafe fn read_struct<T: Copy>(
    call: &NativeCall<'_>,
    value: CallValue,
    identity: &str,
) -> RuntimeResult<T> {
    Ok(unsafe { struct_slot::<T>(call, value, identity)?.read_unaligned() })
}

/// Writes a plain-data struct argument or return and publishes a return as initialized.
///
/// # Safety
/// `T` is the plain-data ABI mirror of the reflected struct `identity`.
pub(crate) unsafe fn write_struct<T: Copy>(
    call: &NativeCall<'_>,
    value: CallValue,
    identity: &str,
    data: T,
) -> RuntimeResult<()> {
    unsafe {
        struct_slot::<T>(call, value, identity)?.write_unaligned(data);
    }
    if value == CallValue::Return {
        // SAFETY: the plain-data return was completely written above.
        unsafe {
            call.mark_return_initialized();
        }
    }
    Ok(())
}

/// Address a native writes an out argument through: the caller's lvalue when one was captured,
/// otherwise the call's own argument slot (the old scratch destination for a non-lvalue).
pub(crate) fn out_address(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<*mut u8> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?.address;
    Ok(call
        .out_destinations()
        .iter()
        .find(|destination| destination.argument == argument)
        .map_or(slot, |destination| destination.storage.address))
}

/// Refreshes an out argument's slot from the lvalue the native wrote through, so the call owner's
/// copyback (which also runs after a handler error) restores the value the original left in place.
///
/// # Safety
/// The argument is a plain-data out parameter whose destination, if any, is still live.
pub(crate) unsafe fn refresh_out_slot(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<()> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    let destination = out_address(call, argument)?;
    if destination != slot.address {
        unsafe {
            ptr::copy(destination, slot.address, slot.extent);
        }
    }
    Ok(())
}

/// Stores a plain-data out value through the caller's lvalue and the argument slot.
///
/// # Safety
/// `T` is the plain-data mirror of the out argument's reflected type.
pub(crate) unsafe fn write_out<T: Copy>(
    call: &NativeCall<'_>,
    argument: usize,
    data: T,
) -> RuntimeResult<()> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.extent != std::mem::size_of::<T>() {
        return Err(RuntimeError::new("native call value kind or width mismatch"));
    }
    let destination = out_address(call, argument)?;
    unsafe {
        destination.cast::<T>().write_unaligned(data);
        slot.address.cast::<T>().write_unaligned(data);
    }
    Ok(())
}

fn string_slot(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<*mut u8> {
    let slot = call.value_address(value, 0)?;
    if slot.field.kind != "Core.StrProperty" || slot.extent != std::mem::size_of::<TArrayRaw>() {
        return Err(RuntimeError::new("native call value kind or width mismatch"));
    }
    Ok(slot.address)
}

/// Borrows an FString argument's `Len()` characters, embedded NULs included, as the old frame
/// adapters did through `fstring_units`.
///
/// # Safety
/// The argument is an initialized FString owned by the call for the lifetime of the borrow.
unsafe fn fstring_argument<'a>(
    call: &NativeCall<'a>,
    argument: usize,
) -> RuntimeResult<&'a [hp2_core::ansi::Tchar]> {
    Ok(unsafe {
        hp2_core::native_text::fstring_units(string_slot(call, CallValue::Argument(argument))?.cast())
    })
}

/// Replaces an FString out argument or return through the same canonical writer the frame
/// adapters used, so the empty-string representation and NUL truncation are unchanged.
///
/// # Safety
/// `text` does not overlap the destination allocation.
unsafe fn write_fstring(
    access: CoreAccess<'_>,
    call: &NativeCall<'_>,
    value: CallValue,
    text: &[hp2_core::ansi::Tchar],
) -> RuntimeResult<()> {
    unsafe {
        access.write_vm_fstring_result(string_slot(call, value)?.cast(), text)?;
    }
    if value == CallValue::Return {
        // SAFETY: the canonical writer left a complete FString in the return.
        unsafe {
            call.mark_return_initialized();
        }
    }
    Ok(())
}

/// Writes a UBOOL result whose owner returned an `i32` verbatim, as the old adapters stored the
/// whole word; a return held in the parameter block still gets only its reflected bit.
/// Writes exactly one byte of the bool return slot, as the original particle adapters did (`result.cast::<u8>()`).
/// The other three bytes keep whatever the caller's return storage held.
fn set_bool_byte(call: &mut NativeCall<'_>, value: bool) -> RuntimeResult<()> {
    if call.result_storage().is_some() {
        let slot = call.value_address(CallValue::Return, 0)?;
        if slot.field.kind != "Core.BoolProperty" || slot.extent != 4 {
            return Err(RuntimeError::new("native call value kind or width mismatch"));
        }
        unsafe {
            slot.address.cast::<u8>().write_unaligned(u8::from(value));
            call.mark_return_initialized();
        }
        Ok(())
    } else {
        call.set_boolean(CallValue::Return, 0, value)
    }
}

fn set_bool_word(call: &mut NativeCall<'_>, word: i32) -> RuntimeResult<()> {
    if call.result_storage().is_some() {
        let slot = call.value_address(CallValue::Return, 0)?;
        if slot.field.kind != "Core.BoolProperty" || slot.extent != 4 {
            return Err(RuntimeError::new("native call value kind or width mismatch"));
        }
        unsafe {
            slot.address.cast::<i32>().write_unaligned(word);
            call.mark_return_initialized();
        }
        Ok(())
    } else {
        call.set_boolean(CallValue::Return, 0, word != 0)
    }
}

/// Applies `AActor.SetBase` to canonical actors and dispatches relation events through Core.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_base(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let new_base = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
    unsafe { crate::level_lifecycle_owner::set_base(access, object.cast(), new_base, true) }
}

/// Applies `AActor.SetOwner` to canonical actors and dispatches relation events through Core.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_owner(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let new_owner = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
    unsafe { crate::level_lifecycle_owner::set_owner(access, object.cast(), new_owner) }
}

/// Applies `AActor.Move` through canonical Level movement and writes its UBOOL result.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn move_actor(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let delta = call.vector(CallValue::Argument(0), 0)?;
    let moved = unsafe {
        let level = (*actor).x_level.cast();
        let rotation = std::ptr::addr_of!((*actor).rotation).read_unaligned();
        let mut hit: hp2_abi::engine::generated::FCheckResult = std::mem::zeroed();
        crate::level_move_owner::move_actor(
            access, level, actor, delta, rotation, &mut hit, false, false, false, false,
        )?
    };
    call.set_boolean(CallValue::Return, 0, moved)
}

/// Runs canonical `AActor.Destroy` and writes its UBOOL return value.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn destroy_actor(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let destroyed = unsafe {
        crate::level_lifecycle_owner::destroy_actor(access, (*actor).x_level.cast(), actor, false)?
    };
    call.set_boolean(CallValue::Return, 0, destroyed)
}

/// Runs script-native spawn on canonical actors and writes the spawned object reference.
///
/// The tag is assigned to the spawned actor after the spawn returns, as before.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn spawn_actor(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let class = call.object(CallValue::Argument(0), 0)?.cast::<hp2_abi::engine::generated::UClass>();
    let owner = call.object(CallValue::Argument(1), 0)?.cast::<AActor>();
    let spawn_tag = call.name(CallValue::Argument(2), 0)?;
    let location = call.vector(CallValue::Argument(3), 0)?;
    let rotation = unsafe {
        read_struct::<hp2_abi::engine::generated::FRotator>(call, CallValue::Argument(4), ROTATOR)?
    };
    let spawned = unsafe {
        crate::live_trace_owner::creature_class_resolution(access, class, actor);
        let spawned = crate::level_spawn_actor_owner::spawn_actor(
            access,
            (*actor).x_level.cast(),
            class,
            hp2_abi::engine::generated::FName { index: 0 },
            owner,
            (*actor).instigator.cast(),
            location,
            rotation,
            std::ptr::null_mut(),
            false,
            false,
        )?;
        if !spawned.is_null() {
            std::ptr::addr_of_mut!((*spawned).tag).write_unaligned(spawn_tag);
        }
        spawned
    };
    unsafe { call.set_object(CallValue::Return, 0, spawned.cast()) }
}

/// `P_GET_VECTOR_OPTX(SpawnLocation, Location)` and `P_GET_ROTATOR_OPTX(SpawnRotation, Rotation)`.
///
/// The owner/tag optionals default to their zero storage. The old frame adapter seeded each
/// receiver default immediately before stepping its argument, which is this same order.
///
/// # Safety
/// `object` is the live receiver and `slot` the argument's constructed storage.
unsafe fn spawn_default(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    unsafe {
        match argument {
            1 | 2 => {}
            3 => slot
                .cast::<hp2_abi::FVector>()
                .write_unaligned(std::ptr::addr_of!((*actor).location).read_unaligned()),
            4 => slot
                .cast::<hp2_abi::engine::generated::FRotator>()
                .write_unaligned(std::ptr::addr_of!((*actor).rotation).read_unaligned()),
            _ => return Err(RuntimeError::new("Spawn has no optional argument at this position")),
        }
    }
    Ok(())
}

/// Moves the canonical actor to the requested rotation through Level's movement policy.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_rotation(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let rotation = unsafe {
        read_struct::<hp2_abi::engine::generated::FRotator>(call, CallValue::Argument(0), ROTATOR)?
    };
    let moved = unsafe {
        let level = (*actor).x_level.cast();
        let mut hit: hp2_abi::engine::generated::FCheckResult = std::mem::zeroed();
        crate::level_move_owner::move_actor(
            access,
            level,
            actor,
            hp2_abi::FVector { x: 0.0, y: 0.0, z: 0.0 },
            rotation,
            &mut hit,
            false,
            false,
            false,
            false,
        )?
    };
    call.set_boolean(CallValue::Return, 0, moved)
}

/// Runs the canonical actor MoveSmooth policy and writes its UBOOL result.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn move_smooth(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let delta = call.vector(CallValue::Argument(0), 0)?;
    let moved = unsafe { crate::actor_physics_owner::move_smooth(access, object.cast(), delta)? };
    call.set_boolean(CallValue::Return, 0, moved)
}

/// Applies `AActor.SetLocation` with FarMoveActor's placement and touch notifications.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_location(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let location = call.vector(CallValue::Argument(0), 0)?;
    let moved = unsafe {
        crate::level_move_owner::far_move_actor(
            access,
            (*actor).x_level.cast(),
            actor,
            location,
            false,
            false,
        )?
    };
    call.set_boolean(CallValue::Return, 0, moved)
}

struct CoreActorCollisionOps<'a>(CoreAccess<'a>);

impl crate::actor::ActorCollisionOps for CoreActorCollisionOps<'_> {
    type Error = hp2_core::core_access::RuntimeError;

    unsafe fn has_hash(&mut self, level: *mut c_void) -> RuntimeResult<bool> {
        Ok(!unsafe { (*level.cast::<hp2_abi::engine::generated::ULevel>()).hash }.is_null())
    }
    unsafe fn hash_remove(&mut self, level: *mut c_void, actor: *mut AActor) -> RuntimeResult<()> {
        unsafe { crate::level_owner::hash_remove(self.0, level.cast(), actor, false) }
    }
    unsafe fn hash_add(&mut self, level: *mut c_void, actor: *mut AActor) -> RuntimeResult<()> {
        unsafe { crate::level_owner::hash_add(self.0, level.cast(), actor) }
    }
}

/// Applies `AActor.SetCollision` directly to canonical actors.
///
/// An omitted optional flag keeps the actor's current value; an explicit `false` clears it.
/// The current values are read after all arguments are evaluated.
///
/// # Safety
/// `object` must be a live canonical actor owned by `access`.
unsafe fn set_collision(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    // Omitted arguments already hold their receiver defaults, resolved at their own position.
    let mut flags = [false; 3];
    for (argument, flag) in flags.iter_mut().enumerate() {
        *flag = call.boolean(CallValue::Argument(argument), 0)?;
    }
    let mut ops = CoreActorCollisionOps(access);
    unsafe { crate::actor::set_collision_with_ops(&mut ops, actor, flags[0], flags[1], flags[2]) }
}

/// `P_GET_UBOOL_OPTX(bCollideActors / bBlockActors / bBlockPlayers)` for `SetCollision`.
///
/// # Safety
/// `object` is the live receiver and `slot` the argument's constructed boolean storage.
unsafe fn set_collision_default(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let value = unsafe {
        match argument {
            0 => (*actor).b_collide_actors(),
            1 => (*actor).b_block_actors(),
            2 => (*actor).b_block_players(),
            _ => return Err(RuntimeError::new("SetCollision has three optional arguments")),
        }
    };
    unsafe {
        slot.cast::<u32>().write_unaligned(u32::from(value));
    }
    Ok(())
}

/// Applies `AActor.SetCollisionSize` and writes its true UBOOL result.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_collision_size(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let radius = call.float(CallValue::Argument(0), 0)?;
    let height = call.float(CallValue::Argument(1), 0)?;
    let width = call.float(CallValue::Argument(2), 0)?;
    unsafe {
        std::ptr::addr_of_mut!((*actor).collision_width).write_unaligned(width);
        let mut ops = CoreActorCollisionOps(access);
        crate::actor::set_collision_size_with_ops(&mut ops, actor, radius, height)?;
    }
    call.set_boolean(CallValue::Return, 0, true)
}

/// `P_GET_FLOAT_OPTX(NewRadius / NewHeight / NewWidth, CollisionRadius / Height / Width)`.
///
/// The old frame adapter seeded all three receiver values even though only `NewWidth` is
/// optional in retail; the retail declaration omits nothing else, so this hook only ever
/// runs for `NewWidth`, now read at its own position rather than before the first argument.
///
/// # Safety
/// `object` is the live receiver and `slot` the argument's constructed float storage.
unsafe fn set_collision_size_default(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let value = unsafe {
        match argument {
            0 => std::ptr::addr_of!((*actor).collision_radius).read_unaligned(),
            1 => std::ptr::addr_of!((*actor).collision_height).read_unaligned(),
            2 => std::ptr::addr_of!((*actor).collision_width).read_unaligned(),
            _ => return Err(RuntimeError::new("SetCollisionSize has three arguments")),
        }
    };
    unsafe {
        slot.cast::<f32>().write_unaligned(value);
    }
    Ok(())
}

/// Applies `AActor.SetTimer` through its field-only actor policy.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_timer(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let timer_rate = call.float(CallValue::Argument(0), 0)?;
    let looping = call.boolean(CallValue::Argument(1), 0)?;
    unsafe {
        crate::actor::exec_set_timer(object.cast(), timer_rate, i32::from(looping));
    }
    Ok(())
}

/// Queries the canonical save-slot path for `Save9.usa`.
///
/// # Safety
/// `access` owns the live file channel.
unsafe fn save_game_exists(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let size = crate::file_channel_owner::save_slot_file_size(access, 9)?;
    call.set_boolean(CallValue::Return, 0, crate::actor::save_game_exists(size))
}

struct CoreSetPhysicsOps<'a>(CoreAccess<'a>);

impl crate::physic::dispatch::SetPhysicsOps for CoreSetPhysicsOps<'_> {
    type Error = hp2_core::core_access::RuntimeError;

    unsafe fn set_base(&mut self, actor: *mut AActor, new_base: *mut AActor) -> RuntimeResult<()> {
        unsafe { crate::level_lifecycle_owner::set_base(self.0, actor, new_base, true) }
    }
    unsafe fn find_base(&mut self, actor: *mut AActor) -> RuntimeResult<()> {
        unsafe { crate::actor_physics_owner::find_base(self.0, actor) }
    }
}

/// Applies `AActor.SetPhysics` through the shared Core/native physics policy.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn set_physics(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let new_physics = call.byte(CallValue::Argument(0), 0)?;
    let mut ops = CoreSetPhysicsOps(access);
    unsafe {
        crate::physic::dispatch::set_physics_with_ops(
            &mut ops,
            object.cast(),
            new_physics,
            std::ptr::null_mut(),
        )
    }
}

/// Performs `AActor.Trace` with canonical Level tracing; the hit outputs are published only
/// after the trace succeeds, through the caller's live lvalues.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn trace(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let trace_end = call.vector(CallValue::Argument(2), 0)?;
    let trace_start = call.vector(CallValue::Argument(3), 0)?;
    let trace_actors = call.boolean(CallValue::Argument(4), 0)?;
    let trace_extent = call.vector(CallValue::Argument(5), 0)?;
    unsafe {
        let mut hit: hp2_abi::engine::generated::FCheckResult = std::mem::zeroed();
        hit.time = 1.0;
        let trace_flags = if trace_actors {
            crate::levact::TRACE_ALL_COLLIDING
        } else {
            crate::levact::TRACE_LEVEL | crate::levact::TRACE_MOVERS
        };
        crate::level_trace_owner::single_line_check(
            access,
            (*actor).x_level.cast(),
            &mut hit,
            actor,
            trace_end,
            trace_start,
            trace_flags,
            trace_extent,
            0,
        )?;
        write_out(call, 0, hit.location)?;
        write_out(call, 1, hit.normal)?;
        call.set_object(CallValue::Return, 0, hit.actor.cast())
    }
}

/// `P_GET_VECTOR_OPTX(TraceStart, Location)`, `P_GET_UBOOL_OPTX(bTraceActors, bCollideActors)` and
/// the zero `Extent` for `Trace`, each resolved at its own position.
///
/// # Safety
/// `object` is the live receiver and `slot` the argument's constructed storage.
unsafe fn trace_default(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    unsafe {
        match argument {
            3 => slot
                .cast::<hp2_abi::FVector>()
                .write_unaligned(std::ptr::addr_of!((*actor).location).read_unaligned()),
            4 => slot.cast::<u32>().write_unaligned(u32::from((*actor).b_collide_actors())),
            5 => slot.cast::<hp2_abi::FVector>().write_unaligned(hp2_abi::FVector { x: 0.0, y: 0.0, z: 0.0 }),
            _ => return Err(RuntimeError::new("Trace has no optional argument at this position")),
        }
    }
    Ok(())
}

/// Computes canonical world collision bounds with the requested visual primitive selection.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn get_world_collision_box(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let visual = call.boolean(CallValue::Argument(0), 0)?;
    unsafe {
        let bounds = crate::collision_owner::actor_collision_box_visual(access, object.cast(), visual)?;
        write_struct(call, CallValue::Return, BOUNDING_BOX, bounds)
    }
}

/// Performs `AActor.FastTrace` against the actor's canonical level model.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn fast_trace(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let trace_end = call.vector(CallValue::Argument(0), 0)?;
    let trace_start = call.vector(CallValue::Argument(1), 0)?;
    let clear = unsafe {
        let level = (*actor).x_level.cast::<hp2_abi::engine::generated::ULevel>();
        let model = (*level).model.cast::<hp2_abi::engine::generated::UModel>();
        crate::collision_owner::model_fast_line_check(model, trace_end, trace_start)?
    };
    call.set_boolean(CallValue::Return, 0, clear)
}

/// `P_GET_VECTOR_OPTX(TraceStart, Location)` for `FastTrace`.
///
/// # Safety
/// `object` is the live receiver and `slot` the argument's constructed vector storage.
unsafe fn fast_trace_default(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    argument: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if argument != 1 {
        return Err(RuntimeError::new("FastTrace has one optional argument"));
    }
    let actor = object.cast::<AActor>();
    unsafe {
        slot.cast::<hp2_abi::FVector>()
            .write_unaligned(std::ptr::addr_of!((*actor).location).read_unaligned());
    }
    Ok(())
}

/// Returns local visual primitive bounds as a canonical render extent.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn get_render_extent(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let extent = unsafe { crate::collision_owner::actor_render_extent(access, object.cast())? };
    call.set_vector(CallValue::Return, 0, extent)
}

/// Applies `AWarpZoneInfo.Warp`/`UnWarp` through the caller's live out lvalues.
///
/// # Safety
/// `object` is a live canonical warp zone owned by `access`.
unsafe fn warp_transform(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
    forward: bool,
) -> RuntimeResult<()> {
    let location = out_address(call, 0)?;
    let velocity = out_address(call, 1)?;
    let rotation = out_address(call, 2)?;
    unsafe {
        let outcome = crate::warp_owner::transform(
            access,
            object.cast(),
            location.cast(),
            velocity.cast(),
            rotation.cast(),
            forward,
        );
        for argument in 0..3 {
            refresh_out_slot(call, argument)?;
        }
        outcome
    }
}

/// Applies `AWarpZoneInfo.Warp`.
///
/// # Safety
/// `object` is a live canonical warp zone owned by `access`.
unsafe fn warp(access: CoreAccess<'_>, object: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe { warp_transform(access, object, call, true) }
}

/// Applies `AWarpZoneInfo.UnWarp` using the inverse coordinate transform.
///
/// # Safety
/// `object` is a live canonical warp zone owned by `access`.
unsafe fn un_warp(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { warp_transform(access, object, call, false) }
}

/// Reads the canonical Sound duration; a null sound returns zero as in the source native.
///
/// # Safety
/// `access` owns the live Engine.Sound class and sound object.
unsafe fn get_sound_duration(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let sound = call.object(CallValue::Argument(0), 0)?;
    if sound.is_null() {
        return call.set_float(CallValue::Return, 0, 0.0);
    }
    let class = access.native_class("Engine.Sound")?;
    if !unsafe { hp2_core::object_model::is_a(sound.cast(), class.cast()) } {
        return Err(RuntimeError::new("AActor.GetSoundDuration received a non-Sound object"));
    }
    let duration = unsafe { crate::sound_owner::get_duration(access, sound.cast())? };
    call.set_float(CallValue::Return, 0, duration)
}

/// Links or clears the actor's skeletal animation resource.
///
/// # Safety
/// `object` is a live canonical actor owned by `access`.
unsafe fn link_skel_anim(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let animation = call.object(CallValue::Argument(0), 0)?;
    if unsafe { crate::actor_anim::link_skeletal_animation(object.cast(), animation.cast()) } != 0 {
        return Err(RuntimeError::new("AActor.LinkSkelAnim received a null Actor"));
    }
    Ok(())
}

/// Implements the native FColor-times-float operator through the shared color kernel.
///
/// # Safety
/// The call's FColor arguments and return follow the retail declaration.
unsafe fn multiply_color_float(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let color = read_struct::<hp2_abi::FColor>(call, CallValue::Argument(0), COLOR)?;
        let factor = call.float(CallValue::Argument(1), 0)?;
        write_struct(call, CallValue::Return, COLOR, crate::actor_color::multiply_color_float(color, factor))
    }
}

/// Implements the native float-times-FColor operator through the shared color kernel.
///
/// # Safety
/// The call's FColor arguments and return follow the retail declaration.
unsafe fn multiply_float_color(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let factor = call.float(CallValue::Argument(0), 0)?;
        let color = read_struct::<hp2_abi::FColor>(call, CallValue::Argument(1), COLOR)?;
        write_struct(call, CallValue::Return, COLOR, crate::actor_color::multiply_float_color(factor, color))
    }
}

/// Implements native FColor addition with the shared color kernel.
///
/// # Safety
/// The call's FColor arguments and return follow the retail declaration.
unsafe fn add_color_color(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let left = read_struct::<hp2_abi::FColor>(call, CallValue::Argument(0), COLOR)?;
        let right = read_struct::<hp2_abi::FColor>(call, CallValue::Argument(1), COLOR)?;
        write_struct(call, CallValue::Return, COLOR, crate::actor_color::add_color_color(left, right))
    }
}

/// Implements native FColor subtraction with the shared color kernel.
///
/// # Safety
/// The call's FColor arguments and return follow the retail declaration.
unsafe fn subtract_color_color(
    _access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let left = read_struct::<hp2_abi::FColor>(call, CallValue::Argument(0), COLOR)?;
        let right = read_struct::<hp2_abi::FColor>(call, CallValue::Argument(1), COLOR)?;
        write_struct(call, CallValue::Return, COLOR, crate::actor_color::subtract_color_color(left, right))
    }
}

/// Substitutes the three GameInfo kill-message tokens into a canonical FString result.
///
/// # Safety
/// The call's four FString arguments and FString return follow the retail declaration.
unsafe fn parse_kill_message(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let message = crate::game_info::parse_kill_message(
            fstring_argument(call, 0)?,
            fstring_argument(call, 1)?,
            fstring_argument(call, 2)?,
            fstring_argument(call, 3)?,
        );
        write_fstring(access, call, CallValue::Return, &message)
    }
}

/// Resolves the next map through the shared Engine search-path policy.
///
/// # Safety
/// The call's two FString arguments, int and FString return follow the retail declaration.
unsafe fn get_map_name(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let dir = call.int(CallValue::Argument(2), 0)?;
    unsafe {
        write_fstring(access, call, CallValue::Return, &[])?;
        let value = crate::pawn_native_files_owner::get_map_name(
            access,
            code_units(fstring_argument(call, 0)?),
            code_units(fstring_argument(call, 1)?),
            dir,
        )?;
        write_fstring(access, call, CallValue::Return, tchar_units(&value))
    }
}

/// Copies the live GameEngine URL map into the result FString.
///
/// # Safety
/// The actor and its Level/GameEngine chain are live canonical values owned by `access`.
unsafe fn get_url_map(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    if actor.is_null() {
        return Err(RuntimeError::new("GetURLMap received a null canonical Actor"));
    }
    let level = unsafe { (*actor).x_level.cast::<ULevel>() };
    if level.is_null() {
        return Err(RuntimeError::new("GetURLMap Actor has no canonical Level"));
    }
    let engine = unsafe { (*level).base.engine.cast::<UGameEngine>() };
    if engine.is_null() {
        return Err(RuntimeError::new("GetURLMap Level has no canonical GameEngine"));
    }
    unsafe {
        let map = hp2_core::native_text::fstring_units(std::ptr::addr_of!((*engine).last_url.map));
        write_fstring(access, call, CallValue::Return, map)
    }
}

/// Returns the saved DefaultPlayer URL option through the canonical URL owner.
///
/// # Safety
/// The call's FString argument and return follow the retail declaration.
unsafe fn get_default_url(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let value =
            crate::pawn_native_files_owner::get_default_url(access, code_units(fstring_argument(call, 0)?))?;
        write_fstring(access, call, CallValue::Return, tchar_units(&value))
    }
}

/// Runs PlayerPawn.ResetKeyboard against the actual local input class.
///
/// # Safety
/// `object` is a live canonical PlayerPawn.
unsafe fn reset_keyboard(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::pawn_native_files_owner::reset_keyboard(access, object.cast()) }
}

/// Returns `UGameEngine.GEntry`'s level-info actor without C++ service dispatch.
///
/// # Safety
/// The PlayerPawn and its Level/GameEngine/Entry chain are live canonical values.
unsafe fn get_entry_level(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let info = entry_level_info(object)?;
        call.set_object(CallValue::Return, 0, info)
    }
}

/// Returns the Entry level-info actor for the same canonical owner chain as GetEntryLevel.
///
/// # Safety
/// `object` is a live PlayerPawn whose Level, GameEngine and Entry level remain live.
pub(crate) unsafe fn entry_level_info(object: *mut UObject) -> RuntimeResult<*mut UObject> {
    let pawn = object.cast::<APlayerPawn>();
    if pawn.is_null() {
        return Err(RuntimeError::new("GetEntryLevel received a null canonical PlayerPawn"));
    }
    let level = unsafe { (*pawn).base.base.x_level.cast::<ULevel>() };
    if level.is_null() {
        return Err(RuntimeError::new("GetEntryLevel PlayerPawn has no canonical Level"));
    }
    let engine = unsafe { (*level).base.engine.cast::<UGameEngine>() };
    if engine.is_null() {
        return Err(RuntimeError::new("GetEntryLevel Level has no canonical GameEngine"));
    }
    let entry = unsafe { (*engine).g_entry.cast::<ULevel>() };
    if entry.is_null() {
        return Err(RuntimeError::new("GetEntryLevel GameEngine has no Entry Level"));
    }
    let info = unsafe { crate::package_map_level_owner::level_info(entry)? };
    Ok(info.cast())
}

/// Adds and optionally persists one URL option through the canonical URL policy.
///
/// # Safety
/// `object` is a live canonical PlayerPawn owned by `access`.
unsafe fn update_url(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let save = call.boolean(CallValue::Argument(2), 0)?;
    unsafe {
        crate::pawn_native_files_owner::update_url(
            access,
            object.cast(),
            code_units(fstring_argument(call, 0)?),
            code_units(fstring_argument(call, 1)?),
            save,
        )
    }
}

/// Reads the selected canonical Cache.ini row into its two out FString arguments.
///
/// Both outs are cleared before the lookup, so a failed lookup leaves them empty.
///
/// # Safety
/// The call's out FString slots follow the retail declaration.
unsafe fn get_cache_entry(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let number = call.int(CallValue::Argument(0), 0)?;
    let found = unsafe {
        write_fstring(access, call, CallValue::Argument(1), &[])?;
        write_fstring(access, call, CallValue::Argument(2), &[])?;
        let entry = crate::pawn_native_files_owner::get_cache_entry(access, number)?;
        if let Some((guid, filename)) = entry {
            write_fstring(access, call, CallValue::Argument(1), tchar_units(&guid))?;
            write_fstring(access, call, CallValue::Argument(2), tchar_units(&filename))?;
            true
        } else {
            false
        }
    };
    call.set_boolean(CallValue::Return, 0, found)
}

/// Returns the next registry object name using Core-owned registry policy.
///
/// # Safety
/// The call's FString argument, int and FString return follow the retail declaration.
unsafe fn get_next_int(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let number = call.int(CallValue::Argument(1), 0)?;
    unsafe {
        let value = crate::pawn_native_files_owner::get_next_int(
            access,
            code_units(fstring_argument(call, 0)?),
            number,
        )?;
        write_fstring(access, call, CallValue::Return, tchar_units(&value))
    }
}

/// Returns registry object and description strings through the two out FString arguments.
///
/// # Safety
/// The call's out FString slots follow the retail declaration.
unsafe fn get_next_int_desc(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let number = call.int(CallValue::Argument(1), 0)?;
    unsafe {
        let (entry, description) = crate::pawn_native_files_owner::get_next_int_desc(
            access,
            code_units(fstring_argument(call, 0)?),
            number,
        )?;
        write_fstring(access, call, CallValue::Argument(2), tchar_units(&entry))?;
        write_fstring(access, call, CallValue::Argument(3), tchar_units(&description))
    }
}

/// Selects a texture registry entry using the shared Core/native skin policy.
///
/// # Safety
/// The call's out FString slots follow the retail declaration.
unsafe fn get_next_skin(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let direction = call.int(CallValue::Argument(2), 0)?;
    unsafe {
        let (skin, description) = crate::pawn_native_files_owner::get_next_skin(
            access,
            code_units(fstring_argument(call, 0)?),
            code_units(fstring_argument(call, 1)?),
            direction,
        )?;
        write_fstring(access, call, CallValue::Argument(3), tchar_units(&skin))?;
        write_fstring(access, call, CallValue::Argument(4), tchar_units(&description))
    }
}

unsafe fn particle_count(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let count = unsafe { crate::particle_fx_owner::num_particles(access, object.cast())? };
    call.set_int(CallValue::Return, 0, count)
}

unsafe fn particle_add(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let id = call.int(CallValue::Argument(0), 0)?;
    let location = call.vector(CallValue::Argument(1), 0)?;
    unsafe { crate::particle_fx_owner::add_particle(access, object.cast(), id, &location) }
}

/// `SetParticleParams(int, ParticleParams)`: the retail declaration passes the struct by value,
/// so the call's copy-in slot is the struct the owner reads.
///
/// # Safety
/// `object` is a live canonical ParticleFX owned by `access`.
unsafe fn particle_set_params(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let id = call.int(CallValue::Argument(0), 0)?;
    unsafe {
        let params = struct_slot::<crate::particle_fx::FParticleParams>(
            call,
            CallValue::Argument(1),
            PARTICLE_PARAMS,
        )?;
        let found = crate::particle_fx_owner::set_particle_params(access, object.cast(), id, params)?;
        set_bool_byte(call, found)
    }
}

/// `GetParticleParams(int, ParticleParams)`: fills the `Params` argument, which the bridge captures as a caller
/// reference (copy-in, copyback after the handler, also on error), and returns whether the id exists
/// (one-byte bool write, as the original).
///
/// # Safety
/// `object` is a live canonical ParticleFX owned by `access`.
unsafe fn particle_get_params(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let id = call.int(CallValue::Argument(0), 0)?;
    unsafe {
        let params = struct_slot::<crate::particle_fx::FParticleParams>(
            call,
            CallValue::Argument(1),
            PARTICLE_PARAMS,
        )?;
        let found = crate::particle_fx_owner::get_particle_params(access, object.cast(), id, params)?;
        set_bool_byte(call, found)
    }
}

unsafe fn particle_recompute(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let id = call.int(CallValue::Argument(0), 0)?;
    let found = unsafe { crate::particle_fx_owner::recompute_deltas(access, object.cast(), id)? };
    set_bool_byte(call, found)
}

unsafe fn pawn_pick_target(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { pawn_pick(access, object, call, false) }
}

unsafe fn pawn_pick_any_target(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { pawn_pick(access, object, call, true) }
}

/// Pawn.PickTarget / PickAnyTarget(out float bestAim, out float bestDist, vector FireDir, vector projStart).
///
/// The target owner reads and rewrites both floats while it scans, so it receives the caller's
/// destination lvalues; the slots are refreshed from them afterwards so the call owner's copyback
/// (which also runs when this handler fails) restores what the original left in place.
///
/// # Safety
/// `object` is a live canonical pawn owned by `access`.
unsafe fn pawn_pick(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
    any: bool,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Canonical target selection requires a Pawn and result storage"));
    }
    let aim = out_address(call, 0)?.cast::<f32>();
    let distance = out_address(call, 1)?.cast::<f32>();
    let direction = call.vector(CallValue::Argument(2), 0)?;
    let start = call.vector(CallValue::Argument(3), 0)?;
    unsafe {
        let selected = if any {
            crate::pawn_native_ai_owner::pick_any_target(
                access,
                object.cast(),
                aim,
                distance,
                direction,
                start,
            )
        } else {
            crate::pawn_native_ai_owner::pick_target(access, object.cast(), aim, distance, direction, start)
                .map(|pawn| pawn.cast::<AActor>())
        };
        refresh_out_slot(call, 0)?;
        refresh_out_slot(call, 1)?;
        call.set_object(CallValue::Return, 0, selected?.cast())
    }
}

unsafe fn pawn_add(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::pawn_native_ai_owner::add_pawn(object.cast()) }
}
unsafe fn pawn_remove(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::pawn_native_ai_owner::remove_pawn(object.cast()) }
}

unsafe fn pawn_wait_for_landing(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::pawn_native_ai_owner::wait_for_landing(object.cast()) }
}
unsafe fn pawn_stop_waiting(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { crate::pawn_native_ai_owner::stop_waiting(object.cast()) }
}

unsafe fn pawn_find_stair_rotation(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let delta = call.float(CallValue::Argument(0), 0)?;
    let rotation = unsafe { crate::pawn_native_ai_owner::find_stair_rotation(access, object.cast(), delta)? };
    call.set_int(CallValue::Return, 0, rotation)
}

unsafe fn pawn_pick_wall_adjust(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        crate::pawn_native_move::clock_find_path_begin(object.cast())
            .map_err(|_| RuntimeError::new("Canonical PickWallAdjust clock failed"))?;
        let adjusted = crate::actor_tick_owner::pick_wall_adjust(access, object.cast())?;
        set_bool_word(call, adjusted)?;
        crate::pawn_native_move::clock_find_path_end(object.cast())
            .map_err(|_| RuntimeError::new("Canonical PickWallAdjust unclock failed"))
    }
}
unsafe fn pawn_line_of_sight(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { pawn_sight(access, object, call, 0) }
}
unsafe fn pawn_can_see(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { pawn_sight(access, object, call, 1) }
}
unsafe fn pawn_sight(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
    show_self: i32,
) -> RuntimeResult<()> {
    let other = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
    let visible =
        unsafe { crate::actor_tick_owner::line_of_sight_to(access, object.cast(), other, show_self)? };
    call.set_boolean(CallValue::Return, 0, visible)
}

unsafe fn pawn_point_reachable(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let point = call.vector(CallValue::Argument(0), 0)?;
    unsafe {
        crate::pawn_native_move::clock_find_path_begin(object.cast())
            .map_err(|_| RuntimeError::new("Canonical pointReachable clock failed"))?;
        let reachable = crate::pawn_reach_owner::point_reachable(access, object.cast(), point, 0)?;
        set_bool_word(call, reachable)?;
        crate::pawn_native_move::clock_find_path_end(object.cast())
            .map_err(|_| RuntimeError::new("Canonical pointReachable unclock failed"))
    }
}

unsafe fn pawn_adjust_jump(
    _access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let pawn = object.cast::<hp2_abi::engine::generated::APawn>();
        let mut velocity = (*pawn).base.velocity;
        crate::pawn_reach::suggest_jump_velocity(pawn, (*pawn).destination, &raw mut velocity)
            .map_err(|status| RuntimeError::new(&format!("Canonical EAdjustJump failed ({status})")))?;
        // The source computes the jump before P_FINISH, and never writes Pawn.Velocity.
        call.set_vector(CallValue::Return, 0, velocity)
    }
}
