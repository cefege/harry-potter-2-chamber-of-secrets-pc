//! External native binding, commandlet main, frame logging, native iterators,
//! runaway checks, script redirects and script scope runs.

use super::*;

pub(super) fn external_binding(
    access: CoreAccess<'_>,
    native_index: u16,
    name: &str,
    owner: *mut c_void,
) -> RuntimeResult<Option<CanonicalNativeBinding>> {
    let index = (native_index != 0).then_some(native_index);
    if owner.is_null() {
        return Ok(None);
    }
    let mut binding = None;
    let mut nearest = usize::MAX;
    // Frame-free entries are scanned first, so an equally near frame entry never outranks them.
    let frame_free = access.frame_free_catalogs();
    let candidates = frame_free
        .iter()
        .flat_map(|catalog| catalog.iter())
        .filter(|spec| spec.native_index == index && spec.function_name.eq_ignore_ascii_case(name))
        .map(|spec| (spec.class_name, CanonicalNativeBinding::FrameFree(spec)))
        .chain(
            access
                .vm_natives()
                .unwrap_or(&[])
                .iter()
                .filter(|spec| spec.native_index == index && spec.function_name.eq_ignore_ascii_case(name))
                .map(|spec| (spec.class_name, CanonicalNativeBinding::External(spec))),
        );
    for (class_name, candidate) in candidates {
        let base = access.native_class(class_name)?;
        let mut class = owner;
        let mut distance = 0;
        while !class.is_null() && distance < nearest {
            if class == base.cast() {
                // The UFunction owner is its declaring class. A derived native
                // override must win over a catalog entry for its ancestor.
                binding = Some(candidate);
                nearest = distance;
                break;
            }
            class = unsafe { (*class.cast::<UField>()).super_field };
            distance += 1;
        }
        if nearest == 0 {
            break;
        }
    }
    Ok(binding)
}

pub(super) fn to_string(units: &[u32]) -> String {
    units.iter().take_while(|&&unit| unit != 0).filter_map(|&unit| char::from_u32(unit)).collect()
}

#[repr(C)]
struct CommandletMainParams {
    in_parms: TArrayRaw,
    return_value: i32,
}

/// Transfers the private owning argument into event parameters and back, including
/// mutations committed before failure. No canonical record borrow spans execution.
pub(crate) unsafe fn commandlet_main_owned(
    access: CoreAccess<'_>,
    object: *mut UObject,
    value: &mut TArrayRaw,
) -> RuntimeResult<i32> {
    let class = unsafe { (*object).class.cast() };
    let main = access.intern_str("Main", crate::name_owner::FindName::Find)?;
    let function_class = access.native_class("Function")?;
    let function = unsafe { access.find_field(class, main, function_class) }.cast::<UFunction>();
    if function.is_null() {
        return Err(RuntimeError::new("Commandlet has no Main event"));
    }
    if usize::from(unsafe { (*function).parms_size }) > std::mem::size_of::<CommandletMainParams>()
        || usize::from(unsafe { (*function).return_value_offset })
            != std::mem::offset_of!(CommandletMainParams, return_value)
    {
        return Err(RuntimeError::new("Invalid Commandlet.Main parameter layout"));
    }
    let mut parameters = CommandletMainParams {
        in_parms: std::mem::replace(value, TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 }),
        return_value: 0,
    };
    let outcome = unsafe {
        access.execute_vm_event(object, function, (&raw mut parameters).cast(), std::ptr::null_mut())
    };
    *value = parameters.in_parms;
    outcome.map(|()| parameters.return_value)
}

pub(crate) fn log_frame(
    access: CoreAccess<'_>,
    frame: *mut hp2_abi::engine::generated::FFrame,
    event: &str,
    text: &[u32],
) -> RuntimeResult<()> {
    // FOutputDevice::Logf formats into 4096 TCHARs; overflow clears the payload.
    log_frame_message(access, frame, event, if text.len() < 4096 { text } else { &[] })
}

/// FOutputDevice::Log skips the intermediate printf buffer used by Logf.
pub(crate) fn log_frame_message(
    access: CoreAccess<'_>,
    frame: *mut hp2_abi::engine::generated::FFrame,
    event: &str,
    text: &[u32],
) -> RuntimeResult<()> {
    access.publish_interpreted_state_cursor(frame);
    crate::script_diagnostics::log_with_context(access, event, text, || unsafe {
        let node = (*frame).node.cast::<hp2_abi::engine::generated::UStruct>();
        let offset = ((*frame).code as usize).wrapping_sub((*node).script.data as usize) as u32;
        ((*frame).object.cast(), node, offset)
    })
}

#[cfg(any(test, feature = "script-reference"))]
pub(crate) unsafe fn run_native_iterator(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    get_next: impl FnMut() -> RuntimeResult<bool>,
) -> RuntimeResult<()> {
    if frame.is_null() {
        return Err(RuntimeError::new("Null Core native iterator frame"));
    }
    let host = VmHostState {
        access,
        own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
        shared_lvalues: ptr::null(),
        assignment_sink: std::cell::UnsafeCell::new([0; 16]),
    };
    let executor = VmExecutor::new(&host);
    // Match the parser itself, not its receiver: a callee's iterator must finish
    // even when a callback replaces the outer state.
    let statement = unsafe {
        InterpretedStateStatement::find(access.script_runtime().interpreted_statement.get(), frame)
    };
    unsafe {
        crate::vm_iterator::run(
            frame,
            |offset| {
                let node = (*frame).node.cast::<hp2_abi::engine::generated::UStruct>();
                if node.is_null() {
                    return Err(RuntimeError::new("Core iterator frame has no script node"));
                }
                let script = ptr::addr_of!((*node).script).read_unaligned();
                if script.data.is_null() || offset < 0 || offset > script.num {
                    return Err(RuntimeError::new("Core iterator end is outside its script"));
                }
                Ok(script.data.cast::<u8>().add(offset as usize))
            },
            |result| {
                InterpretedStateStatement::with_discarded_result(statement, result, || {
                    executor.step_argument(frame, result)
                })
            },
            || access.publish_interpreted_state_cursor(frame),
            get_next,
            || !statement.is_null() && !(*statement).is_current(),
        )
    }
}

pub(crate) fn check_runaway(
    access: CoreAccess<'_>,
    _object: *mut c_void,
    _function: *mut UFunction,
    _frame: *mut hp2_abi::engine::generated::FFrame,
    _steps: u64,
) -> RuntimeResult<()> {
    if !access.vm_runaway_step() {
        return Ok(());
    }
    const NO_RUNAWAY: [crate::ansi::Tchar; 10] = [
        b'n' as _, b'o' as _, b'r' as _, b'u' as _, b'n' as _, b'a' as _, b'w' as _, b'a' as _, b'y' as _, 0,
    ];
    // SAFETY: CoreOptions retains NUL-terminated UTF-32 units, whose layout
    // matches TCHAR's signed 32-bit units; the ASCII parameter is terminated.
    let suppressed =
        unsafe { crate::search::parse_param(access.command_line().as_ptr().cast(), NO_RUNAWAY.as_ptr()) };
    if !suppressed {
        let category = access.intern_str("Critical", crate::name_owner::FindName::Add)?;
        let message =
            format!("Runaway loop detected (over {} iterations)", crate::vm_guard::HP2_VM_RUNAWAY_LIMIT,)
                .chars()
                .map(u32::from)
                .collect::<Vec<_>>();
        access.emit_log(category, &message)?;
    }
    access.vm_reset_runaway();
    Ok(())
}

pub(crate) unsafe fn redirect_script_function(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
) -> RuntimeResult<*mut UFunction> {
    unsafe {
        access.verify_script_node_profile(function.cast())?;
    }
    let redirect = SCRIPT_REDIRECT.with(Cell::get);
    let Some(r) = redirect.filter(|r| r.object == object && r.from == function) else {
        return Ok(function);
    };
    if access.object_at(r.object_index) != r.object.cast()
        || access.object_at(r.from_index) != r.from.cast()
        || access.object_at(r.to_index) != r.to.cast()
    {
        return Err(RuntimeError::new("Stale script redirect"));
    }
    unsafe {
        access.verify_script_node_profile(r.to.cast())?;
    }
    Ok(r.to)
}

pub(super) fn run_script_scope(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    execute: impl FnOnce() -> RuntimeResult<()>,
) -> RuntimeResult<bool> {
    if script_pre_observers(access, object, function, params, size)? == ScriptPreCallDecision::Consume {
        return Ok(false);
    }
    let scopes = script_scope_enter(access, object, function, params, size)?;
    let result = execute();
    let exit = script_scope_exit(access, &scopes, object, function, params, size, result.is_ok());
    let resolved = scopes.iter().any(|scope| matches!(scope.selection, ScriptScopeSelection::Resolved(_)));
    match (result, exit) {
        (Err(error), Err(exit)) if resolved => {
            Err(error.with_context(&format!("scope exit also failed: {exit}")))
        }
        (Err(error), _) => Err(error),
        (_, Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(true),
    }
}

pub(crate) fn run_compiled_script_scope(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    execute: impl FnOnce() -> RuntimeResult<()>,
) -> RuntimeResult<bool> {
    run_script_scope(access, object, function, params, size, || {
        #[cfg(any(test, feature = "script-reference"))]
        if script_body_binding(access, function)?.is_some() {
            return Err(RuntimeError::new("Compiled function retains a frame-dependent body replacement"));
        }
        execute()
    })
}

pub(crate) fn complete_script_hooks(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    origin: crate::script_call::CallOrigin,
) -> RuntimeResult<()> {
    if origin == crate::script_call::CallOrigin::Script {
        script_post_call_hook(access, object, function, params, size)?;
    }
    script_observers(access, object, function, params, size)
}
