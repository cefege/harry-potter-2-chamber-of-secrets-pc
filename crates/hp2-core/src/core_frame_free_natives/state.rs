//! State, probe and logging natives.

use super::{ARG0, ARG1, RETURN};
use crate::core_access::{CoreAccess, RuntimeResult};
use crate::core_vm_state::ProbeMode;
use crate::name_owner::FindName;
use crate::script_call::NativeCall;
use hp2_abi::engine::generated::UObject;

/// Resolves an omitted `GotoState(NewState)` to the current state at its omission point.
///
/// The original read the current state before evaluating any operand, so an omitted NewState
/// means "stay": the default is the state observed when the omission is resolved.
pub(super) unsafe fn goto_state_default(
    access: CoreAccess<'_>,
    object: *mut UObject,
    ordinal: usize,
    slot: *mut u8,
) -> RuntimeResult<()> {
    if ordinal == 0 {
        // SAFETY: the receiver is a live canonical object; the slot is a constructed Name.
        let current = unsafe { access.get_state_name(object)? };
        unsafe { slot.cast::<i32>().write_unaligned(current) };
    }
    Ok(())
}

/// `GotoState(opt Name NewState, opt Name Label)`.
pub(super) unsafe fn goto_state(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let state_name = i32::from_ne_bytes(call.name(ARG0, 0)?);
    let label_name = i32::from_ne_bytes(call.name(ARG1, 0)?);
    // An omitted NewState keeps the state observed when it was defaulted; a supplied one is
    // compared against the state after its operand ran.
    let current = if call.is_present(0)? {
        // SAFETY: the receiver is a live canonical object.
        unsafe { access.get_state_name(object)? }
    } else {
        state_name
    };
    if crate::debug_trace::enabled() {
        crate::debug_trace::goto_state(access, object.cast(), current, state_name, label_name);
    }
    // SAFETY: as above; no canonical borrow spans the transition callbacks.
    unsafe { access.goto_state_and_label(object, state_name, label_name, current) }
}

/// `Enable`/`Disable(ProbeFunc)`.
pub(super) unsafe fn probe<const ENABLE: bool>(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let name = i32::from_ne_bytes(call.name(ARG0, 0)?);
    access.set_probe(object, name, if ENABLE { ProbeMode::Enable } else { ProbeMode::Disable })
}

/// `IsInState(TestState)`.
pub(super) unsafe fn is_in_state(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let name = i32::from_ne_bytes(call.name(ARG0, 0)?);
    let value = access.is_in_state(object, name)?;
    call.set_boolean(RETURN, 0, value != 0)
}

/// `GetStateName()`.
pub(super) unsafe fn get_state_name(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // SAFETY: the receiver is a live canonical object; the name is from the Core name table.
    unsafe {
        let value = access.get_state_name(object)?;
        call.set_name(RETURN, 0, value.to_ne_bytes())
    }
}

/// `Log(S, opt Tag)`: an omitted tag logs under `ScriptLog`; a suppressed category is silent.
pub(super) unsafe fn log(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let text = call.string(ARG0, 0)?;
    let mut category = access.intern_str("ScriptLog", FindName::Find)?;
    if call.is_present(1)? {
        category = i32::from_ne_bytes(call.name(ARG1, 0)?);
    }
    if access.name_suppressed(category) { Ok(()) } else { access.emit_log(category, &text) }
}

/// `Warn(S)`: logged at the caller's script position.
pub(super) unsafe fn warn(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let text = call.string(ARG0, 0)?;
    access.log_native_call(call, "Log", &text)
}
