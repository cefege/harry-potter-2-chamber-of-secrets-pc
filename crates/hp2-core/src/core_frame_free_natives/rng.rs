//! Script RNG natives: `Rand`, `FRand`, `VRand`, `RotRand` and `RandRange`.
//!
//! The draw order within each native is the original's. With `HP2_RNG_TRACE` enabled, each
//! native also opens its trace scope: an interpreted caller opens it before the arguments are
//! evaluated ([`begin_bytecode_scope`]); any other caller gets it from the handler.

use super::{ARG0, ARG1, RETURN};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult, VmObservation};
use crate::math::{self, FRotator};
use crate::script_call::NativeCall;
use hp2_abi::FVector;
use hp2_abi::engine::generated::UObject;
use std::ffi::CStr;

use super::vector::set_rotator;

/// A pushed RNG trace scope; ended on drop. Null when tracing is off.
pub(crate) struct TraceScope(*mut crate::ansi_trace::Context);

impl TraceScope {
    pub(crate) const fn none() -> Self {
        Self(std::ptr::null_mut())
    }
    pub(crate) fn is_open(&self) -> bool {
        !self.0.is_null()
    }
}

impl Drop for TraceScope {
    fn drop(&mut self) {
        // SAFETY: the handle is null or returned by the matching scope begin.
        unsafe { crate::ansi_trace::context_scope_end(self.0) };
    }
}

fn trace_path(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<Vec<u8>> {
    let mut text = crate::core_reflection::object_path_text_with(object, &|name| access.name_text(name))?;
    text.push(0);
    // SAFETY: the text is NUL-terminated and the returned ANSI ring slot is copied immediately.
    let ansi = unsafe { crate::ansi::to_ansi_string(text.as_ptr().cast()) };
    if ansi.is_null() {
        return Err(RuntimeError::new("Core RNG trace path conversion failed"));
    }
    // SAFETY: `to_ansi_string` returns a NUL-terminated static-ring string.
    Ok(unsafe { CStr::from_ptr(ansi.cast()) }.to_bytes().to_vec())
}

/// `(trace name, native slot)` of the RNG natives that open a trace scope, by native index.
fn traced_native(native_index: u16) -> Option<(&'static CStr, i32)> {
    Some(match native_index {
        167 => (c"Core.Object.Rand", 167),
        195 => (c"Core.Object.FRand", 195),
        252 => (c"Core.Object.VRand", 252),
        320 => (c"Core.Object.RotRand", 320),
        1033 => (c"Core.Object.RandRange", 1033),
        _ => return None,
    })
}

/// Pushes the scope: `function` is the caller's node and `offset` its code offset (`None`
/// when there is no caller node, reported as -1).
fn open_scope(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UObject,
    offset: Option<i32>,
    native: &'static CStr,
    slot: i32,
) -> RuntimeResult<TraceScope> {
    if !access.vm_trace_enabled() {
        return Ok(TraceScope::none());
    }
    let class = if object.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: a non-null receiver is a live canonical object.
        unsafe { (*object).class.cast::<UObject>() }
    };
    let actor_path = trace_path(access, object)?;
    let class_path = trace_path(access, class)?;
    let function_path = trace_path(access, function)?;
    let offset = if function.is_null() { -1 } else { offset.unwrap_or(-1) };
    Ok(TraceScope(crate::ansi_trace::with_process_state(|trace| {
        crate::ansi_trace::direct_native_scope_begin(
            trace,
            object.cast(),
            function.cast(),
            native,
            slot,
            offset,
            actor_path,
            class_path,
            function_path,
        )
    })))
}

/// Opens an interpreted caller's RNG trace scope before its arguments are evaluated, with the
/// code offset at the native's entry, so nested RNG natives and draws made while evaluating
/// arguments are attributed exactly as the frame adapter did. The bridge holds the scope for
/// the whole call and tells the call (`NativeCall::set_trace_scope_open`) not to open another.
///
/// # Safety
/// `parent` is the live calling frame.
#[cfg(any(test, feature = "script-reference"))]
pub(crate) unsafe fn begin_bytecode_scope(
    access: CoreAccess<'_>,
    spec: &crate::canonical_vm_native::FrameFreeNativeSpec,
    object: *mut UObject,
    parent: *mut hp2_abi::engine::generated::FFrame,
) -> RuntimeResult<TraceScope> {
    // SAFETY: the caller retains the live source frame for argument evaluation.
    #[cfg(any(test, feature = "script-reference"))]
    access.observe_vm(VmObservation::NativeScopeEnter {
        object,
        caller: unsafe { (*parent).node.cast() },
        native_index: spec.native_index,
    })?;
    let Some((native, slot)) =
        (spec.class_name == "Object").then_some(spec.native_index).flatten().and_then(traced_native)
    else {
        return Ok(TraceScope::none());
    };
    // SAFETY: the caller guarantees a live frame.
    let (function, code) = unsafe { ((*parent).node.cast::<UObject>(), (*parent).code) };
    let offset = if function.is_null() {
        None
    } else {
        // SAFETY: a non-null frame node is a UStruct.
        let script =
            unsafe { (*function.cast::<hp2_abi::engine::generated::UStruct>()).script.data.cast::<u8>() };
        Some(
            (code as usize)
                .checked_sub(script as usize)
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| RuntimeError::new("Invalid Core RNG trace callsite"))?,
        )
    };
    open_scope(access, object, function, offset, native, slot)
}

/// [`begin_bytecode_scope`] for a compiled caller, which has no frame: `offset` is the original
/// bytecode offset at the native's entry (the offset the interpreter's code pointer had).
pub(crate) fn begin_scope_at(
    access: CoreAccess<'_>,
    spec: &crate::canonical_vm_native::FrameFreeNativeSpec,
    object: *mut UObject,
    function: *mut UObject,
    offset: u32,
) -> RuntimeResult<TraceScope> {
    #[cfg(any(test, feature = "script-reference"))]
    access.observe_vm(VmObservation::NativeScopeEnter {
        object,
        caller: function,
        native_index: spec.native_index,
    })?;
    let Some((native, slot)) =
        (spec.class_name == "Object").then_some(spec.native_index).flatten().and_then(traced_native)
    else {
        return Ok(TraceScope::none());
    };
    let offset = i32::try_from(offset).map_err(|_| RuntimeError::new("Invalid Core RNG trace callsite"))?;
    open_scope(access, object, function, Some(offset), native, slot)
}

/// The handler's own scope for a caller that did not open one: a compiled caller or event
/// dispatch. It reports the caller identity the call carries.
fn trace_scope(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &NativeCall<'_>,
    native: &'static CStr,
    slot: i32,
) -> RuntimeResult<TraceScope> {
    if call.trace_scope_open() {
        return Ok(TraceScope::none());
    }
    let caller = call.caller();
    let function = caller.map_or(std::ptr::null_mut(), |caller| caller.node.cast::<UObject>());
    let offset = match caller {
        Some(caller) => Some(
            i32::try_from(caller.offset).map_err(|_| RuntimeError::new("Invalid Core RNG trace callsite"))?,
        ),
        None => None,
    };
    open_scope(access, object, function, offset, native, slot)
}

/// `Rand(Max)`: a draw only for a positive bound.
pub(super) unsafe fn rand(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let bound = call.int(ARG0, 0)?;
    let _scope = trace_scope(access, object, call, c"Core.Object.Rand", 167)?;
    if bound > 0 {
        let raw = access.vm_rand();
        let index = raw % bound;
        call.set_int(RETURN, 0, index)?;
        access.observe_vm(VmObservation::Rand { object, raw, bound, index })
    } else {
        call.set_int(RETURN, 0, 0)
    }
}

/// `FRand()`.
pub(super) unsafe fn frand(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let _scope = trace_scope(access, object, call, c"Core.Object.FRand", 195)?;
    call.set_float(RETURN, 0, access.vm_rand() as f32 / i32::MAX as f32)
}

/// `VRand()`: rejection sampling inside the unit ball, then normalization.
pub(super) unsafe fn vrand(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let _scope = trace_scope(access, object, call, c"Core.Object.VRand", 252)?;
    loop {
        let unit = |draw: i32| draw as f32 / i32::MAX as f32;
        let vector = FVector {
            x: unit(access.vm_rand()).mul_add(2.0, -1.0),
            y: unit(access.vm_rand()).mul_add(2.0, -1.0),
            z: unit(access.vm_rand()).mul_add(2.0, -1.0),
        };
        let square = math::dot3(vector, vector);
        if square > 1.0 {
            continue;
        }
        let scale = (1.0_f64 / (square as f64).sqrt()) as f32;
        return call.set_vector(RETURN, 0, math::scale(vector, scale));
    }
}

/// `RotRand(opt bRoll)`: yaw, pitch, then roll only when requested.
pub(super) unsafe fn rotrand(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let roll = call.boolean(ARG0, 0)?;
    let _scope = trace_scope(access, object, call, c"Core.Object.RotRand", 320)?;
    let yaw = access.vm_rand();
    let pitch = access.vm_rand();
    let roll = if roll { access.vm_rand() } else { 0 };
    let angle = |value: i32| value.wrapping_mul(2) % 65535;
    set_rotator(call, RETURN, FRotator { pitch: angle(pitch), yaw: angle(yaw), roll: angle(roll) })
}

/// `RandRange(Min, Max)`.
pub(super) unsafe fn rand_range(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let min = call.float(ARG0, 0)?;
    let max = call.float(ARG1, 0)?;
    let _scope = trace_scope(access, object, call, c"Core.Object.RandRange", 1033)?;
    let (raw, value) = crate::ansi_trace::with_process_state(|trace| {
        crate::ansi_trace::direct_rand_range_float_with_raw(trace, min, max)
    });
    call.set_float(RETURN, 0, value)?;
    access.observe_vm(VmObservation::RandRange { object, raw, min, max, value })
}
