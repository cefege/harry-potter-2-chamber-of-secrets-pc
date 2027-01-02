//! Frame-free script bindings for source latent movement actions; their polls live in `latent_poll`.
use crate::pawn_native_move_owner as owner;
use hp2_abi::engine::generated::{self, UObject};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeResult},
    script_call::{CallValue, NativeCall},
};

/// The movement natives declared on `Engine.Pawn` plus `Engine.Actor.MakeNoise`.
///
/// An omitted optional `Speed` is the source constant 1.0, not receiver state, so no
/// `default_for` hook applies; the handlers resolve it from argument presence.
pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 7] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "MoveTo",
        native_index: Some(500),
        handler: move_to,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "MoveToward",
        native_index: Some(502),
        handler: move_toward,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "StrafeTo",
        native_index: Some(504),
        handler: strafe_to,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "StrafeFacing",
        native_index: Some(506),
        handler: strafe_facing,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "TurnTo",
        native_index: Some(508),
        handler: turn_to,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Pawn",
        function_name: "TurnToward",
        native_index: Some(510),
        handler: turn_toward,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "MakeNoise",
        native_index: Some(512),
        handler: make_noise,
        default_for: None,
    },
];

/// The optional `Speed` argument at `argument`, or the source default of 1.0 when omitted.
fn speed(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<f32> {
    if call.is_present(argument)? { call.float(CallValue::Argument(argument), 0) } else { Ok(1.0) }
}
unsafe fn move_to(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let dest = call.vector(CallValue::Argument(0), 0)?;
        owner::move_to(access, object.cast(), dest, speed(call, 1)?, generated::AI_PollMoveTo)
    }
}
unsafe fn move_toward(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let goal = call.object(CallValue::Argument(0), 0)?;
        owner::move_toward(access, object.cast(), goal.cast(), speed(call, 1)?, generated::AI_PollMoveToward)
    }
}
unsafe fn strafe_to(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let dest = call.vector(CallValue::Argument(0), 0)?;
        let focus = call.vector(CallValue::Argument(1), 0)?;
        owner::strafe_to(access, object.cast(), dest, focus, generated::AI_PollStrafeTo)
    }
}
unsafe fn strafe_facing(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let dest = call.vector(CallValue::Argument(0), 0)?;
        let goal = call.object(CallValue::Argument(1), 0)?;
        owner::strafe_facing(access, object.cast(), dest, goal.cast(), generated::AI_PollStrafeFacing)
    }
}
unsafe fn turn_to(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let focus = call.vector(CallValue::Argument(0), 0)?;
        owner::turn_to(access, object.cast(), focus, generated::AI_PollTurnTo)
    }
}
unsafe fn turn_toward(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let goal = call.object(CallValue::Argument(0), 0)?;
        owner::turn_toward(access, object.cast(), goal.cast(), generated::AI_PollTurnToward)
    }
}
unsafe fn make_noise(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let loudness = call.float(CallValue::Argument(0), 0)?;
        owner::make_noise(access, object.cast(), loudness)
    }
}
