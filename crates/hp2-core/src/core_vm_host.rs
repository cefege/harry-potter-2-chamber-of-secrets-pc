//! `VmHost` for `VmHostState`: the Core services the bytecode executor calls.

use super::*;

#[cfg(any(test, feature = "script-reference"))]
impl VmHost for VmHostState<'_> {
    fn publish_frame_cursor(&self, frame: *mut FFrame) {
        self.access.publish_interpreted_state_cursor(frame);
    }

    fn with_native_result(
        &self,
        _: &VmExecutor<'_, Self>,
        native: CanonicalNativeBinding,
        _opcode: u32,
        _: *mut c_void,
        frame: *mut FFrame,
        result: *mut c_void,
        run: impl FnOnce(*mut c_void) -> RuntimeResult<crate::vm_owner::StepControl>,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        if !self.access.is_discarded_state_result(frame, result) {
            return run(result);
        }
        use crate::canonical_vm_native::VmNativeResult as R;
        use crate::core_native_catalog::CoreNative as N;
        let kind = match native {
            // These operations forward the marker to the actual property or
            // resolved callee, after their preceding operands have run.
            CanonicalNativeBinding::FrameFree(_) => return run(result),
            CanonicalNativeBinding::External(spec) => spec.result,
            CanonicalNativeBinding::Core(native) => match native {
                N::intUObjectexecLocalVariable
                | N::intUObjectexecInstanceVariable
                | N::intUObjectexecDefaultVariable
                | N::intUObjectexecNativeParm
                | N::intUObjectexecArrayElement
                | N::intUObjectexecDynArrayElement
                | N::intUObjectexecStructMember
                | N::intUObjectexecContext
                | N::intUObjectexecClassContext
                | N::intUObjectexecVirtualFunction
                | N::intUObjectexecFinalFunction
                | N::intUObjectexecGlobalFunction => return run(result),
                N::intUObjectexecStringConst
                | N::intUObjectexecUnicodeStringConst
                | N::intUObjectexecByteToString
                | N::intUObjectexecIntToString
                | N::intUObjectexecBoolToString
                | N::intUObjectexecFloatToString
                | N::intUObjectexecObjectToString
                | N::intUObjectexecNameToString
                | N::intUObjectexecVectorToString
                | N::intUObjectexecRotatorToString => R::String,
                N::intUObjectexecByteConst
                | N::intUObjectexecIntToByte
                | N::intUObjectexecBoolToByte
                | N::intUObjectexecFloatToByte
                | N::intUObjectexecStringToByte => R::Plain { size: 1, align: 1 },
                N::intUObjectexecObjectConst
                | N::intUObjectexecNoObject
                | N::intUObjectexecSelf
                | N::intUObjectexecDynamicCast
                | N::intUObjectexecMetaCast
                | N::intUObjectexecNew => R::Object,
                N::intUObjectexecRotationConst
                | N::intUObjectexecVectorConst
                | N::intUObjectexecVectorToRotator
                | N::intUObjectexecRotatorToVector
                | N::intUObjectexecStringToVector
                | N::intUObjectexecStringToRotator
                | N::intUObjectexecOrthoRotation => R::Plain { size: 12, align: 4 },
                N::intUObjectexecIntConst
                | N::intUObjectexecFloatConst
                | N::intUObjectexecNameConst
                | N::intUObjectexecIntZero
                | N::intUObjectexecIntOne
                | N::intUObjectexecTrue
                | N::intUObjectexecFalse
                | N::intUObjectexecIntConstByte
                | N::intUObjectexecDynArrayCount
                | N::intUObjectexecBoolVariable
                | N::intUObjectexecStructCmpEq
                | N::intUObjectexecStructCmpNe
                | N::intUObjectexecAndAnd_BoolBool
                | N::intUObjectexecOrOr_BoolBool
                | N::intUObjectexecByteToInt
                | N::intUObjectexecByteToBool
                | N::intUObjectexecByteToFloat
                | N::intUObjectexecIntToBool
                | N::intUObjectexecIntToFloat
                | N::intUObjectexecBoolToInt
                | N::intUObjectexecBoolToFloat
                | N::intUObjectexecFloatToInt
                | N::intUObjectexecFloatToBool
                | N::intUObjectexecObjectToBool
                | N::intUObjectexecNameToBool
                | N::intUObjectexecVectorToBool
                | N::intUObjectexecRotatorToBool
                | N::intUObjectexecStringToInt
                | N::intUObjectexecStringToBool
                | N::intUObjectexecStringToFloat
                | N::intUObjectexecStringToName => R::Plain { size: 4, align: 4 },
                // Remaining direct Core operations either do not write a result
                // or fail as unsupported before touching it.
                _ => R::Void,
            },
        };
        unsafe { crate::script_discard::with_native(self.access, kind, run) }
    }

    fn execute_compiled_call(
        &self,
        object: *mut c_void,
        function: *mut UFunction,
        parameters: *mut u8,
        result: *mut c_void,
        from_script: bool,
        presence: Option<&[bool]>,
    ) -> RuntimeResult<bool> {
        let Some(binding) = (unsafe { self.access.compiled_script_binding(function)? }) else {
            return Ok(false);
        };
        unsafe {
            self.access.execute_compiled_script(
                object.cast(),
                function,
                crate::script_call::CallStorage {
                    address: parameters,
                    len: usize::from((*function).parms_size),
                },
                result,
                if from_script {
                    crate::script_call::CallOrigin::Script
                } else {
                    crate::script_call::CallOrigin::ProcessEvent
                },
                binding,
                presence,
                !from_script
                    || self.access.script_result_initialized(
                        result,
                        binding
                            .call_shape
                            .return_field
                            .map_or(0, |field| field.element_size * field.array_dim),
                    ),
                // A script call continues this host's chain: the compiled callee reads and writes the
                // slots the interpreter's later `Accessed None` warnings read. An event starts afresh.
                if from_script { self.lvalues() } else { ptr::null() },
            )?;
        }
        Ok(true)
    }

    fn with_function_roots<R>(
        &self,
        object: *mut c_void,
        function: *mut UFunction,
        parameters: *mut u8,
        locals: *mut u8,
        size: usize,
        result: *mut c_void,
        execute: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        unsafe {
            self.access.with_vm_function_roots(
                object.cast(),
                function,
                parameters,
                locals,
                size,
                result,
                execute,
            )
        }
    }

    fn parameters_copied(
        &self,
        function: *mut UFunction,
        locals: *mut u8,
        parameters: *mut u8,
    ) -> RuntimeResult<()> {
        self.access.vm_parameters_copied(function, locals, parameters)
    }

    fn result_written(&self, result: *mut c_void) {
        self.access.publish_script_result(result);
    }
    fn with_constructed_result<R>(&self, result: *mut c_void, extent: usize, body: impl FnOnce() -> R) -> R {
        self.access.with_initialized_lvalue(result, extent, body)
    }
    fn object_at(&self, index: i32) -> RuntimeResult<*mut c_void> {
        let object = self.access.object_at(index);
        if object.is_null() && index != -1 {
            return Err(RuntimeError::new("Invalid Core VM object index").with_context(&index.to_string()));
        }
        Ok(object.cast())
    }

    fn native_binding(&self, function: *mut UFunction) -> RuntimeResult<CanonicalNativeBinding> {
        unsafe { OwnedFunctionRecord::binding(function.cast())? }
            .ok_or_else(|| RuntimeError::new("Core native function has no Rust binding"))
    }

    fn external_native(
        &self,
        opcode: u32,
    ) -> RuntimeResult<Option<&'static crate::canonical_vm_native::VmNativeSpec>> {
        let Ok(opcode) = u16::try_from(opcode) else {
            return Ok(None);
        };
        Ok(self.access.vm_natives().unwrap_or(&[]).iter().find(|spec| spec.native_index == Some(opcode)))
    }

    fn core_frame_free_native(&self, opcode: u32) -> Option<&'static FrameFreeNativeSpec> {
        self.access.core_frame_free_native_by_index(u16::try_from(opcode).ok()?)
    }

    fn external_native_binding(&self, opcode: u32) -> RuntimeResult<Option<CanonicalNativeBinding>> {
        let Ok(index) = u16::try_from(opcode) else {
            return Ok(None);
        };
        if let Some(spec) = self.access.frame_free_native_by_index(index) {
            return Ok(Some(CanonicalNativeBinding::FrameFree(spec)));
        }
        Ok(self.external_native(opcode)?.map(CanonicalNativeBinding::External))
    }

    unsafe fn execute_frame_free_native(
        &self,
        vm: &VmExecutor<'_, Self>,
        native: &'static FrameFreeNativeSpec,
        called: *mut UFunction,
        object: *mut c_void,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        if !called.is_null() {
            // Event dispatch of the native itself: the event frame's locals already hold the
            // copied-in parameters, there is no bytecode to read, and the called function is the
            // declaration (a name-bound spec has no numeric one). `execute_interpreted_event`
            // copies the parameter prefix back afterwards, even after an error.
            let (signature, shape) = self.access.native_signature(called)?;
            let parameters = crate::script_call::CallStorage {
                address: unsafe { (*frame).locals },
                len: usize::from(signature.parms_size),
            };
            let result_storage = match shape.return_field {
                Some(field) if !result.is_null() => Some(crate::script_call::CallStorage {
                    address: result.cast(),
                    len: field.element_size * field.array_dim,
                }),
                _ => None,
            };
            let presence = vec![true; shape.argument_count];
            // SAFETY: the locals were constructed from this function's reflected layout and stay
            // rooted by the enclosing event until copyback; presence length matches the shape.
            let mut call = unsafe {
                crate::script_call::NativeCall::from_validated(
                    signature,
                    shape,
                    parameters,
                    result_storage,
                    &presence,
                    &[],
                    result_storage.is_none()
                        || self
                            .access
                            .script_result_initialized(result, result_storage.map_or(0, |slot| slot.len)),
                    0,
                )?
            };
            // The event frame is the native's own frame, as `log_frame` observed it.
            call.set_caller(crate::script_call::NativeCaller {
                object: object.cast(),
                node: called.cast(),
                offset: 0,
            });
            return unsafe { self.access.run_frame_free_native(object.cast(), called, native, &mut call) };
        }
        let function = self.access.declared_native_function(native)?;
        call_marshalled(
            self.access,
            self.lvalues(),
            vm,
            object,
            function,
            frame,
            result,
            &|vm, _function, parent, _property, destination| unsafe { vm.step_argument(parent, destination) },
            Some(native),
        )
    }

    unsafe fn execute_external_native(
        &self,
        native: CanonicalVmNative,
        object: *mut c_void,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        unsafe { native(self.access, object.cast(), frame, result) }
    }

    fn name_text(&self, index: i32) -> RuntimeResult<Vec<u32>> {
        self.access.name_text(index)
    }
    fn find_name(&self, text: &[u32]) -> RuntimeResult<i32> {
        self.access.find_name(text)
    }
    fn none_name(&self) -> RuntimeResult<i32> {
        Ok(0)
    }

    fn log(&self, event: i32, text: &[u32]) -> RuntimeResult<()> {
        self.access.emit_log(event, text)
    }

    fn config_get(&self, section: &[u32], key: &[u32]) -> RuntimeResult<Option<Vec<u32>>> {
        self.access.config_get(section, key)
    }

    fn config_set(&self, section: &[u32], key: &[u32], value: &[u32]) -> RuntimeResult<()> {
        self.access.config_set(section, key, value)
    }

    fn archive_object_reference(&self, object: *mut c_void) -> RuntimeResult<*mut c_void> {
        Ok(object)
    }

    fn property_address(&self, object: *mut c_void, property: *mut c_void) -> RuntimeResult<*mut u8> {
        unsafe { self.access.property_address(object.cast(), property.cast()) }
    }

    fn reference_argument(
        &self,
        vm: &VmExecutor<'_, Self>,
        frame: *mut hp2_abi::engine::generated::FFrame,
        scratch: *mut c_void,
        size: usize,
    ) -> RuntimeResult<*mut c_void> {
        reference_argument(self.access, self.lvalues(), vm, frame, scratch, size)
    }

    fn assign_string_constant(
        &self,
        vm: &VmExecutor<'_, Self>,
        unicode: bool,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        assign_string_constant(self.access, vm, unicode, frame, result)
    }

    fn allocate_locals(&self, layout: std::alloc::Layout) -> RuntimeResult<std::ptr::NonNull<u8>> {
        let raw = unsafe { std::alloc::alloc(layout) };
        std::ptr::NonNull::new(raw).ok_or_else(|| RuntimeError::new("Unable to allocate Core VM locals"))
    }

    fn free_locals(&self, locals: std::ptr::NonNull<u8>, layout: std::alloc::Layout) {
        unsafe { std::alloc::dealloc(locals.as_ptr(), layout) }
    }

    fn construct_locals(&self, function: *mut UFunction, locals: *mut u8) -> RuntimeResult<()> {
        construct_function_values(self.access, function, locals)?;
        self.access.vm_locals_initialized(function, locals)
    }

    fn destroy_locals(&self, function: *mut UFunction, locals: *mut u8) -> RuntimeResult<()> {
        destroy_function_values(self.access, function, locals, false)
    }

    fn string_argument(
        &self,
        vm: &VmExecutor<'_, Self>,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut hp2_abi::engine::generated::TArrayRaw,
    ) -> RuntimeResult<()> {
        string_argument(self.access, vm, frame, result)
    }

    fn release_string(&self, value: *mut hp2_abi::engine::generated::TArrayRaw) -> RuntimeResult<()> {
        release_string(self.access, value)
    }

    fn execute_property(
        &self,
        vm: &VmExecutor<'_, Self>,
        operation: crate::vm_owner::VmPropertyOp,
        object: *mut c_void,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        execute_property(
            self.access,
            self.lvalues(),
            &self.assignment_sink,
            vm,
            operation,
            object,
            frame,
            result,
        )
    }

    fn execute_call(
        &self,
        vm: &VmExecutor<'_, Self>,
        operation: crate::vm_owner::VmCallOp,
        object: *mut c_void,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        execute_call(self.access, self.lvalues(), vm, operation, object, frame, result)
    }

    fn execute_system(
        &self,
        vm: &VmExecutor<'_, Self>,
        operation: crate::vm_owner::VmSystemOp,
        native_slot: u32,
        object: *mut c_void,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        execute_system(self.access, vm, operation, native_slot, object, frame, result)
    }

    fn execute_string(
        &self,
        vm: &VmExecutor<'_, Self>,
        operation: crate::vm_owner::VmStringOp,
        opcode: u32,
        object: *mut c_void,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        execute_string(self.access, vm, operation, opcode, object, frame, result)
    }

    fn execute_flow(
        &self,
        vm: &VmExecutor<'_, Self>,
        operation: crate::vm_owner::VmFlowOp,
        object: *mut c_void,
        frame: *mut hp2_abi::engine::generated::FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        execute_flow(self.access, vm, operation, object, frame, result)
    }

    fn redirect_function(
        &self,
        object: *mut c_void,
        function: *mut UFunction,
    ) -> RuntimeResult<*mut UFunction> {
        unsafe { redirect_script_function(self.access, object.cast(), function) }
    }

    fn event_boundary(
        &self,
        phase: crate::vm_owner::EventBoundary,
        object: *mut c_void,
        function: *mut UFunction,
        frame: *mut hp2_abi::engine::generated::FFrame,
    ) -> RuntimeResult<()> {
        event_boundary(self.access, phase, object, function, frame)
    }

    fn interpreted_call_with_locals_snapshot(
        &self,
        object: *mut c_void,
        function: *mut UFunction,
        frame: *mut FFrame,
        result: *mut c_void,
        body_result: *mut c_void,
        from_script_call: bool,
        script_base: *mut u8,
        script_length: usize,
        locals_base: *mut u8,
        locals_size: usize,
        parameter_size: usize,
        execute: impl FnOnce() -> RuntimeResult<()>,
    ) -> RuntimeResult<()> {
        let mut executed = false;
        self.access.with_interpreted_call(
            object.cast(),
            function,
            frame,
            result,
            from_script_call,
            || {
                let params = unsafe { (*frame).locals.cast::<u8>() };
                let size = usize::from(unsafe { (*function).parms_size });
                executed = run_script_scope(self.access, object.cast(), function, params, size, || {
                    match script_body_binding(self.access, function) {
                        // SAFETY: the canonical VM owns these stable records and
                        // locals until this synchronous interpreted call returns.
                        Ok(Some(replace)) => {
                            // SAFETY: the canonical VM retains its original frame,
                            // records and result destination through this call. No
                            // binding-list borrow crosses synchronous reentry.
                            let decision = {
                                // Retain the exact host only while the selected
                                // callback executes, not Continue or exit observers.
                                let active = ActiveScriptVm {
                                    host: (self as *const Self).cast(),
                                    frame,
                                    object,
                                    function,
                                    body_result,
                                    script_base,
                                    script_length,
                                    locals_base,
                                    locals_size,
                                    parameter_size,
                                };
                                let _scope = ActiveScriptScope::enter(self, active);
                                // SAFETY: the canonical VM owns the current frame,
                                // body result and records throughout this callback.
                                unsafe {
                                    match replace {
                                        ScriptBodyCallback::Body(callback) => {
                                            callback(self.access, object.cast(), function, frame)
                                        }
                                        ScriptBodyCallback::Result(callback) => {
                                            callback(self.access, object.cast(), function, frame, body_result)
                                        }
                                    }
                                }
                            };
                            match decision {
                                Ok(ScriptPreCallDecision::Continue) => execute(),
                                Ok(ScriptPreCallDecision::Consume) => Ok(()),
                                Err(error) => Err(error),
                            }
                        }
                        Ok(None) => execute(),
                        Err(error) => Err(error),
                    }
                })?;
                Ok(())
            },
        )?;
        if executed {
            let params = unsafe { (*frame).locals.cast::<u8>() };
            let size = usize::from(unsafe { (*function).parms_size });
            complete_script_hooks(
                self.access,
                object.cast(),
                function,
                params,
                size,
                if from_script_call {
                    crate::script_call::CallOrigin::Script
                } else {
                    crate::script_call::CallOrigin::ProcessEvent
                },
            )?;
        }
        Ok(())
    }

    fn check_runaway(
        &self,
        object: *mut c_void,
        function: *mut UFunction,
        frame: *mut hp2_abi::engine::generated::FFrame,
        steps: u64,
    ) -> RuntimeResult<()> {
        check_runaway(self.access, object, function, frame, steps)
    }
}

#[cfg(any(test, feature = "script-reference"))]
fn reference_argument<H: VmHost>(
    _access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    vm: &VmExecutor<'_, H>,
    frame: *mut hp2_abi::engine::generated::FFrame,
    scratch: *mut c_void,
    size: usize,
) -> RuntimeResult<*mut c_void> {
    unsafe {
        lvalues.property_slot().write(std::ptr::null_mut());
        lvalues.address_slot().write(std::ptr::null_mut());
        vm.host().with_constructed_result(scratch, size, || vm.step_argument(frame, scratch))?;
        let address = lvalues.address_slot().read();
        Ok(if address.is_null() { scratch } else { address.cast() })
    }
}
