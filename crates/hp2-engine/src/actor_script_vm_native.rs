//! Frame-free Actor latent starters and animation natives; the latent polls live in `latent_poll`.
use crate::{actor, actor_anim, actor_anim_owner as owner};
use hp2_abi::engine::generated::{self, FName, UClass, UObject};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use std::{ffi::c_void, mem::size_of};

/// Actor natives declared in `Engine.Actor`.
///
/// Every omitted optional here carries a source constant (rate 1.0, tween -1.0, min rate 0,
/// type 0, bone None, flags false), not receiver state, so no `default_for` hook applies; the
/// handlers resolve omission from argument presence.
pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 14] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "Sleep",
        native_index: Some(256),
        handler: sleep,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "FinishAnim",
        native_index: Some(261),
        handler: finish_anim,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "FinishInterpolation",
        native_index: Some(301),
        handler: finish_interpolation,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "CreateAnimChannel",
        native_index: Some(265),
        handler: create_channel,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "PlayAnim",
        native_index: Some(259),
        handler: play_anim,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "LoopAnim",
        native_index: Some(260),
        handler: loop_anim,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "TweenAnim",
        native_index: Some(294),
        handler: tween_anim,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "IsAnimating",
        native_index: Some(282),
        handler: is_animating,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "GetAnimGroup",
        native_index: Some(293),
        handler: get_anim_group,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "HasAnim",
        native_index: Some(263),
        handler: has_anim,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "BoneNumber",
        native_index: Some(268),
        handler: bone_number,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "BoneName",
        native_index: Some(269),
        handler: bone_name,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "BonePos",
        native_index: Some(257),
        handler: bone_pos,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Actor",
        function_name: "BoneRot",
        native_index: Some(328),
        handler: bone_rot,
        default_for: None,
    },
];
fn latent_status(status: i32) -> RuntimeResult<()> {
    if status == 0 { Ok(()) } else { Err(RuntimeError::new("Actor latent action has no state frame")) }
}
fn name_argument(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<FName> {
    Ok(FName { index: i32::from_ne_bytes(call.name(CallValue::Argument(argument), 0)?) })
}
/// An optional float argument, or its source constant when the caller omitted it.
fn optional_float(call: &NativeCall<'_>, argument: usize, default: f32) -> RuntimeResult<f32> {
    if call.is_present(argument)? { call.float(CallValue::Argument(argument), 0) } else { Ok(default) }
}
/// An optional name argument; omission is NAME_None.
fn optional_name(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<FName> {
    if call.is_present(argument)? { name_argument(call, argument) } else { Ok(FName { index: 0 }) }
}
/// An optional EAnimType argument; omission is type 0.
fn optional_kind(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<i32> {
    if call.is_present(argument)? {
        Ok(i32::from(call.byte(CallValue::Argument(argument), 0)?))
    } else {
        Ok(0)
    }
}
unsafe fn sleep(_: CoreAccess<'_>, object: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    unsafe {
        let seconds = call.float(CallValue::Argument(0), 0)?;
        latent_status(actor::exec_sleep(
            object.cast(),
            seconds,
            generated::EPOLL_Sleep,
            &owner::LATENT_SERVICES,
        ))
    }
}
unsafe fn finish_anim(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let bone = optional_name(call, 0)?;
        owner::finish_anim(access, object.cast(), bone, generated::EPOLL_FinishAnim)
    }
}
unsafe fn finish_interpolation(
    _: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        latent_status(actor::exec_finish_interpolation(
            object.cast(),
            generated::EPOLL_FinishInterpolation,
            &owner::LATENT_SERVICES,
        ))
    }
}
unsafe fn create_channel(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let class = call.object(CallValue::Argument(0), 0)?.cast::<UClass>();
        let kind = i32::from(call.byte(CallValue::Argument(1), 0)?);
        let bone = name_argument(call, 2)?;
        // Omitted optional booleans are false, which an unwritten parameter slot already holds.
        let transient = i32::from(call.boolean(CallValue::Argument(3), 0)?);
        let protected = i32::from(call.boolean(CallValue::Argument(4), 0)?);
        let channel = owner::create_channel(access, object.cast(), class, kind, bone, transient, protected)?;
        call.set_object(CallValue::Return, 0, channel.cast())
    }
}
unsafe fn play_anim(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    {
        let sequence = name_argument(call, 0)?;
        let rate = optional_float(call, 1, 1.0)?;
        let tween = optional_float(call, 2, -1.0)?;
        let kind = optional_kind(call, 3)?;
        let bone = optional_name(call, 4)?;
        owner::play(access, object.cast(), sequence, 0, rate, tween, 0., kind, bone).map(|_| ())
    }
}
unsafe fn loop_anim(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    {
        let sequence = name_argument(call, 0)?;
        let rate = optional_float(call, 1, 1.0)?;
        let tween = optional_float(call, 2, -1.0)?;
        let min_rate = optional_float(call, 3, 0.0)?;
        let kind = optional_kind(call, 4)?;
        let bone = optional_name(call, 5)?;
        owner::play(access, object.cast(), sequence, 1, rate, tween, min_rate, kind, bone).map(|_| ())
    }
}
unsafe fn tween_anim(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    {
        let sequence = name_argument(call, 0)?;
        let tween = call.float(CallValue::Argument(1), 0)?;
        owner::play(access, object.cast(), sequence, 0, 0., tween, 0., 0, FName { index: 0 }).map(|_| ())
    }
}
unsafe fn is_animating(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let bone = optional_name(call, 0)?;
        let animating = owner::is_animating(access, object.cast(), bone)?;
        call.set_boolean(CallValue::Return, 0, animating != 0)
    }
}
unsafe fn get_anim_group(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let name = name_argument(call, 0)?;
        let group = owner::get_anim_group(access, object.cast(), name, call)?;
        call.set_name(CallValue::Return, 0, group.index.to_ne_bytes())
    }
}
unsafe fn has_anim(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let name = name_argument(call, 0)?;
        match owner::has_anim(access, object.cast(), name, call)? {
            Some(found) => call.set_boolean(CallValue::Return, 0, found),
            None => Ok(()),
        }
    }
}
unsafe fn bone_number(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let name = name_argument(call, 0)?;
        let number = owner::bone_number(access, object.cast(), name)?;
        call.set_int(CallValue::Return, 0, number)
    }
}
unsafe fn bone_name(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let number = call.int(CallValue::Argument(0), 0)?;
        let name = owner::bone_name(access, object.cast(), number)?;
        call.set_name(CallValue::Return, 0, name.index.to_ne_bytes())
    }
}
unsafe fn bone_pos(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { bone_transform(access, object, call, actor_anim::BONE_TRANSFORM_POSITION, "Core.Object.Vector") }
}
unsafe fn bone_rot(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        bone_transform(access, object, call, actor_anim::BONE_TRANSFORM_ROTATION, "Core.Object.Rotator")
    }
}
/// Writes the bone's position or rotation straight into the return struct.
///
/// The kernel stores the actor's own location or rotation before it asks the skeletal services, so
/// a failing service leaves that fallback in the result exactly as the frame adapter did; the
/// struct has no managed fields, so it is initialized once the kernel returns either way.
unsafe fn bone_transform(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
    kind: i32,
    identity: &str,
) -> RuntimeResult<()> {
    unsafe {
        let name = name_argument(call, 0)?;
        let slot = call.value_address(CallValue::Return, 0)?;
        if slot.field.kind != "Core.StructProperty"
            || slot.extent != size_of::<[i32; 3]>()
            || !slot.field.type_identity.is_some_and(|actual| actual.eq_ignore_ascii_case(identity))
        {
            return Err(RuntimeError::new("native call value is not the bone transform struct"));
        }
        let outcome = owner::bone_transform(access, object.cast(), name, kind, slot.address.cast::<c_void>());
        call.mark_return_initialized();
        outcome
    }
}
