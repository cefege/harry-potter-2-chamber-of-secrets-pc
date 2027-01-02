//! String, property and call operations and `DirectVariableStorage` variable access.

use super::*;

#[cfg(any(test, feature = "script-reference"))]
fn run_eat<H: VmHost>(
    vm: &VmExecutor<'_, H>,
    object: *mut c_void,
    frame: *mut hp2_abi::engine::generated::FFrame,
) -> RuntimeResult<()> {
    unsafe {
        crate::vm_string::eat_with(object, frame, &DirectStringStorage, |opcode, object, frame, result| {
            vm.host().with_constructed_result(
                result,
                std::mem::size_of::<hp2_abi::engine::generated::TArrayRaw>(),
                || vm.dispatch_operand(opcode, object, frame, result),
            )
        })
    }
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_string<H: VmHost>(
    access: CoreAccess<'_>,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmStringOp,
    opcode: u32,
    object: *mut c_void,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    string_operation(access, vm, operation, frame, result, object, opcode)
}

#[cfg(any(test, feature = "script-reference"))]
fn string_operation<H: VmHost>(
    access: CoreAccess<'_>,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmStringOp,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
    object: *mut c_void,
    opcode: u32,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    use crate::vm_owner::{StepControl, VmStringOp as Op};
    match operation {
        Op::Eat => run_eat(vm, object, frame)?,
        Op::Convert => return convert_string(access, vm, opcode, frame, result),
    }
    Ok(StepControl::Continue)
}

#[cfg(any(test, feature = "script-reference"))]
impl<H: VmHost> crate::vm_variable::VmVariableStorage for DirectVariableStorage<'_, '_, H> {
    type Error = RuntimeError;

    fn with_initialized_lvalue<R>(&self, address: *mut c_void, extent: usize, body: impl FnOnce() -> R) -> R {
        self.access.with_initialized_lvalue(address, extent, body)
    }
    fn discarded_result(&self, result: *mut c_void) -> bool {
        self.access.is_discarded_state_result(self.frame, result)
    }
    fn result_written(&self, result: *mut c_void) {
        self.access.publish_script_result(result);
    }

    fn frame_object(&self, frame: *mut c_void) -> *mut c_void {
        unsafe { (*frame.cast::<hp2_abi::engine::generated::FFrame>()).object }
    }

    fn locals(&self, frame: *mut c_void) -> *mut u8 {
        unsafe { (*frame.cast::<hp2_abi::engine::generated::FFrame>()).locals }
    }

    fn resolve(&self, index: i32) -> RuntimeResult<*mut c_void> {
        let object = self.access.object_at(index);
        if object.is_null() && index != -1 {
            Err(RuntimeError::new("Invalid Core VM object index").with_context(&index.to_string()))
        } else {
            Ok(object.cast())
        }
    }

    fn field(&self, property: *mut c_void, field: crate::vm_variable::Hp2VmVariableField) -> i32 {
        use crate::vm_variable::Hp2VmVariableField as F;
        // A compiled body's note is not a record; it designates no layout.
        if crate::vm_variable::is_note(property) {
            return 0;
        }
        let property = property.cast::<hp2_abi::engine::generated::UProperty>();
        unsafe {
            match field {
                F::VmVariableOffset => (*property).offset,
                F::VmVariableArrayDim => (*property).array_dim,
                F::VmVariableElementSize => (*property).element_size,
                F::VmVariableBitMask => {
                    (*property.cast::<hp2_abi::engine::generated::UBoolProperty>()).bit_mask as i32
                }
                F::VmVariableStructSize => {
                    (*property.cast::<hp2_abi::engine::generated::UStruct>()).properties_size
                }
                F::VmVariableIsBool => i32::from(
                    self.access.record_kind(property.cast()).ok()
                        == Some(crate::core_class_specs::NativeRecordKind::BoolProperty),
                ),
            }
        }
    }

    fn link(&self, property: *mut c_void, link: crate::vm_variable::Hp2VmVariableLink) -> *mut c_void {
        use crate::vm_variable::Hp2VmVariableLink as L;
        if crate::vm_variable::is_note(property) {
            return std::ptr::null_mut();
        }
        let property = property.cast::<hp2_abi::engine::generated::UProperty>();
        unsafe {
            match link {
                L::VmVariableArrayCast => {
                    if self.access.record_kind(property.cast()).ok()
                        == Some(crate::core_class_specs::NativeRecordKind::ArrayProperty)
                    {
                        property.cast()
                    } else {
                        std::ptr::null_mut()
                    }
                }
                L::VmVariableInner => {
                    (*property.cast::<hp2_abi::engine::generated::UFixedArrayProperty>()).inner
                }
                L::VmVariableConstructor => {
                    (*property.cast::<hp2_abi::engine::generated::UStruct>()).constructor_link
                }
                L::VmVariableConstructorNext => (*property).constructor_link_next,
            }
        }
    }

    fn dispatch(&self, frame: *mut c_void, object: *mut c_void, opcode: u8) -> RuntimeResult<()> {
        self.vm.dispatch_operand(opcode, object, frame.cast(), std::ptr::null_mut())
    }

    fn opcode_offset(&self, frame: *mut c_void) -> RuntimeResult<i32> {
        let frame = frame.cast::<hp2_abi::engine::generated::FFrame>();
        let node = unsafe { (*frame).node.cast::<hp2_abi::engine::generated::UStruct>() };
        let base = unsafe { (*node).script.data.cast::<u8>() };
        let code = unsafe { (*frame).code };
        if base.is_null() || code.is_null() {
            return Err(RuntimeError::new("Core VM frame has no script cursor"));
        }
        Ok(unsafe { code.offset_from(base) as i32 })
    }

    fn trace(
        &self,
        _: *mut c_void,
        _: *mut c_void,
        _: crate::vm_variable::Hp2VmVariableOp,
        _: i32,
    ) -> RuntimeResult<()> {
        Ok(())
    }

    fn copy(
        &self,
        property: *mut c_void,
        destination: *mut c_void,
        source: *mut u8,
        mode: crate::vm_variable::Hp2VmVariableCopy,
    ) -> RuntimeResult<()> {
        self.access.publish_interpreted_state_cursor(self.frame);
        use crate::property_value::Hp2ValueOperation as V;
        let operation = match mode {
            crate::vm_variable::Hp2VmVariableCopy::VmVariableCopySingle => V::ValueCopySingle,
            crate::vm_variable::Hp2VmVariableCopy::VmVariableCopyComplete
            | crate::vm_variable::Hp2VmVariableCopy::VmVariableCopyMember => V::ValueCopyComplete,
        };
        if self.access.is_discarded_state_result(self.frame, destination) {
            let element = matches!(mode, crate::vm_variable::Hp2VmVariableCopy::VmVariableCopySingle);
            unsafe {
                crate::script_discard::with_property(self.access, property.cast(), element, |destination| {
                    self.access
                        .property_value(operation, property.cast(), destination, source.cast(), 0, None)
                        .map(|_| ())
                })?;
            }
        } else {
            unsafe {
                self.access.property_value(
                    operation,
                    property.cast(),
                    destination,
                    source.cast(),
                    0,
                    None,
                )?;
            }
        }
        Ok(())
    }

    fn warning(
        &self,
        frame: *mut c_void,
        warning: crate::vm_variable::Hp2VmVariableWarning,
        a: i32,
        b: i32,
    ) -> RuntimeResult<()> {
        self.access.publish_interpreted_state_cursor(frame.cast());
        use crate::vm_variable::Hp2VmVariableWarning as W;
        let mut text: Vec<u32> = match warning {
            W::VmVariableNullClass => "Accessed null class context",
            W::VmVariableNullContext => "Accessed None: ",
            W::VmVariableBounds => "Accessed array out of bounds (",
            W::VmVariableNullAssignment => "Attempt to assigned variable through None",
        }
        .chars()
        .map(u32::from)
        .collect();
        if matches!(warning, W::VmVariableNullContext) {
            text.extend(self.access.recorded_lvalue_text(self.lvalues)?);
        } else if matches!(warning, W::VmVariableBounds) {
            text.extend(formatted_vm_number(|buffer| crate::ansi::format_int(a, buffer)));
            text.push(u32::from(b'/'));
            text.extend(formatted_vm_number(|buffer| crate::ansi::format_int(b, buffer)));
            text.push(u32::from(b')'));
        }
        let event = if matches!(warning, W::VmVariableNullAssignment) { "ScriptWarning" } else { "Log" };
        log_frame(self.access, frame.cast(), event, &text)
    }

    fn context_result_size(
        &self,
        frame: *mut c_void,
        object: *mut c_void,
        receiver_code: *mut u8,
        result_code: *mut u8,
        class_context: bool,
        _: u8,
    ) -> RuntimeResult<usize> {
        // SAFETY: the variable owner supplies its active frame and operand
        // cursors. The query reads canonical metadata without executing code.
        unsafe {
            context::result_size(
                self.access,
                frame.cast(),
                object.cast(),
                receiver_code,
                result_code,
                class_context,
            )
        }
    }

    fn skip_null_iterator(&self, frame: *mut c_void, result_code: *mut u8) -> RuntimeResult<()> {
        // SAFETY: the variable kernel retains this canonical frame and the
        // skipped expression cursor; the metadata query executes no callbacks.
        unsafe { context::skip_null_iterator(self.access, frame.cast(), result_code) }
    }

    fn default_address(&self, object: *mut c_void, offset: i32) -> RuntimeResult<*mut u8> {
        self.access.publish_interpreted_state_cursor(self.frame);
        if offset < 0 {
            return Err(RuntimeError::new("Negative class-default property offset"));
        }
        let class = unsafe { (*object.cast::<UObject>()).class.cast::<hp2_abi::engine::generated::UClass>() };
        let defaults = unsafe { self.access.default_object(class)? };
        Ok(defaults.cast::<u8>().wrapping_add(offset as usize))
    }

    fn default_object(&self, class: *mut c_void) -> RuntimeResult<*mut c_void> {
        self.access.publish_interpreted_state_cursor(self.frame);
        unsafe { self.access.default_object(class.cast()) }.map(|object| object.cast())
    }

    fn array_num(&self, array: *mut c_void) -> i32 {
        unsafe { (*array.cast::<hp2_abi::engine::generated::TArrayRaw>()).num }
    }

    fn array_data(&self, array: *mut c_void) -> *mut u8 {
        unsafe { (*array.cast::<hp2_abi::engine::generated::TArrayRaw>()).data.cast() }
    }

    fn array_add(&self, array: *mut c_void, element_size: i32, count: i32) -> RuntimeResult<()> {
        if element_size <= 0 || count < 0 {
            return Err(RuntimeError::new("Invalid dynamic array growth"));
        }
        let slots = unsafe { crate::vm_string::slots(array.cast()) };
        let arrays = array_allocator();
        unsafe {
            crate::array_storage::add(slots, count, element_size, c"CoreVmArray".as_ptr().cast(), arrays)
        }
        .map(|_| ())
        .map_err(array_error)
    }

    fn struct_outer(&self, property: *mut c_void) -> RuntimeResult<*mut c_void> {
        use crate::core_class_specs::NativeRecordKind as K;
        let structure = unsafe { (*property.cast::<UObject>()).outer };
        if structure.is_null()
            || !matches!(
                unsafe { self.access.record_kind(structure.cast())? },
                K::Struct | K::Class | K::State | K::Function,
            )
        {
            Err(RuntimeError::new("Struct member owner is not UStruct"))
        } else {
            Ok(structure)
        }
    }

    fn struct_member_parent(
        &self,
        execution: &crate::vm_variable::Hp2VmVariableExecution,
        property: *mut c_void,
    ) -> RuntimeResult<*mut c_void> {
        let declaring = self.struct_outer(property)?;
        let offset = self.opcode_offset(execution.frame)?;
        // SAFETY: execute_with holds this frame, the receiver, and the linked script.
        let script = unsafe {
            ptr::addr_of!((*(*self.frame).node.cast::<hp2_abi::engine::generated::UStruct>()).script)
                .read_unaligned()
        };
        if script.data.is_null() || script.num <= 0 {
            return Err(RuntimeError::new("Struct member parent has no script storage"));
        }
        // SAFETY: The VM's frame retains the canonical operand stream. Metadata
        // lookup does not execute the parent or any of its callbacks.
        let bytes = unsafe { std::slice::from_raw_parts(script.data.cast(), script.num as usize) };
        unsafe {
            context::member_parent(self.access, bytes, offset, execution.object.cast(), declaring.cast())
        }
        .map(|structure| structure.cast())
    }

    fn with_scratch(
        &self,
        _: &crate::vm_variable::Hp2VmVariableExecution,
        _: crate::vm_variable::Hp2VmVariableOp,
        _: *mut c_void,
        _: *mut c_void,
        size: usize,
        second_size: usize,
        _: *mut c_void,
        run: &mut dyn FnMut(*mut u8, *mut u8) -> RuntimeResult<()>,
    ) -> RuntimeResult<()> {
        let first_layout = std::alloc::Layout::from_size_align(size.max(1), 16)
            .map_err(|_| RuntimeError::new("Invalid Core VM scratch layout"))?;
        let second_layout = std::alloc::Layout::from_size_align(second_size.max(1), 16)
            .map_err(|_| RuntimeError::new("Invalid Core VM scratch layout"))?;
        let first = std::ptr::NonNull::new(unsafe { std::alloc::alloc(first_layout) })
            .ok_or_else(|| RuntimeError::new("Unable to allocate Core VM scratch"))?;
        let Some(second) = std::ptr::NonNull::new(unsafe { std::alloc::alloc(second_layout) }) else {
            unsafe { std::alloc::dealloc(first.as_ptr(), first_layout) };
            return Err(RuntimeError::new("Unable to allocate Core VM scratch"));
        };
        unsafe {
            first.as_ptr().write_bytes(0, first_layout.size());
            second.as_ptr().write_bytes(0, second_layout.size());
        }
        let result = run(first.as_ptr(), second.as_ptr());
        unsafe {
            std::alloc::dealloc(second.as_ptr(), second_layout);
            std::alloc::dealloc(first.as_ptr(), first_layout);
        }
        result
    }

    fn destroy(&self, property: *mut c_void, address: *mut u8) -> RuntimeResult<()> {
        self.access.publish_interpreted_state_cursor(self.frame);
        unsafe {
            self.access.property_value(
                crate::property_value::Hp2ValueOperation::ValueDestroy,
                property.cast(),
                address.cast(),
                std::ptr::null_mut(),
                0,
                None,
            )?;
        }
        Ok(())
    }

    fn compare(&self, structure: *mut c_void, first: *mut u8, second: *mut u8) -> RuntimeResult<u32> {
        self.access.publish_interpreted_state_cursor(self.frame);
        let equal = unsafe {
            self.access.property_value(
                crate::property_value::Hp2ValueOperation::ValueIdentical,
                structure.cast(),
                first.cast(),
                second.cast(),
                0,
                None,
            )?
        };
        Ok(equal as u32)
    }

    fn invalid_bool(&self) -> RuntimeResult<()> {
        self.access.publish_interpreted_state_cursor(self.frame);
        self.access.emit_warning(&"Invalid bool property value".chars().map(u32::from).collect::<Vec<_>>())
    }

    fn assignment_sink(&self) -> (*mut u8, usize) {
        (self.assignment_sink, 16)
    }
}

#[cfg(any(test, feature = "script-reference"))]
fn variable_operation(operation: crate::vm_owner::VmPropertyOp) -> crate::vm_variable::Hp2VmVariableOp {
    use crate::vm_owner::VmPropertyOp as P;
    use crate::vm_variable::Hp2VmVariableOp as V;
    match operation {
        P::LocalVariable => V::VmVariableLocal,
        P::InstanceVariable => V::VmVariableInstance,
        P::DefaultVariable => V::VmVariableDefault,
        P::ClassContext => V::VmVariableClassContext,
        P::ArrayElement => V::VmVariableArrayElement,
        P::DynamicArrayElement => V::VmVariableDynArrayElement,
        P::DynamicArrayCount => V::VmVariableDynArrayCount,
        P::BoolVariable => V::VmVariableBool,
        P::StructMember => V::VmVariableStructMember,
        P::NativeParameter => V::VmVariableNativeParm,
        P::Let => V::VmVariableLet,
        P::LetBool => V::VmVariableLetBool,
        P::SelfObject => V::VmVariableSelf,
        P::Context => V::VmVariableContext,
        P::StructEqual => V::VmVariableStructCmpEq,
        P::StructNotEqual => V::VmVariableStructCmpNe,
    }
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_property<H: VmHost>(
    access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    assignment_sink: &std::cell::UnsafeCell<[u8; 16]>,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmPropertyOp,
    object: *mut c_void,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    execute_property_with(
        access,
        lvalues,
        assignment_sink,
        vm,
        operation,
        object,
        frame,
        result,
        &mut |frame, object, result| {
            // SAFETY: the canonical variable owner supplies a live operand.
            unsafe {
                crate::vm_frame::step_with(frame.cast(), object, result, |opcode, object, frame, result| {
                    vm.dispatch_operand(opcode, object, frame, result)
                })
            }
        },
    )
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_property_with<H: VmHost>(
    access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    assignment_sink: &std::cell::UnsafeCell<[u8; 16]>,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmPropertyOp,
    object: *mut c_void,
    frame: *mut FFrame,
    result: *mut c_void,
    step: &mut impl FnMut(*mut c_void, *mut c_void, *mut c_void) -> RuntimeResult<()>,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    let storage =
        DirectVariableStorage { access, frame, lvalues, assignment_sink: assignment_sink.get().cast(), vm };
    let execution = crate::vm_variable::Hp2VmVariableExecution {
        frame: frame.cast(),
        object,
        code: unsafe { std::ptr::addr_of_mut!((*frame).code) },
        property: lvalues.property_slot().cast(),
        address: lvalues.address_slot(),
    };
    unsafe {
        crate::vm_variable::execute_with(variable_operation(operation), &execution, result, &storage, step)?;
    }
    Ok(crate::vm_owner::StepControl::Continue)
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_call<H: VmHost>(
    access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmCallOp,
    object: *mut c_void,
    frame: *mut FFrame,
    result: *mut c_void,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    execute_call_with(
        access,
        lvalues,
        vm,
        operation,
        object,
        frame,
        result,
        &|vm, _function, parent, _property, destination| {
            // SAFETY: the canonical call owner supplies its current argument.
            unsafe { vm.step_argument(parent, destination) }
        },
    )
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_call_with<H: VmHost>(
    access: CoreAccess<'_>,
    lvalues: &crate::vm_variable::EngineLvalueStorage,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmCallOp,
    object: *mut c_void,
    frame: *mut FFrame,
    result: *mut c_void,
    evaluate: &impl Fn(
        &VmExecutor<'_, H>,
        *mut UFunction,
        *mut FFrame,
        *mut hp2_abi::engine::generated::UProperty,
        *mut c_void,
    ) -> RuntimeResult<()>,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    use crate::vm_owner::{StepControl, VmCallOp};
    let (function, reference) = unsafe {
        match operation {
            VmCallOp::Virtual => {
                let name = crate::vm_bytecode::read::<i32>(std::ptr::addr_of_mut!((*frame).code));
                vm.host().publish_frame_cursor(frame);
                (access.find_object_function_by_name(object.cast(), name, false)?, name)
            }
            VmCallOp::Final => {
                let index = crate::vm_bytecode::read::<i32>(std::ptr::addr_of_mut!((*frame).code));
                vm.host().publish_frame_cursor(frame);
                (access.object_at(index).cast::<UFunction>(), index)
            }
            VmCallOp::Global => {
                let name = crate::vm_bytecode::read::<i32>(std::ptr::addr_of_mut!((*frame).code));
                vm.host().publish_frame_cursor(frame);
                (access.find_object_function_by_name(object.cast(), name, true)?, name)
            }
            // Source execIterator is only a marker. Its following native expression
            // evaluates arguments once and owns PRE_ITERATOR/POST_ITERATOR control.
            VmCallOp::Iterator => return Ok(StepControl::Continue),
        }
    };
    if !function.is_null() {
        unsafe {
            redirect_script_function(access, object.cast(), function)?;
        }
        if crate::debug_trace::enabled() {
            crate::debug_trace::vm_call(access, object, function.cast());
        }
    }
    if function.is_null() {
        let mut message: Vec<u32> = "Core VM function lookup failed: ".chars().map(u32::from).collect();
        message.extend(object_path_text(vm, object.cast())?);
        message.extend(" -> ".chars().map(u32::from));
        if matches!(operation, VmCallOp::Final) {
            message.extend(format!("object index {reference}").chars().map(u32::from));
        } else {
            message.extend(vm.host().name_text(reference)?);
        }
        return Err(RuntimeError::from_utf32(message));
    }
    call_function(access, lvalues, vm, object, function, frame, result, evaluate)?;
    Ok(StepControl::Continue)
}
