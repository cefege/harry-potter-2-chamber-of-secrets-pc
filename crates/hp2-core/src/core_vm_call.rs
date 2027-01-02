//! Function calls: missing-native diagnostics, frame calls, marshalled calls and
//! string evaluation.

use super::*;

/// Builds the VM's absent native-binding diagnostic before argument evaluation.
///
/// # Safety
/// `function` and its outer belong to the live owner.
pub(crate) unsafe fn missing_native_function_error(
    access: CoreAccess<'_>,
    function: *mut UFunction,
) -> RuntimeError {
    let function_name = self_name_text(
        access,
        i32::from_ne_bytes(unsafe { (*function.cast::<hp2_abi::engine::generated::UObject>()).name }),
    );
    let owner = unsafe { (*function.cast::<hp2_abi::engine::generated::UObject>()).outer };
    let owner_name = if owner.is_null() {
        String::new()
    } else {
        self_name_text(
            access,
            i32::from_ne_bytes(unsafe { (*owner.cast::<hp2_abi::engine::generated::UObject>()).name }),
        )
    };
    RuntimeError::new(&format!("Core native function has no Rust binding: {owner_name}.{function_name}"))
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn call_function<H: VmHost>(
    access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    vm: &VmExecutor<'_, H>,
    object: *mut c_void,
    function: *mut UFunction,
    parent: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
    evaluate: &impl Fn(
        &VmExecutor<'_, H>,
        *mut UFunction,
        *mut FFrame,
        *mut hp2_abi::engine::generated::UProperty,
        *mut c_void,
    ) -> RuntimeResult<()>,
) -> RuntimeResult<()> {
    access.require_script_execution()?;
    unsafe {
        redirect_script_function(access, object.cast(), function)?;
    }
    use crate::object_owner::OwnedFunctionRecord;
    let flags = unsafe { (*function).function_flags };
    if flags & crate::vm_dispatch::FUNC_NATIVE != 0 {
        let native = unsafe { OwnedFunctionRecord::binding(function.cast())? }
            .ok_or_else(|| unsafe { missing_native_function_error(access, function) })?;
        let opcode = u32::from(unsafe { (*function).i_native });
        if let CanonicalNativeBinding::FrameFree(spec) = native {
            // The bridge marshals bytecode arguments; the wrapper matches `execute_native`.
            return call_marshalled(
                access,
                lvalues,
                vm,
                object,
                function,
                parent,
                result,
                evaluate,
                Some(spec),
            )
            .map_err(|error| error.with_context(&crate::vm_owner::native_error_context(native, opcode)));
        }
        return unsafe { vm.execute_native(native, opcode, object, parent, result) }.map(|_| ());
    }
    call_marshalled(access, lvalues, vm, object, function, parent, result, evaluate, None)
}

#[cfg(any(test, feature = "script-reference"))]
fn with_discarded_return<R>(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    function: *mut UFunction,
    result: *mut c_void,
    run: impl FnOnce(*mut c_void) -> RuntimeResult<R>,
) -> RuntimeResult<R> {
    if !access.is_discarded_state_result(frame, result) {
        return run(result);
    }
    match unsafe { crate::script_runtime::return_property(function) } {
        Some(property) => unsafe { crate::script_discard::with_property(access, property, false, run) },
        None => run(ptr::null_mut()),
    }
}

/// Marshals bytecode arguments into the callee's reflected parameter storage and runs it.
///
/// A frame-free `native` receives a `NativeCall` instead of an event: out lvalues are
/// committed by `run_frame_free_native` after the handler, success or failure.
#[cfg(any(test, feature = "script-reference"))]
pub(super) fn call_marshalled<H: VmHost>(
    access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    vm: &VmExecutor<'_, H>,
    object: *mut c_void,
    function: *mut UFunction,
    parent: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
    evaluate: &impl Fn(
        &VmExecutor<'_, H>,
        *mut UFunction,
        *mut FFrame,
        *mut hp2_abi::engine::generated::UProperty,
        *mut c_void,
    ) -> RuntimeResult<()>,
    native: Option<&'static FrameFreeNativeSpec>,
) -> RuntimeResult<()> {
    vm.host().publish_frame_cursor(parent);
    // An RNG native's trace scope opens before its arguments, at the bytecode entry offset.
    let rng_scope = match native {
        Some(spec) => unsafe {
            crate::core_frame_free_natives::begin_bytecode_scope(access, spec, object.cast(), parent)?
        },
        None => crate::core_frame_free_natives::TraceScope::none(),
    };
    let structure = function.cast::<hp2_abi::engine::generated::UStruct>();
    let size = unsafe { (*function).parms_size as usize };
    let raw_size = unsafe { (*structure).properties_size };
    let raw_align = unsafe { (*structure).properties_align };
    let storage_size =
        usize::try_from(raw_size).map_err(|_| RuntimeError::new("Invalid function locals size"))?;
    let storage_align = usize::try_from(raw_align).ok().filter(|value| value.is_power_of_two()).unwrap_or(1);
    if size > storage_size {
        return Err(RuntimeError::new("Function parameters exceed locals storage"));
    }
    let layout = std::alloc::Layout::from_size_align(storage_size.max(1), storage_align)
        .map_err(|_| RuntimeError::new("Invalid function parameter layout"))?;
    let params = std::ptr::NonNull::new(unsafe { std::alloc::alloc(layout) })
        .ok_or_else(|| RuntimeError::new("Unable to allocate function parameters"))?;
    if let Err(error) = construct_function_values(access, function, params.as_ptr()) {
        unsafe {
            std::alloc::dealloc(params.as_ptr(), layout);
        }
        return Err(error.with_context("constructing call parameters"));
    }

    let mut outputs = Vec::new();
    // Arguments the native writes through the caller's variable without declaring `out`.
    let reference_mask = native.map_or(0, |spec| access.frame_free_reference_mask(spec));
    let mut field = unsafe { (*structure).children.cast::<UField>() };
    let mut presence = [std::mem::MaybeUninit::<bool>::uninit(); u8::MAX as usize];
    let mut presence_count = 0;
    // Argument expressions may collect or reenter before the callee owns them.
    // Keep this root until prefix copyback and parameter destruction finish.
    let root_result = if access.is_discarded_state_result(parent, result) { ptr::null_mut() } else { result };
    let outcome = unsafe {
        access.with_script_argument_roots(object.cast(), function, params.as_ptr(), root_result, || {
            let outcome: RuntimeResult<()> = (|| {
                while !field.is_null() {
                    let property = field.cast::<hp2_abi::engine::generated::UProperty>();
                    let property_flags = { (*property).property_flags };
                    if property_flags & 0x80 != 0 && property_flags & 0x400 == 0 {
                        // The VM caller contract guarantees a readable argument opcode.
                        // Do not consume it: omission must survive ordinary evaluation.
                        let opcode = { (*parent).code.read() };
                        let present = opcode != hp2_abi::engine::generated::EX_Nothing as u8
                            && opcode != hp2_abi::engine::generated::EX_EndFunctionParms as u8;
                        presence
                            .get_mut(presence_count)
                            .ok_or_else(|| RuntimeError::new("Function has too many arguments"))?
                            .write(present);
                        presence_count += 1;
                        let offset = usize::try_from((*property).offset)
                            .map_err(|_| RuntimeError::new("Invalid function parameter offset"))?;
                        let destination = { params.as_ptr().add(offset) };
                        if property_flags & 0x100 != 0
                            || (presence_count - 1 < 64 && reference_mask & (1 << (presence_count - 1)) != 0)
                        {
                            let lvalue = vm.host().reference_argument(
                                vm,
                                parent,
                                destination.cast(),
                                (*property).element_size as usize,
                            )?;
                            if lvalue.is_null() {
                                return Err(RuntimeError::new("Function out parameter is not an lvalue"));
                            }
                            // Capture before another argument can reenter and replace the
                            // reflected lvalue slots. Packed caller and callee masks differ.
                            let bool_mask = if access.record_kind(property.cast())?
                                == crate::core_class_specs::NativeRecordKind::BoolProperty
                            {
                                let source = lvalues.property_slot().read();
                                if source.is_null()
                                    || crate::vm_variable::is_note(source)
                                    || access.record_kind(source.cast())?
                                        != crate::core_class_specs::NativeRecordKind::BoolProperty
                                {
                                    return Err(RuntimeError::new(
                                        "Boolean out parameter is not a boolean lvalue",
                                    ));
                                }
                                (*source.cast::<hp2_abi::engine::generated::UBoolProperty>()).bit_mask
                            } else {
                                0
                            };
                            if property_flags & 0x2000 == 0 {
                                if bool_mask != 0 {
                                    let target_mask = (*property
                                        .cast::<hp2_abi::engine::generated::UBoolProperty>())
                                    .bit_mask;
                                    let value = lvalue.cast::<u32>().read_unaligned() & bool_mask != 0;
                                    let word = destination.cast::<u32>().read_unaligned();
                                    destination.cast::<u32>().write_unaligned(
                                        (word & !target_mask) | if value { target_mask } else { 0 },
                                    );
                                } else {
                                    {
                                        access.property_value(
                                            crate::property_value::Hp2ValueOperation::ValueCopyComplete,
                                            property,
                                            destination.cast(),
                                            lvalue.cast(),
                                            0,
                                            None,
                                        )?;
                                    }
                                }
                            }
                            outputs.push((property, lvalue, destination, bool_mask, presence_count - 1));
                        } else {
                            let extent = usize::try_from((*property).element_size)
                                .ok()
                                .and_then(|element| {
                                    usize::try_from((*property).array_dim)
                                        .ok()
                                        .and_then(|count| element.checked_mul(count))
                                })
                                .unwrap_or(0);
                            access.with_initialized_lvalue(destination.cast(), extent, || {
                                evaluate(vm, function, parent, property, destination.cast())
                            })?;
                            // An omitted optional resolves its receiver default now: after earlier
                            // arguments ran and before later ones can mutate the receiver.
                            if !present && let Some(hook) = native.and_then(|spec| spec.default_for) {
                                {
                                    hook(access, object.cast(), presence_count - 1, destination)?;
                                }
                            }
                        }
                    }
                    field = (*field).next.cast();
                }
                {
                    vm.finish_arguments(parent)?;
                }
                with_discarded_return(access, parent, function, result, |result| {
                    // Exactly the initialized entries are exposed as bool values.
                    let presence =
                        { std::slice::from_raw_parts(presence.as_ptr().cast::<bool>(), presence_count) };
                    if let Some(spec) = native {
                        let (signature, shape) = access.native_signature(function)?;
                        let result_storage = match shape.return_field {
                            Some(field) if !result.is_null() => Some(crate::script_call::CallStorage {
                                address: result.cast(),
                                len: field.element_size * field.array_dim,
                            }),
                            _ => None,
                        };
                        // Owns the bytecode foreach loop; independent of the call's storage.
                        let host = |next: &mut dyn FnMut() -> RuntimeResult<bool>| {
                            run_native_iterator(access, parent, next)
                        };
                        // An absent out argument has no lvalue to commit.
                        let destinations = outputs
                            .iter()
                            .filter(|(_, _, _, _, ordinal)| presence[*ordinal])
                            .map(|&(property, lvalue, _, bool_mask, ordinal)| {
                                let size =
                                    { (*property).element_size as usize * (*property).array_dim as usize };
                                crate::script_call::OutDestination {
                                    argument: ordinal,
                                    storage: crate::script_call::CallStorage {
                                        address: lvalue.cast(),
                                        len: size,
                                    },
                                    bit_mask: bool_mask,
                                }
                            })
                            .collect::<Vec<_>>();
                        let parameters =
                            crate::script_call::CallStorage { address: params.as_ptr(), len: size };
                        // SAFETY: the signature was reflected from this function; storage is pinned and
                        // rooted by the enclosing argument roots until copyback and teardown finish.
                        let mut call = {
                            crate::script_call::NativeCall::from_validated(
                                signature,
                                shape,
                                parameters,
                                result_storage,
                                presence,
                                &destinations,
                                result_storage.is_none()
                                    || access.script_result_initialized(
                                        result,
                                        result_storage.map_or(0, |slot| slot.len),
                                    ),
                                reference_mask,
                            )?
                        };
                        // The code pointer now sits after the consumed arguments, as `log_frame` observed it.
                        call.set_caller({
                            let node = (*parent).node.cast::<hp2_abi::engine::generated::UStruct>();
                            crate::script_call::NativeCaller {
                                object: (*parent).object.cast(),
                                node,
                                offset: ((*parent).code as usize).wrapping_sub((*node).script.data as usize)
                                    as u32,
                            }
                        });
                        if rng_scope.is_open() {
                            call.set_trace_scope_open();
                        }
                        call.set_iteration(&host);
                        return access.run_frame_free_native(object.cast(), function, spec, &mut call);
                    }
                    let call_result = {
                        vm.execute_event_with_presence(
                            object,
                            function,
                            parent,
                            params.as_ptr(),
                            result,
                            Some(presence),
                        )
                    };
                    call_result?;
                    for (property, destination, source, bool_mask, _) in outputs {
                        {
                            if bool_mask != 0 {
                                let source_mask =
                                    (*property.cast::<hp2_abi::engine::generated::UBoolProperty>()).bit_mask;
                                let value = source.cast::<u32>().read_unaligned() & source_mask != 0;
                                let word = destination.cast::<u32>().read_unaligned();
                                destination
                                    .cast::<u32>()
                                    .write_unaligned((word & !bool_mask) | if value { bool_mask } else { 0 });
                            } else {
                                access.property_value(
                                    crate::property_value::Hp2ValueOperation::ValueCopyComplete,
                                    property,
                                    destination.cast(),
                                    source.cast(),
                                    0,
                                    None,
                                )?;
                            }
                        }
                    }
                    Ok(())
                })
            })();

            let teardown = destroy_function_values(access, function, params.as_ptr(), true);
            match (outcome, teardown) {
                (Err(error), _) => Err(error),
                (Ok(()), Err(error)) => Err(error),
                (Ok(()), Ok(())) => Ok(()),
            }
        })
    };
    unsafe {
        std::alloc::dealloc(params.as_ptr(), layout);
    }
    outcome
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn evaluate_string<H: VmHost>(
    vm: &VmExecutor<'_, H>,
    frame: *mut hp2_abi::engine::generated::FFrame,
) -> RuntimeResult<Vec<u32>> {
    let mut value = hp2_abi::engine::generated::TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 };
    let evaluated = vm.host().string_argument(vm, frame, &mut value);
    if let Err(error) = evaluated {
        let cleanup = vm.host().release_string(&mut value);
        return match cleanup {
            Err(cleanup) => Err(error.with_context(&cleanup.to_string())),
            Ok(()) => Err(error),
        };
    }
    let units = unsafe {
        let n = (*std::ptr::addr_of!(value)).num.max(0) as usize;
        let data = (*std::ptr::addr_of!(value)).data.cast::<crate::ansi::Tchar>();
        if n == 0 || data.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(data, n)
                .iter()
                .copied()
                .take_while(|&unit| unit != 0)
                .map(|unit| unit as u32)
                .collect()
        }
    };
    vm.host().release_string(&mut value)?;
    Ok(units)
}
