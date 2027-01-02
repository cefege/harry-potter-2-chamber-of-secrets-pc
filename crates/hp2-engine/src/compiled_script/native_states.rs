//! Reviewed state roots from the frozen retail HGame export table.
//! State-local event functions retain their independent pending/native bindings.

use hp2_abi::engine::generated::{AActor, EPOLL_Sleep, UObject};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_core::script_state_runtime::{NativeStateContinuation, StateContext, StateStep};

pub const IDLE_BEGIN: NativeStateContinuation = NativeStateContinuation {
    name: "HGame.Basilisk.stateIdle.begin",
    legacy_offset: 0,
    body: basilisk_idle_begin,
};
pub const IDLE_AFTER_SLEEP: NativeStateContinuation = NativeStateContinuation {
    name: "HGame.Basilisk.stateIdle.after_sleep",
    legacy_offset: 8,
    body: state_stop,
};
pub const THROWN_BEGIN: NativeStateContinuation = NativeStateContinuation {
    name: "HGame.HPawn.stateBeingThrown.begin",
    legacy_offset: 0,
    body: thrown_begin,
};
pub const THROWN_AFTER_SLEEP: NativeStateContinuation = NativeStateContinuation {
    name: "HGame.HPawn.stateBeingThrown.after_sleep",
    legacy_offset: 8,
    body: thrown_after_sleep,
};
pub const THROWN_STOP: NativeStateContinuation = NativeStateContinuation {
    name: "HGame.HPawn.stateBeingThrown.stop",
    legacy_offset: 14,
    body: state_stop,
};

unsafe fn sleep(object: *mut UObject, seconds: f32) -> RuntimeResult<StateStep> {
    let status = unsafe {
        crate::actor::exec_sleep(
            object.cast::<AActor>(),
            seconds,
            EPOLL_Sleep,
            &crate::actor_anim_owner::LATENT_SERVICES,
        )
    };
    if status == 0 {
        Ok(StateStep::Suspended)
    } else {
        Err(RuntimeError::new("Actor latent action has no state frame"))
    }
}

/// HGame export 13070: Sleep(2.0), original return marker 8, then Stop.
///
/// # Safety
/// `object` must be a live `AActor` (a `Basilisk`) whose state frame is `context`.
pub unsafe fn basilisk_idle_begin(
    _: CoreAccess<'_>,
    object: *mut UObject,
    context: &StateContext,
) -> RuntimeResult<StateStep> {
    context.publish_next(&IDLE_AFTER_SLEEP)?;
    unsafe { sleep(object, 2.0) }
}

/// HGame export 5121: Sleep(5.0), original return marker 8.
///
/// # Safety
/// `object` must be a live `AActor` (an `HPawn`) whose state frame is `context`.
pub unsafe fn thrown_begin(
    _: CoreAccess<'_>,
    object: *mut UObject,
    context: &StateContext,
) -> RuntimeResult<StateStep> {
    context.publish_next(&THROWN_AFTER_SLEEP)?;
    unsafe { sleep(object, 5.0) }
}

/// The original GotoLabel consumes its NameConst before reentry (marker 14).
///
/// # Safety
/// `object` must be a live `HPawn` in `access`'s owner whose state frame is `context`.
pub unsafe fn thrown_after_sleep(
    access: CoreAccess<'_>,
    object: *mut UObject,
    context: &StateContext,
) -> RuntimeResult<StateStep> {
    context.publish_next(&THROWN_STOP)?;
    let begin = access.intern_str("Begin", FindName::Find)?;
    unsafe {
        context.goto_label(access, object, begin)?;
    }
    Ok(StateStep::Continue)
}

/// Stops the state code.
///
/// # Safety
/// No precondition: nothing is dereferenced. The function is `unsafe` only to match the
/// `NativeStateContinuation::body` signature.
pub unsafe fn state_stop(_: CoreAccess<'_>, _: *mut UObject, _: &StateContext) -> RuntimeResult<StateStep> {
    Ok(StateStep::Stopped)
}
