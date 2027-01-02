//! System, string-switch and flow-control opcodes and event boundaries.

use super::*;

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_system<H: VmHost>(
    access: CoreAccess<'_>,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmSystemOp,
    _native_slot: u32,
    object: *mut c_void,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    use crate::vm_owner::{StepControl, VmSystemOp as Op};
    match operation {
        Op::DynamicCast | Op::MetaCast => {
            let index = unsafe { crate::vm_bytecode::read::<i32>(std::ptr::addr_of_mut!((*frame).code)) };
            let class = vm.host().object_at(index)?;
            let mut candidate = std::ptr::null_mut::<UObject>();
            unsafe {
                vm.step_constructed_argument(frame, &raw mut candidate)?;
                crate::vm_convert::cast_with(
                    candidate.cast(),
                    class,
                    operation == Op::MetaCast,
                    result.cast(),
                    |object| {
                        Ok::<_, RuntimeError>(crate::object_model::is_a(
                            object,
                            access.native_class("Class")?.cast(),
                        ))
                    },
                )?;
            }
            vm.host().result_written(result);
        }
        Op::NewObject => {
            let index = unsafe { (*object.cast::<UObject>()).index };
            let mut outer = if index != -1 { object.cast::<UObject>() } else { std::ptr::null_mut() };
            let mut name = 0_i32;
            let mut flags = 0_u32;
            let mut class = std::ptr::null_mut::<hp2_abi::engine::generated::UClass>();
            unsafe {
                vm.step_constructed_argument(frame, &raw mut outer)?;
                vm.step_constructed_argument(frame, &raw mut name)?;
                vm.step_constructed_argument(frame, &raw mut flags)?;
                vm.step_constructed_argument(frame, &raw mut class)?;
            }
            let allowed = flags & 0x0070_4005;
            let forbidden = flags & !0x0070_4005;
            if forbidden != 0 {
                access.emit_warning(
                    &format!("new: Flags {forbidden:08X} not allowed")
                        .chars()
                        .map(u32::from)
                        .collect::<Vec<_>>(),
                )?;
            }
            if outer.is_null() {
                outer = access.transient_package();
            }
            if class.is_null() {
                unsafe {
                    result.cast::<*mut UObject>().write(std::ptr::null_mut());
                }
            } else {
                let instance =
                    unsafe { access.construct_object(class, outer, name, allowed, std::ptr::null_mut())? };
                unsafe {
                    result.cast::<*mut UObject>().write(instance);
                }
            }
            vm.host().result_written(result);
        }
        Op::NativeTableSlot(index) => {
            return Err(RuntimeError::new("Core VM native belongs to an unavailable engine class/package")
                .with_context(&index.to_string()));
        }
        Op::ResetConfig => {
            unsafe {
                vm.finish_arguments(frame)?;
            }
            unsafe {
                access.reset_config(object.cast())?;
            }
        }
    }
    Ok(StepControl::Continue)
}

#[cfg(any(test, feature = "script-reference"))]
fn execute_string_switch<H: VmHost>(
    vm: &VmExecutor<'_, H>,
    frame: *mut hp2_abi::engine::generated::FFrame,
) -> RuntimeResult<()> {
    use hp2_abi::engine::generated::TArrayRaw;
    let mut selector = TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 };
    let mut candidate = TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 };
    let cursor = unsafe { std::ptr::addr_of_mut!((*frame).code) };
    let outcome = (|| {
        vm.host().string_argument(vm, frame, &mut selector)?;
        loop {
            let token = unsafe { crate::vm_bytecode::read::<u8>(cursor) };
            if token != crate::expression_archive::token::CASE {
                return Err(RuntimeError::new("Expected EX_Case while executing Core switch"));
            }
            let target = unsafe { crate::vm_bytecode::read::<u16>(cursor) };
            if target == u16::MAX {
                return Ok(());
            }
            vm.host().string_argument(vm, frame, &mut candidate)?;
            let mut equal = 0;
            // FString::operator== uses appStricmp, unlike script's == string
            // native. Keep owning strings live for the shared CRT comparison.
            unsafe {
                crate::vm_string::scalar(
                    124,
                    crate::vm_string::view(&mut selector),
                    crate::vm_string::view(&mut candidate),
                    &mut equal,
                );
            }
            if equal != 0 {
                return Ok(());
            }
            let base = unsafe {
                (*(*frame).node.cast::<hp2_abi::engine::generated::UStruct>()).script.data.cast::<u8>()
            };
            if base.is_null() {
                return Err(RuntimeError::new("Core switch has no script base"));
            }
            unsafe {
                cursor.write(base.add(target as usize));
            }
        }
    })();
    let destroy_candidate = vm.host().release_string(&mut candidate);
    let destroy_selector = vm.host().release_string(&mut selector);
    outcome.and(destroy_candidate).and(destroy_selector)
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn execute_flow<H: VmHost>(
    access: CoreAccess<'_>,
    vm: &VmExecutor<'_, H>,
    operation: crate::vm_owner::VmFlowOp,
    object: *mut c_void,
    frame: *mut hp2_abi::engine::generated::FFrame,
    _result: *mut c_void,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    use crate::vm_owner::{StepControl, VmFlowOp as Op};
    let cursor = unsafe { std::ptr::addr_of_mut!((*frame).code) };
    match operation {
        Op::Jump => {
            let target = unsafe { crate::vm_bytecode::read::<u16>(cursor) };
            let base = unsafe {
                (*(*frame).node.cast::<hp2_abi::engine::generated::UStruct>()).script.data.cast::<u8>()
            };
            if base.is_null() {
                return Err(RuntimeError::new("Core VM jump has no script base"));
            }
            unsafe {
                cursor.write(base.add(target as usize));
            }
        }
        Op::JumpIfNot => {
            let target = unsafe { crate::vm_bytecode::read::<u16>(cursor) };
            let mut condition = 0_u32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut condition)?;
            }
            if condition == 0 {
                let base = unsafe {
                    (*(*frame).node.cast::<hp2_abi::engine::generated::UStruct>()).script.data.cast::<u8>()
                };
                if base.is_null() {
                    return Err(RuntimeError::new("Core VM branch has no script base"));
                }
                unsafe {
                    cursor.write(base.add(target as usize));
                }
            }
        }
        Op::Assert => {
            let line = unsafe { crate::vm_bytecode::read::<u16>(cursor) };
            let mut condition = 0_u32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut condition)?;
            }
            if condition == 0 {
                return Err(RuntimeError::new("Script assertion failed").with_context(&line.to_string()));
            }
        }
        Op::Case => {
            let target = unsafe { crate::vm_bytecode::read::<u16>(cursor) };
            if target != u16::MAX {
                let mut scratch =
                    hp2_abi::engine::generated::TArrayRaw { data: std::ptr::null_mut(), num: 0, max: 0 };
                let statement = unsafe {
                    InterpretedStateStatement::find(
                        access.script_runtime().interpreted_statement.get(),
                        frame,
                    )
                };
                unsafe {
                    InterpretedStateStatement::with_discarded_result(
                        statement,
                        (&raw mut scratch).cast(),
                        || vm.step_constructed_argument(frame, &raw mut scratch),
                    )?;
                }
            }
        }
        Op::GotoLabel => {
            let mut name = 0_i32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut name)?;
            }
            access.goto_label_or_warn(object.cast(), name)?;
        }
        Op::Switch => {
            let width = unsafe { crate::vm_bytecode::read::<u8>(cursor) } as usize;
            if width == 0 {
                execute_string_switch(vm, frame)?;
            } else {
                let mut selector = [0_u8; 256];
                unsafe {
                    vm.step_constructed_argument(frame, &raw mut selector)?;
                }
                loop {
                    let token = unsafe { crate::vm_bytecode::read::<u8>(cursor) };
                    if token != crate::expression_archive::token::CASE {
                        return Err(RuntimeError::new("Expected EX_Case while executing Core switch"));
                    }
                    let target = unsafe { crate::vm_bytecode::read::<u16>(cursor) };
                    if target == u16::MAX {
                        break;
                    }
                    let mut candidate = [0_u8; 256];
                    unsafe {
                        vm.step_constructed_argument(frame, &raw mut candidate)?;
                    }
                    if selector[..width] == candidate[..width] {
                        break;
                    }
                    let base = unsafe {
                        (*(*frame).node.cast::<hp2_abi::engine::generated::UStruct>())
                            .script
                            .data
                            .cast::<u8>()
                    };
                    if base.is_null() {
                        return Err(RuntimeError::new("Core switch has no script base"));
                    }
                    unsafe {
                        cursor.write(base.add(target as usize));
                    }
                }
            }
        }
        Op::DebugInfo => {
            let marker = unsafe { crate::vm_bytecode::read::<i32>(cursor) };
            if marker != 100 {
                unsafe {
                    crate::vm_bytecode::advance(cursor, -5);
                }
            } else {
                let line = unsafe { crate::vm_bytecode::read::<i32>(cursor) };
                let input = unsafe { crate::vm_bytecode::read::<i32>(cursor) };
                let mut text = Vec::new();
                loop {
                    let byte = unsafe { crate::vm_bytecode::read::<u8>(cursor) };
                    if byte == 0 {
                        break;
                    }
                    text.push(u32::from(byte));
                }
                vm.host().publish_frame_cursor(frame);
                // SAFETY: the VM executor invokes this synchronously with the live frame/object.
                unsafe {
                    access.vm_debug_info(object.cast(), frame, &text, line, input)?;
                }
            }
        }
    }
    let _ = object;
    Ok(StepControl::Continue)
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn event_boundary(
    access: CoreAccess<'_>,
    phase: crate::vm_owner::EventBoundary,
    _object: *mut c_void,
    _function: *mut UFunction,
    _frame: *mut hp2_abi::engine::generated::FFrame,
) -> RuntimeResult<()> {
    match phase {
        crate::vm_owner::EventBoundary::Enter => crate::script_runtime::begin_event(access),
        crate::vm_owner::EventBoundary::Exit => {
            crate::script_runtime::end_event(access);
            Ok(())
        }
    }
}
