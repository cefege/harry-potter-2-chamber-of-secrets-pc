//! Frame-free script path/search natives; policy stays in the shared route/pawn modules.
use hp2_abi::{
    FVector,
    engine::generated::{AActor, APawn, UObject},
};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use std::ptr;

/// Path natives declared on `Engine.Pawn`, `Engine.NavigationPoint` and `Engine.Actor`.
///
/// Optional `bSinglePath`/`bClearPaths` carry source constants (0 and 1), not receiver state, so
/// no `default_for` hook applies; the handlers resolve omission from argument presence.
pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 9] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "actorReachable",
        native_index: Some(520),
        handler: actor_reachable,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "FindPathTo",
        native_index: Some(518),
        handler: find_path_to,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "FindPathToward",
        native_index: Some(517),
        handler: find_path_toward,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "FindRandomDest",
        native_index: Some(525),
        handler: find_random_dest,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "FindPath",
        native_index: Some(553),
        handler: find_path,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "ClearPaths",
        native_index: Some(522),
        handler: clear_paths,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.NavigationPoint",
        function_name: "describeSpec",
        native_index: Some(519),
        handler: describe_spec,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "PlayerCanSeeMe",
        native_index: Some(532),
        handler: player_can_see_me,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "FindBestInventoryPath",
        native_index: Some(540),
        handler: inventory_path,
        default_for: None,
    },
];
unsafe fn timed<T>(pawn: *mut UObject, body: impl FnOnce() -> RuntimeResult<T>) -> RuntimeResult<T> {
    unsafe { crate::pawn_native_move::clock_find_path_begin(pawn.cast()) }
        .map_err(|_| RuntimeError::new("Canonical path clock failed"))?;
    let value = body()?;
    unsafe { crate::pawn_native_move::clock_find_path_end(pawn.cast()) }
        .map_err(|_| RuntimeError::new("Canonical path unclock failed"))?;
    Ok(value)
}
/// An optional boolean as the integer the path owner takes, or `default` when omitted.
fn optional_flag(call: &NativeCall<'_>, argument: usize, default: i32) -> RuntimeResult<i32> {
    if call.is_present(argument)? {
        Ok(i32::from(call.boolean(CallValue::Argument(argument), 0)?))
    } else {
        Ok(default)
    }
}
unsafe fn actor_reachable(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let target = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
        let value = if target.is_null() {
            0
        } else {
            timed(object, || crate::pawn_native_move_owner::actor_reachable(access, object.cast(), target))?
        };
        call.set_boolean(CallValue::Return, 0, value != 0)
    }
}
unsafe fn find_path_to(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let point: FVector = call.vector(CallValue::Argument(0), 0)?;
        let single = optional_flag(call, 1, 0)?;
        let clear = optional_flag(call, 2, 1)?;
        let value = timed(object, || {
            crate::pawn_native_move_owner::find_path_to(access, object.cast(), point, single, clear)
        })?;
        call.set_object(CallValue::Return, 0, value.cast())
    }
}
unsafe fn find_path_toward(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let goal = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
        let single = optional_flag(call, 1, 0)?;
        let clear = optional_flag(call, 2, 1)?;
        let value = if goal.is_null() {
            ptr::null_mut()
        } else {
            timed(object, || {
                crate::pawn_native_move_owner::find_path_toward(access, object.cast(), goal, single, clear)
            })?
        };
        call.set_object(CallValue::Return, 0, value.cast())
    }
}
unsafe fn find_random_dest(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let clear = optional_flag(call, 0, 1)?;
        let value =
            timed(object, || crate::pawn_native_move_owner::find_random_dest(access, object.cast(), clear))?;
        call.set_object(CallValue::Return, 0, value.cast())
    }
}
unsafe fn find_path(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let start = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
        let class = i32::from_ne_bytes(call.name(CallValue::Argument(1), 0)?);
        let value = crate::pawn_native_move_owner::find_path(access, object.cast(), start, class)?;
        call.set_object(CallValue::Return, 0, value.cast())
    }
}
unsafe fn clear_paths(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { timed(object, || crate::route_owner::clear_paths(access, object.cast())) }
}
/// Pawn.FindBestInventoryPath(out float Weight, bool bPredictRespawns).
///
/// The path owner re-reads the caller's `Weight` after the search because script reached during the
/// search can mutate it, so the owner receives the caller's destination lvalue when one exists. The
/// argument slot is then refreshed from that lvalue so the call owner's copyback, which also runs
/// when this handler fails, restores the same value rather than a stale copy-in.
///
/// # Safety
/// `object` must be a live canonical pawn owned by `access`.
unsafe fn inventory_path(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let predict = call.boolean(CallValue::Argument(1), 0)?;
        let slot = call.value_address(CallValue::Argument(0), 0)?.address.cast::<f32>();
        let weight_out = call
            .out_destinations()
            .iter()
            .find(|destination| destination.argument == 0)
            .map_or(slot, |destination| destination.storage.address.cast::<f32>());
        let initial = weight_out.read_unaligned();
        let value = timed(object, || {
            crate::pawn_native_move_owner::find_best_inventory_path(
                access,
                object.cast::<APawn>(),
                initial,
                predict,
                weight_out,
            )
        });
        call.set_float(CallValue::Argument(0), 0, weight_out.read_unaligned())?;
        call.set_object(CallValue::Return, 0, value?.cast())
    }
}
/// NavigationPoint.describeSpec(int iSpec, out Actor Start, out Actor End, out int ReachFlags, out int Distance).
///
/// The original evaluated every out lvalue before the call and stored all four values only after the
/// path owner returned; a failed lookup stores none. The call owner copies the argument slots back after
/// the handler, so on failure the slots still hold their copy-in values and the copyback is a no-op.
///
/// # Safety
/// `object` must be a live canonical navigation point owned by `access`.
unsafe fn describe_spec(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let index = call.int(CallValue::Argument(0), 0)?;
        let values =
            crate::pawn_native_ai_owner::describe_spec(access, (*object.cast::<AActor>()).x_level, index)?;
        call.set_object(CallValue::Argument(1), 0, values.0.cast())?;
        call.set_object(CallValue::Argument(2), 0, values.1.cast())?;
        call.set_int(CallValue::Argument(3), 0, values.2)?;
        call.set_int(CallValue::Argument(4), 0, values.3)
    }
}
unsafe fn player_can_see_me(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let value = crate::pawn_native_ai_owner::player_can_see_me(access, object.cast())?;
        call.set_boolean(CallValue::Return, 0, value)
    }
}
