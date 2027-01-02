//! `CoreAccess` VM entry points: script callbacks and events, state and frame steps,
//! argument stepping, replication conditions and function binding.

use super::*;

impl CoreAccess<'_> {
    /// Calls an interpreted function from a live Rust-replaced script body.
    ///
    /// Uses the script-call path, not ProcessEvent's distinct entry policy.
    /// The existing VM owner retains locals, reentry and post-call ordering.
    ///
    /// # Errors
    /// Returns invalid-record, VM execution or teardown errors.
    ///
    /// # Safety
    /// `parent` is the current live replacement frame. Receiver, function,
    /// parameters and result satisfy the reflected layout and remain stable
    /// through reentry. Parameters must cover `function.parms_size` bytes.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_script_callback(
        self,
        parent: *mut FFrame,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut c_void,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if parent.is_null() || object.is_null() || function.is_null() {
            return Err(RuntimeError::new("Invalid script callback record"));
        }
        unsafe {
            redirect_script_function(self, object, function)?;
        }
        if unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0 {
            // A frame-free native reads the pre-marshalled buffer, not bytecode. The calling
            // replacement frame is its diagnostic context, as for an interpreted caller.
            let caller = unsafe {
                let node = (*parent).node.cast::<hp2_abi::engine::generated::UStruct>();
                crate::script_call::NativeCaller {
                    object: (*parent).object.cast(),
                    node,
                    offset: ((*parent).code as usize).wrapping_sub((*node).script.data as usize) as u32,
                }
            };
            return unsafe {
                self.execute_native_prefix(object, function, parameters.cast(), result, false, Some(caller))
            };
        }
        if crate::debug_trace::enabled() {
            crate::debug_trace::vm_call(self, object.cast(), function.cast());
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: ptr::null(),
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        // SAFETY: the caller supplies the live parent and reflected storage.
        unsafe {
            VmExecutor::new(&host).execute_event(object.cast(), function, parent, parameters.cast(), result)
        }
    }

    /// Executes a reflected function through the canonical Rust VM owner.
    ///
    /// # Errors
    /// Returns the first VM, host-operation, or cleanup error with its nested diagnostic context.
    ///
    /// # Safety
    /// `object` and `function` are live canonical records. Parameters and result satisfy the
    /// reflected function layout, and all pointed-to storage remains stable for synchronous VM
    /// reentry.
    pub(crate) unsafe fn execute_vm_event(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        params: *mut c_void,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if object.is_null() || function.is_null() {
            return Err(RuntimeError::new("Invalid Core VM event record"));
        }
        unsafe {
            redirect_script_function(self, object, function)?;
        }
        if !accept_vm_event(self, object, function, params)? {
            return Ok(());
        }
        // Emit the same spell/trigger trace hook as the bytecode `CallFunction`
        // path, so top-level dispatched events (Tick, TurnOn, TurnOff, CastSpell,
        // HandleSpell*) are visible alongside nested calls. Cheap atomic gate.
        if crate::debug_trace::enabled() {
            crate::debug_trace::vm_call(self, object.cast(), function.cast());
        }
        let trace_context = if self.vm_trace_enabled() {
            let actor = trace_path(self, object)?;
            let class = unsafe { (*object).class.cast::<UObject>() };
            let class = trace_path(self, class)?;
            let function_path = trace_path(self, function.cast())?;
            crate::ansi_trace::with_process_state(|trace| {
                crate::ansi_trace::direct_outer_scope_begin(
                    trace,
                    object.cast(),
                    function.cast(),
                    actor,
                    class,
                    function_path,
                )
            })
        } else {
            std::ptr::null_mut()
        };
        struct TraceContext(*mut crate::ansi_trace::Context);
        impl Drop for TraceContext {
            fn drop(&mut self) {
                // SAFETY: created exactly once for this event and ended by this guard.
                unsafe { crate::ansi_trace::context_scope_end(self.0) };
            }
        }
        let trace_context = TraceContext(trace_context);
        let function = unsafe { redirect_script_function(self, object, function)? };
        let binding = unsafe { self.compiled_script_binding(function)? };
        let result = if let Some(binding) = binding {
            unsafe {
                self.execute_compiled_script(
                    object,
                    function,
                    crate::script_call::CallStorage {
                        address: params.cast(),
                        len: usize::from((*function).parms_size),
                    },
                    result,
                    crate::script_call::CallOrigin::ProcessEvent,
                    binding,
                    None,
                    true,
                    ptr::null(),
                )
            }
        } else {
            let native = if unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0 {
                unsafe { OwnedFunctionRecord::binding(function.cast())? }
            } else {
                None
            };
            match native {
                Some(CanonicalNativeBinding::FrameFree(native)) => unsafe {
                    self.execute_marshaled_native_event(object, function, params.cast(), result, native)
                },
                #[cfg(any(test, feature = "script-reference"))]
                _ => unsafe {
                    let host = VmHostState {
                        access: self,
                        own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
                        shared_lvalues: ptr::null(),
                        assignment_sink: std::cell::UnsafeCell::new([0; 16]),
                    };
                    VmExecutor::new(&host).execute_interpreted_event(
                        object.cast(),
                        function,
                        ptr::null_mut(),
                        params.cast(),
                        result,
                        false,
                    )
                },
                #[cfg(not(any(test, feature = "script-reference")))]
                _ => Err(RuntimeError::new("Event has no compiled or frame-free native binding")),
            }
        };
        drop(trace_context);
        result
    }

    /// Executes one bytecode opcode in a live canonical script frame.
    ///
    /// # Errors
    /// Returns the first direct Core VM or host-operation failure.
    ///
    /// # Safety
    /// `frame` is a live `FFrame`; standalone argument frames are supported.
    /// Its object, node, code, locals, parent and bytecode operands remain valid
    /// during synchronous execution. `result` satisfies the opcode's result
    /// layout. The actor state owner authenticates any `FStateFrame` extension.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_state_frame_step(
        self,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        unsafe { self.execute_script_frame_step(frame, result) }
    }

    /// Publishes only the live original parser's position, never a replacement.
    /// Non-state and suspended function frames are ignored.
    pub(crate) fn publish_interpreted_state_cursor(self, parser: *mut FFrame) {
        let statement = unsafe {
            InterpretedStateStatement::find(self.script_runtime().interpreted_statement.get(), parser)
        };
        if !statement.is_null() && unsafe { (*statement).is_current() } {
            // The lexical statement scope owns both the parser and its frame lease.
            unsafe {
                ptr::addr_of_mut!((*(*statement).frame).code).write((*parser).code);
            }
        }
    }

    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) fn is_discarded_state_result(self, parser: *mut FFrame, result: *mut c_void) -> bool {
        let statement = unsafe {
            InterpretedStateStatement::find(self.script_runtime().interpreted_statement.get(), parser)
        };
        !statement.is_null() && !result.is_null() && unsafe { (*statement).discard.get() == result }
    }

    /// Executes one original interpreted state statement with an isolated parser cursor.
    ///
    /// # Safety
    /// `frame` is the authenticated, attached Core-owned state frame. The caller
    /// roots its original object and node for this entire synchronous operation;
    /// `result` satisfies the original statement's result layout.
    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) unsafe fn execute_interpreted_state_statement(
        self,
        frame: *mut FStateFrame,
        result: *mut c_void,
        discarded: bool,
    ) -> RuntimeResult<()> {
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core state frame"));
        }
        let lease = unsafe { crate::script_state::lease(frame) };
        let object = unsafe { ptr::addr_of!((*frame).object).read().cast::<UObject>() };
        if !lease.is_attached()
            || object.is_null()
            || !self.contains_object(object)
            || unsafe { ptr::addr_of!((*object).state_frame).read().cast::<FStateFrame>() != frame }
        {
            return Err(RuntimeError::new("Invalid Core state frame owner"));
        }
        let execution = unsafe { crate::script_state::execution(frame) };
        if !matches!(unsafe { (*execution).backend }, crate::script_state_runtime::StateBackend::Unbound) {
            return Err(RuntimeError::new("Core state frame is not interpreted"));
        }
        // Only the FFrame prefix is copied. Latent and state operations continue
        // to address the actor's real FStateFrame through its object.
        let mut cursor = unsafe { frame.cast::<FFrame>().read() };
        let parser = &raw mut cursor;
        let mut marker = 0u128;
        let result = if discarded { (&raw mut marker).cast() } else { result };
        let slot = ptr::addr_of!(self.script_runtime().interpreted_statement);
        let previous = unsafe { (*slot).get() };
        let statement = InterpretedStateStatement {
            parser,
            frame,
            epoch: unsafe { (*execution).epoch },
            lease,
            previous,
            discard: Cell::new(if discarded { result } else { ptr::null_mut() }),
        };
        unsafe {
            (*slot).set(&raw const statement);
        }
        let _guard = InterpretedStatementGuard { slot, previous };
        let outcome = unsafe { self.execute_script_frame_step(parser, result) };
        // Preserve the old partial cursor on error too, but never touch a
        // replacement or detached frame.
        if statement.is_current() {
            unsafe {
                ptr::addr_of_mut!((*frame).code).write(cursor.code);
            }
        }
        outcome
    }

    /// Executes one bytecode expression in a live canonical script frame.
    ///
    /// The VM step uses only `FFrame`, including for ordinary function frames.
    /// It does not require storage for an `FStateFrame` extension.
    ///
    /// # Errors
    /// Returns the first direct Core VM or host-operation failure.
    ///
    /// # Safety
    /// `frame` is a live `FFrame` owned by this Core. Its node, object, locals,
    /// parent chain and code operands remain valid during synchronous reentry.
    /// Its code points to a complete expression in the node's live script.
    /// `result` satisfies that expression's result layout if it writes one.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_script_frame_step(
        self,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core script frame"));
        }
        unsafe {
            self.verify_script_node_profile((*frame).node.cast())?;
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: ptr::null(),
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        let executor = VmExecutor::new(&host);
        unsafe {
            executor.step(frame, result)?;
        }
        Ok(())
    }

    /// Compares candidate identities to the current owner's body scope record.
    ///
    /// This read-only predicate never dereferences the candidate pointers,
    /// allocates, calls the VM or exposes the host/result. A missing or masked
    /// scope returns false. Success is a momentary identity comparison, not
    /// dynamic authority, a lifetime guarantee or permission to use a suspended
    /// outer frame. Actual execution still requires the current-body protocol.
    #[must_use]
    pub fn current_script_body_matches(
        self,
        frame: *mut FFrame,
        object: *mut UObject,
        function: *mut UFunction,
        script_base: *const u8,
        script_length: usize,
    ) -> bool {
        self.active_script_vm().is_some_and(|active| {
            !frame.is_null()
                && !active.host.is_null()
                && active.frame == frame
                && active.object == object.cast()
                && active.function == function
                && active.script_base.cast_const() == script_base
                && active.script_length == script_length
        })
    }

    /// Checks one scalar local against this event owner's captured allocation.
    ///
    /// Returns false for an absent/masked/mismatched current scope before any
    /// frame or property dereference. It invokes no callback and retains no
    /// record. Only Core IntProperty and FloatProperty value kinds are admitted.
    /// This is an instantaneous check, not a lifetime guarantee or authority
    /// to execute a suspended frame.
    ///
    /// # Safety
    /// With a matching current scope, `property` and its class must be live
    /// complete canonical records, as required by the actual VM operand. The
    /// caller in that matching scope must use the currently executing replacement,
    /// never a suspended outer invocation. A rejected identity query grants no
    /// authority to access that frame. No owner mutation may race this check. Further script
    /// identity, operand validity, initialized-value and no-callback conditions
    /// remain the caller's obligations before using any selected evaluator.
    pub unsafe fn current_script_scalar_local_matches(
        self,
        frame: *mut FFrame,
        property: *mut hp2_abi::engine::generated::UProperty,
        expected: crate::property_value::Hp2ValueKind,
        expected_offset: usize,
    ) -> bool {
        use crate::property_value::Hp2ValueKind::{ValueFloat, ValueInt};
        let Ok(active) = self.script_body_scope(frame) else {
            return false;
        };
        if property.is_null() || !matches!(expected, ValueInt | ValueFloat) {
            return false;
        }
        // SAFETY: the active scope and caller retain the current frame and record.
        let (node, locals, outer, offset, dim, element_size) = unsafe {
            (
                (*frame).node,
                (*frame).locals,
                (*property.cast::<UObject>()).outer,
                (*property).offset,
                (*property).array_dim,
                (*property).element_size,
            )
        };
        if node != active.function.cast()
            || locals != active.locals_base
            || active.locals_base.is_null()
            || outer != active.function.cast()
            || dim != 1
            || element_size != 4
            || usize::try_from(offset).ok() != Some(expected_offset)
            || expected_offset.checked_add(4).is_none_or(|end| end > active.locals_size)
            || (active.locals_base as usize).checked_add(expected_offset).is_none_or(|p| p % 4 != 0)
        {
            return false;
        }
        // SAFETY: the caller retains the property's actual complete class tail.
        unsafe { crate::core_property::value_kind(self, property) }.ok() == Some(expected)
    }

    /// Checks a byte span against this event owner's original parameter prefix.
    ///
    /// Rejects an absent, masked or nonmatching scope before frame access. It
    /// reads no parameter bytes or reflected metadata and invokes no callback.
    /// It does not expose the captured allocation or prove a field's identity.
    /// No alignment is required for a later unaligned read.
    ///
    /// # Safety
    /// For a matching scope, `frame` must be the currently executing live
    /// replacement frame. Never use a suspended outer invocation. The original
    /// event allocation remains live and no owner mutation races this check.
    pub unsafe fn current_script_parameter_span_matches(
        self,
        frame: *mut FFrame,
        offset: usize,
        width: usize,
    ) -> bool {
        let Ok(active) = self.script_body_scope(frame) else {
            return false;
        };
        // SAFETY: the caller supplies the current live frame for this scope.
        let (node, locals) = unsafe { ((*frame).node, (*frame).locals) };
        node == active.function.cast()
            && !active.locals_base.is_null()
            && locals == active.locals_base
            && active.parameter_size <= active.locals_size
            && offset.checked_add(width).is_some_and(|end| end <= active.parameter_size)
    }

    pub(super) fn script_body_scope(self, frame: *mut FFrame) -> RuntimeResult<ActiveScriptVm> {
        let active = self
            .active_script_vm()
            .filter(|active| !frame.is_null() && active.frame == frame && !active.host.is_null())
            .ok_or_else(|| RuntimeError::new("No matching active Core replacement frame"))?;
        unsafe {
            self.verify_script_node_profile((*frame).node.cast())?;
        }
        Ok(active)
    }

    /// Executes one already-guarded live statement on the original body host.
    ///
    /// This is the generic non-captured-Return path after `ScriptBodyStatements::begin`.
    /// It preserves the live cursor and `StepControl`, including a redirected
    /// Return that must not evaluate a captured-Return operand. No guard is added.
    ///
    /// # Errors
    /// Rejects a missing/mismatched scope before frame access and returns the
    /// original step failure with its ordered contexts.
    ///
    /// # Safety
    /// For a matching scope, use the currently executing replacement's live,
    /// already-guarded frame and persistent statement result. All operands meet
    /// `VmExecutor::step`'s contract. Never execute a suspended outer frame.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_script_body_step(
        self,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        let active = self.script_body_scope(frame)?;
        // SAFETY: the matching active scope retains its original immutable
        // host through this synchronous call under the current-body contract.
        let host = unsafe { &*active.host.cast::<VmHostState<'_>>() };
        let _masked = ActiveScriptScope::mask(host);
        let vm = VmExecutor::new(host);
        // SAFETY: supplied by this method's already-guarded operand contract.
        unsafe { vm.step(frame, result) }
    }

    /// Evaluates one selected Let RHS inside its canonical lvalue/sink owner.
    ///
    /// The statement is already guarded. Only a matching live Let address and
    /// matching RHS address use `evaluate`, after the original LHS and possible
    /// null-assignment warning/sink setup. Other actual continuations dispatch
    /// once on the original host. No cursor rewind or second guard occurs.
    ///
    /// # Errors
    /// Rejects a missing/mismatched scope before frame access and preserves
    /// the original Let/step error contexts, order and partial writes.
    ///
    /// # Safety
    /// Use only in the currently executing replacement with its live frame and
    /// persistent statement result. Never use a suspended outer scope. Admit
    /// both immutable script identities and the selected unmanaged RHS width,
    /// alignment and fully writing typed operands before effects. Records, code
    /// and result destinations remain live through synchronous reentry. The
    /// evaluator consumes its current RHS once using the borrowed capability;
    /// it cannot reacquire the suspended parent body or retain any capability.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_script_let_with_rhs(
        self,
        frame: *mut FFrame,
        result: *mut c_void,
        expected_let_opcode_ptr: *const u8,
        expected_rhs_opcode_ptr: *const u8,
        evaluate: ScriptAssignmentValue,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        use crate::core_native_catalog::CoreNative;
        use crate::vm_owner::VmPropertyOp;
        let active = self.script_body_scope(frame)?;
        // SAFETY: the current-body protocol retains this exact immutable host
        // through its lexical guard; matching identity alone is not authority.
        let host = unsafe { &*active.host.cast::<VmHostState<'_>>() };
        let _masked = ActiveScriptScope::mask(host);
        let vm = VmExecutor::new(host);
        let step = |frame, result| {
            // SAFETY: borrowed-capability callers supply valid live operands.
            unsafe { vm.step_argument(frame, result) }
        };
        let dispatch = |opcode, object, frame, result| vm.dispatch_operand(opcode, object, frame, result);
        let finish = |frame| {
            // SAFETY: the evaluator supplies a live argument terminator.
            unsafe { vm.finish_arguments(frame) }
        };
        let arguments = ScriptCallArguments {
            step: &step,
            dispatch: &dispatch,
            finish: &finish,
            body_script_base: active.script_base.cast_const(),
            body_script_length: active.script_length,
        };
        // SAFETY: preserve step's live-object-before-opcode order. The canonical
        // Let owns both operand destinations and all warning/sink side effects.
        let outcome = unsafe {
            let object = (*frame).object;
            let code = (*frame).code;
            crate::vm_frame::step_with(frame, object, result, |opcode, object, frame, result| {
                if code.cast_const() != expected_let_opcode_ptr || opcode != 0x0f {
                    return vm.dispatch(opcode, object, frame, result);
                }
                let mut lhs = true;
                let outcome = execute_property_with(
                    self,
                    host.lvalues(),
                    &host.assignment_sink,
                    &vm,
                    VmPropertyOp::Let,
                    object,
                    frame,
                    result,
                    &mut |operand_frame, context, destination| {
                        let operand_frame = operand_frame.cast::<FFrame>();
                        if lhs {
                            lhs = false;
                        } else if operand_frame == frame
                            && (*operand_frame).code.cast_const() == expected_rhs_opcode_ptr
                        {
                            return evaluate(self, &arguments, operand_frame, context, destination);
                        }
                        crate::vm_frame::step_with(
                            operand_frame,
                            context,
                            destination,
                            |opcode, object, frame, result| {
                                vm.dispatch_operand(opcode, object, frame, result)
                            },
                        )
                    },
                );
                outcome.map_err(|error| {
                    error.with_context(&format!(
                        "Core native {:?} (15)",
                        CanonicalNativeBinding::Core(CoreNative::intUObjectexecLet)
                    ))
                })
            })
        };
        outcome.map_err(|error| error.with_context("stepping Core VM bytecode"))
    }

    /// Runs a context call with lazy plain inputs inside its original call owner.
    ///
    /// Only the selected live final-opcode address and target use `evaluate`.
    /// Other current continuations use canonical dispatch without replay. The
    /// original Context and call owners retain receiver/argument order, storage,
    /// trace, event, cleanup, first error and result destination. No guard is added.
    ///
    /// # Errors
    /// Rejects absent/mismatched active replacement scope before VM effects and
    /// returns the first canonical operation failure with original error contexts.
    ///
    /// # Safety
    /// Scope absence or a nonmatching frame is rejected without dereferencing
    /// the frame. For a matching scope, call only from the presently executing
    /// body replacement with its supplied live frame/cursor and valid statement
    /// result. Frame equality is not dynamic authority: never use a suspended
    /// outer invocation from nested work, another owner, or a later scope. Admit the selected interpreted void
    /// target's unmanaged, non-out input ABI and operand identities before any
    /// body effect. Records and code remain valid across synchronous callbacks.
    /// `evaluate` consumes each current argument and preserves its expression,
    /// write and failure protocol; it must use the borrowed argument capability,
    /// not recursively obtain this operation for the suspended parent frame.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_script_context_call_with_arguments(
        self,
        frame: *mut FFrame,
        result: *mut c_void,
        expected_final_opcode_ptr: *const u8,
        expected_function: *mut UFunction,
        evaluate: ScriptPlainArgument,
    ) -> RuntimeResult<crate::vm_owner::StepControl> {
        use crate::core_native_catalog::CoreNative;
        use crate::vm_owner::{StepControl, VmCallOp, VmPropertyOp};
        let active = self.script_body_scope(frame)?;
        // SAFETY: the owner-local scope holds a shared reference to this exact
        // host through the selected synchronous callback. The unsafe caller
        // supplies that currently executing callback's frame, not a suspended one.
        let host = unsafe { &*active.host.cast::<VmHostState<'_>>() };
        // Nested argument work cannot acquire this suspended body capability.
        // A nested selected replacement publishes/restores its own scope.
        let _masked = ActiveScriptScope::mask(host);
        let vm = VmExecutor::new(host);
        let step = |frame, result| {
            // SAFETY: callers of the borrowed capability provide live operands.
            unsafe { vm.step_argument(frame, result) }
        };
        let dispatch = |opcode, object, frame, result| vm.dispatch_operand(opcode, object, frame, result);
        let finish = |frame| {
            // SAFETY: the evaluator supplies its current argument terminator.
            unsafe { vm.finish_arguments(frame) }
        };
        let arguments = ScriptCallArguments {
            step: &step,
            dispatch: &dispatch,
            finish: &finish,
            body_script_base: active.script_base.cast_const(),
            body_script_length: active.script_length,
        };
        // SAFETY: the live replacement frame/cursor/result satisfy the ordinary
        // step contract. Canonical variable/call owners keep all storage local.
        let outcome = unsafe {
            crate::vm_frame::step_with(frame, (*frame).object, result, |opcode, object, frame, result| {
                if opcode != 0x19 {
                    return vm.dispatch(opcode, object, frame, result);
                }
                let outcome = execute_property_with(
                    self,
                    host.lvalues(),
                    &host.assignment_sink,
                    &vm,
                    VmPropertyOp::Context,
                    object,
                    frame,
                    result,
                    &mut |next_frame, context, destination| {
                        let next_frame = next_frame.cast::<FFrame>();
                        let selected = next_frame == frame
                            && (*next_frame).code.cast_const() == expected_final_opcode_ptr;
                        crate::vm_frame::step_with(
                            next_frame,
                            context,
                            destination,
                            |inner, context, next_frame, destination| {
                                if !selected || inner != 0x1c {
                                    return vm.dispatch_operand(inner, context, next_frame, destination);
                                }
                                let outcome = execute_call_with(
                                    self,
                                    host.lvalues(),
                                    &vm,
                                    VmCallOp::Final,
                                    context,
                                    next_frame,
                                    destination,
                                    &|vm, function, parent, property, value| {
                                        if function == expected_function {
                                            evaluate(self, &arguments, parent, property, value)
                                        } else {
                                            vm.step_argument(parent, value)
                                        }
                                    },
                                );
                                outcome.map(|_: StepControl| ()).map_err(|error| {
                                    error.with_context(&format!(
                                        "Core native {:?} (28)",
                                        CanonicalNativeBinding::Core(CoreNative::intUObjectexecFinalFunction)
                                    ))
                                })
                            },
                        )
                    },
                );
                outcome.map_err(|error| {
                    error.with_context(&format!(
                        "Core native {:?} (25)",
                        CanonicalNativeBinding::Core(CoreNative::intUObjectexecContext)
                    ))
                })
            })
        };
        outcome.map_err(|error| error.with_context("stepping Core VM bytecode"))
    }

    /// Applies the original top-level statement guard for a replaced body.
    ///
    /// Call this immediately before each selected original statement, including
    /// branches, jumps and return. `steps` is that body's zero-based statement
    /// count. Expression steps and jump-opcode guards are separate; this does
    /// not execute an opcode or advance the frame. Preserve the original cursor
    /// and call order so guard logging and errors retain their VM attribution.
    ///
    /// # Errors
    /// Rejects a null frame and propagates the canonical host guard failure.
    ///
    /// # Safety
    /// The frame, receiver and function belong to this Core and remain live.
    /// Its cursor points to the original statement in validated script storage.
    pub unsafe fn check_script_frame_statement(self, frame: *mut FFrame, steps: u64) -> RuntimeResult<()> {
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core script frame"));
        }
        // SAFETY: the caller supplies a stable, canonical interpreted frame.
        let (object, function) = unsafe { ((*frame).object, (*frame).node.cast::<UFunction>()) };
        check_runaway(self, object, function, frame, steps)
            .map_err(|error| error.with_context("checking Core VM runaway guard"))
    }

    /// Dispatches a latent action through the canonical Core VM native catalog.
    ///
    /// # Errors
    /// Returns the first direct Core VM or host-operation failure, including an
    /// unavailable native-index diagnostic.
    ///
    /// # Safety
    /// `object`, `frame`, and `result` satisfy the selected native's contract
    /// and remain valid for synchronous execution. `native_index` is the live
    /// state's exact `LatentAction` index.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn execute_vm_native_index(
        self,
        object: *mut UObject,
        native_index: u32,
        frame: *mut FFrame,
        result: *mut c_void,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if object.is_null() || frame.is_null() {
            return Err(RuntimeError::new("Invalid Core VM latent-action context"));
        }
        unsafe {
            self.verify_script_node_profile((*frame).node.cast())?;
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: ptr::null(),
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        let executor = VmExecutor::new(&host);
        let native = if let Some(spec) = self.core_frame_free_native_by_index(native_index as u16) {
            CanonicalNativeBinding::FrameFree(spec)
        } else if let Some(spec) = core_native_catalog::by_opcode(native_index as i32) {
            CanonicalNativeBinding::Core(spec.native)
        } else if let Some(binding) = host.external_native_binding(native_index)? {
            binding
        } else {
            return Err(RuntimeError::new("No direct Core VM operation for latent-action index")
                .with_context(&format!("index {native_index:#06x}")));
        };
        unsafe {
            executor.execute_native(native, native_index, object.cast(), frame, result)?;
        }
        Ok(())
    }

    /// Resets the process-wide runaway counter before a source script tick.
    ///
    /// This is `hp2_rs_core_vm_guard_reset` over the canonical Core owner.
    pub fn reset_script_runaway(self) {
        self.vm_reset_runaway();
    }

    /// Evaluates one argument using the canonical Core VM opcode dispatch.
    ///
    /// # Errors
    /// Returns the first bytecode, reflected-storage, or host-operation failure.
    ///
    /// # Safety
    /// `frame` points to a live canonical frame; `result` satisfies the
    /// expression's reflected layout and remains valid through synchronous execution.
    #[cfg(any(test, feature = "script-reference"))]
    pub unsafe fn vm_step_argument(self, frame: *mut FFrame, result: *mut c_void) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core VM frame"));
        }
        unsafe {
            self.verify_script_node_profile((*frame).node.cast())?;
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: ptr::null(),
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        let executor = VmExecutor::new(&host);
        unsafe { executor.step_argument(frame, result) }
    }

    /// Steps one reference argument and returns its live lvalue address, or `scratch` for a
    /// value expression. The returned address is valid for the native call's synchronous use.
    ///
    /// # Safety
    /// `frame` points to a live canonical frame and `scratch` satisfies the argument layout.
    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) unsafe fn vm_step_argument_out(
        self,
        frame: *mut FFrame,
        scratch: *mut c_void,
    ) -> RuntimeResult<*mut c_void> {
        self.require_script_execution()?;
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core VM frame"));
        }
        unsafe {
            self.verify_script_node_profile((*frame).node.cast())?;
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: ptr::null(),
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        let executor = VmExecutor::new(&host);
        unsafe {
            host.lvalues().property_slot().write(std::ptr::null_mut());
            host.lvalues().address_slot().write(std::ptr::null_mut());
            executor.step_argument(frame, scratch)?;
            let address = host.lvalues().address_slot().read();
            Ok(if address.is_null() { scratch } else { address.cast() })
        }
    }

    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) unsafe fn vm_finish_arguments(self, frame: *mut FFrame) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if frame.is_null() {
            return Err(RuntimeError::new("Null Core VM frame"));
        }
        unsafe {
            self.verify_script_node_profile((*frame).node.cast())?;
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: ptr::null(),
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        let executor = VmExecutor::new(&host);
        unsafe { executor.finish_arguments(frame) }
    }
    /// Scans one materialized operand without executing callbacks or expressions.
    /// Metadata-only owners may use this while linking replication conditions.
    pub(crate) fn runtime_expression_end(self, script: &[u8], offset: i32) -> RuntimeResult<i32> {
        context::expression_end(self, script, offset)
    }

    /// Evaluates one replication condition at its serialized expression offset.
    ///
    /// An owner with a compiled replication catalog dispatches to the registered
    /// predicate for `(package, class row, rep_offset)`; an unregistered condition
    /// or one whose linked expression differs from the audited original is an error
    /// and the stored bytecode is never executed. Owners without a catalog (the
    /// frozen VM reference and constructed-script fixtures) step the bytecode, which
    /// is the differential oracle for the compiled predicates.
    ///
    /// # Safety
    /// `object`, `owner_class`, `locals`, and the expression at `rep_offset` remain live and
    /// satisfy the bytecode operand's reflected storage requirements.
    pub unsafe fn eval_rep_condition(
        self,
        object: *mut UObject,
        owner_class: *mut hp2_abi::engine::generated::UClass,
        rep_offset: i32,
        locals: *mut u8,
    ) -> RuntimeResult<u32> {
        self.require_script_execution()?;
        if object.is_null() || owner_class.is_null() {
            return Err(RuntimeError::new("Invalid replication condition context"));
        }
        unsafe {
            self.verify_script_node_profile(owner_class.cast())?;
        }
        let script = unsafe {
            ptr::addr_of!((*owner_class.cast::<hp2_abi::engine::generated::UStruct>()).script)
                .read_unaligned()
        };
        if rep_offset < 0 || rep_offset >= script.num || script.data.is_null() {
            return Err(RuntimeError::new("Replication condition offset is outside reflected script"));
        }
        if self.has_compiled_replication() {
            if !locals.is_null() {
                return Err(RuntimeError::new("Compiled replication conditions address no locals"));
            }
            return unsafe { self.eval_compiled_replication(object, owner_class, rep_offset) };
        }
        #[cfg(any(test, feature = "script-reference"))]
        {
            let mut frame = FFrame {
                node: owner_class.cast(),
                object: object.cast(),
                code: unsafe { script.data.cast::<u8>().add(rep_offset as usize) },
                locals,
                parent: ptr::null_mut(),
            };
            let mut result = 0u32;
            unsafe {
                self.vm_step_argument(&mut frame, (&mut result as *mut u32).cast())?;
            }
            Ok(result)
        }
        #[cfg(not(any(test, feature = "script-reference")))]
        Err(RuntimeError::new("Replication condition has no compiled binding"))
    }

    /// Calls the receiver's Main event with an owning FString parameter.
    ///
    /// # Safety
    /// The receiver is canonical and `parms` is terminated UTF-32 data live for this call.
    pub(crate) unsafe fn commandlet_main(
        self,
        object: *mut UObject,
        parms: *const u32,
    ) -> RuntimeResult<i32> {
        let mut len = 0;
        while unsafe { parms.add(len).read() } != 0 {
            len += 1;
        }
        let text = unsafe { std::slice::from_raw_parts(parms, len) };
        let mut value = TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 };
        let outcome = (|| {
            if !text.is_empty() {
                write_string(&mut value, text)?;
            }
            unsafe { commandlet_main_owned(self, object, &mut value) }
        })();
        let cleanup = release_string(self, &mut value);
        match (outcome, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Ok(_), Err(error)) | (Err(error), Ok(())) => Err(error),
            (Err(error), Err(cleanup)) => Err(error.with_context(&cleanup.to_string())),
        }
    }

    /// Binds one function by its serialized native index and canonical declaring-class/name pair.
    ///
    /// # Errors
    /// Returns an error for an invalid function record or a native index/name/class mismatch.
    ///
    /// # Safety
    /// `function` is the live canonical `UFunction` allocation whose Rust-owned function tail is
    /// initialized by the object constructor.
    pub(crate) unsafe fn bind_function(self, function: *mut UFunction) -> RuntimeResult<()> {
        if function.is_null() {
            return Err(RuntimeError::new("Invalid Core function record"));
        }
        let (native_index, flags) = unsafe { ((*function).i_native, (*function).function_flags) };
        if flags & crate::class_metadata::METADATA_FUNC_NATIVE == 0 {
            if native_index != 0 {
                return Err(RuntimeError::new("Script function has a native index"));
            }
            unsafe { OwnedFunctionRecord::bind(function.cast(), None) };
            return Ok(());
        }
        // Checked Core intrinsics bind by index, not compiler-generated spelling
        // (for example StrStr versus StringString).
        if native_index != 0 {
            if let Some(spec) = self.core_frame_free_native_by_index(native_index) {
                unsafe {
                    OwnedFunctionRecord::bind(function.cast(), Some(CanonicalNativeBinding::FrameFree(spec)))
                };
                return Ok(());
            }
            if let Some(native) = core_native_catalog::by_opcode(i32::from(native_index)) {
                unsafe {
                    OwnedFunctionRecord::bind(
                        function.cast(),
                        Some(CanonicalNativeBinding::Core(native.native)),
                    )
                };
                return Ok(());
            }
            let (name, owner) = unsafe {
                (i32::from_ne_bytes((*function.cast::<UObject>()).name), (*function.cast::<UObject>()).outer)
            };
            let name = to_string(&self.name_text(name)?);
            let binding = external_binding(self, native_index, &name, owner)?.ok_or_else(|| {
                RuntimeError::new("Unrecognized Core native function").with_context(&native_index.to_string())
            })?;
            unsafe { OwnedFunctionRecord::bind(function.cast(), Some(binding)) };
            return Ok(());
        }
        let (function_name, owner) = unsafe {
            (i32::from_ne_bytes((*function.cast::<UObject>()).name), (*function.cast::<UObject>()).outer)
        };
        let function_name = to_string(&self.name_text(function_name)?);
        let mut binding = None;
        for spec in crate::core_frame_free_natives::CORE_FRAME_FREE_NATIVES
            .iter()
            .filter(|spec| spec.native_index.is_none() && spec.function_name == function_name)
        {
            let base_class = self.native_class(spec.class_name)?;
            if !owner.is_null()
                && unsafe { crate::object_model::is_child_of(owner.cast(), base_class.cast()) }
            {
                binding = Some(CanonicalNativeBinding::FrameFree(spec));
                break;
            }
        }
        for spec in core_native_catalog::iter().filter(|spec| {
            binding.is_none()
                && (spec.opcode.is_none()
                    || spec.native == core_native_catalog::CoreNative::intUObjectexecNormalize)
        }) {
            let Some(native_name) = spec.token_name.rsplit("exec").next() else {
                continue;
            };
            if native_name != function_name {
                continue;
            }
            let class_name = spec
                .token_name
                .strip_prefix("int")
                .and_then(|name| name.split("exec").next())
                .and_then(|name| name.strip_prefix('U'))
                .ok_or_else(|| RuntimeError::new("Malformed Core native identity"))?;
            let base_class = self.native_class(class_name)?;
            if owner.is_null()
                || !unsafe { crate::object_model::is_child_of(owner.cast(), base_class.cast()) }
            {
                continue;
            }
            binding = Some(CanonicalNativeBinding::Core(spec.native));
            break;
        }
        if binding.is_none() {
            binding = external_binding(self, native_index, &function_name, owner)?;
        }
        // SAFETY: constructor publishes this function tail once per stable allocation.
        unsafe { OwnedFunctionRecord::bind(function.cast(), binding) };
        Ok(())
    }
}

impl CoreAccess<'_> {
    /// Migration-only marshalled bridge. The VM owns a real callee frame; there
    /// is no fabricated parent frame and internal-call admission remains intact.
    ///
    /// A non-null `lvalues` is the compiled caller's slot set: the interpreted callee continues
    /// that call chain, so its property accesses are what the caller's later warnings name.
    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) unsafe fn execute_unframed_script_callback(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut c_void,
        result: *mut c_void,
        lvalues: *const crate::vm_variable::EngineLvalueStorage,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        let host = VmHostState {
            access: self,
            own_lvalues: crate::vm_variable::EngineLvalueStorage::new(),
            shared_lvalues: lvalues,
            assignment_sink: std::cell::UnsafeCell::new([0; 16]),
        };
        unsafe {
            VmExecutor::new(&host).execute_interpreted_event(
                object.cast(),
                function,
                ptr::null_mut(),
                parameters.cast(),
                result,
                true,
            )
        }
    }

    /// The text an `Accessed None: ` warning appends: the name of the property most recently
    /// recorded in `lvalues`, or `Unknown` when none was.
    ///
    /// A compiled body records the export's spelling; the interpreter prints the name-table
    /// entry, whose casing is that of the first spelling interned, so both go through the table.
    pub(crate) fn recorded_lvalue_text(
        self,
        lvalues: &crate::vm_variable::EngineLvalueStorage,
    ) -> RuntimeResult<Vec<u32>> {
        use crate::vm_variable::RecordedProperty;
        match lvalues.recorded() {
            RecordedProperty::Unknown => Ok("Unknown".chars().map(u32::from).collect()),
            RecordedProperty::Property(property) => {
                // SAFETY: the interpreter recorded a live property of the executing chain.
                self.name_text(unsafe { i32::from_ne_bytes((*property.cast::<UObject>()).name) })
            }
            RecordedProperty::Name(name) => Ok(
                match self
                    .intern_str(name, crate::name_owner::FindName::Find)
                    .and_then(|index| self.name_text(index))
                {
                    Ok(canonical) => canonical,
                    Err(_) => name.chars().map(u32::from).collect(),
                },
            ),
        }
    }
}
