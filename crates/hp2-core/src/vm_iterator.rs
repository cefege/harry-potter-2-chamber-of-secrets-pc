//! Source `PRE_ITERATOR`/`POST_ITERATOR` control, shared by native and canonical hosts.

use hp2_abi::engine::generated::FFrame;
use std::ffi::c_void;

/// Runs a native iterator after its argument terminator. Arguments are evaluated once;
/// the following word is the absolute script offset of `IteratorPop`.
///
/// `get_next` owns selection and exhaustion writes. Breaking preserves its last output.
/// Return/Stop remain unconsumed for the enclosing VM, including through nested iterators,
/// so a function return writes to the caller's result rather than this body's scratch.
///
/// # Safety
/// The frame, bytecode and callbacks remain live. `script_code` resolves the supplied
/// absolute script offset, and `step` executes one ordinary opcode using the scratch result.
/// `preempted` identifies a replaced state statement for this exact parser frame;
/// ordinary function iterators always return false.
/// Callbacks may reenter the VM but must not retain the frame or scratch pointer.
pub unsafe fn run<E>(
    frame: *mut FFrame,
    mut script_code: impl FnMut(i32) -> Result<*mut u8, E>,
    mut step: impl FnMut(*mut c_void) -> Result<(), E>,
    mut publish: impl FnMut(),
    mut get_next: impl FnMut() -> Result<bool, E>,
    mut preempted: impl FnMut() -> bool,
) -> Result<(), E> {
    unsafe {
        if preempted() {
            return Ok(());
        }
        let end_offset = crate::vm_bytecode::read::<u16>(&raw mut (*frame).code) as i32;
        let start = (*frame).code;
        // MAX_CONST_SIZE, with alignment sufficient for native result types.
        let mut scratch = [0_u128; std::mem::size_of::<crate::ansi::Tchar>()];
        let mut iterations = 0_u32;
        loop {
            publish();
            let selected = get_next()?;
            if preempted() {
                return Ok(());
            }
            if !selected {
                let after = script_code(end_offset + 1)?;
                (*frame).code = after;
                publish();
                // Exhaustion pops the iterator implicitly. The statement observer sees IteratorPop
                // with a successor only when the loop never ran (zero iterations).
                crate::vm_owner::observe_frame_statement(
                    frame,
                    script_code(end_offset)?,
                    (iterations == 0).then_some(after),
                );
                return Ok(());
            }
            iterations = iterations.saturating_add(1);
            loop {
                let code = (*frame).code;
                if code.is_null() {
                    return Ok(());
                }
                match code.read() {
                    0x04 | 0x08 => return Ok(()), // Return / Stop: enclosing VM owns control.
                    0x30 => {
                        // IteratorPop / break.
                        publish();
                        crate::vm_owner::observe_frame_statement(frame, code, None);
                        if preempted() {
                            return Ok(());
                        }
                        (*frame).code = code.add(1);
                        return Ok(());
                    }
                    0x31 => {
                        // IteratorNext.
                        publish();
                        crate::vm_owner::observe_frame_statement(frame, code, None);
                        if preempted() {
                            return Ok(());
                        }
                        (*frame).code = start;
                        break;
                    }
                    _ => {
                        let stepped = step(scratch.as_mut_ptr().cast());
                        publish();
                        crate::vm_owner::observe_frame_statement(
                            frame,
                            code,
                            if stepped.is_ok() { Some((*frame).code) } else { None },
                        );
                        stepped?;
                        if preempted() {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}
