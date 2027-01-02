//! Validation of saved offsets against the original runtime expression grammar.

use std::{cell::Cell, ptr};

use hp2_abi::engine::generated::UStruct;

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::expression_archive::{self, ExpressionOps, Hp2ExprOperand, token};

// Bound the validation walk independently of callback/call recursion.
const MAX_EXPRESSION_DEPTH: usize = 256;

struct Boundaries<'a> {
    script: &'a [u8],
    position: Cell<i32>,
    depth: Cell<usize>,
    target: i32,
    found: Cell<bool>,
}

impl Boundaries<'_> {
    fn operand(&self, offset: i32, width: usize) -> RuntimeResult<&[u8]> {
        let start = usize::try_from(offset).map_err(|_| RuntimeError::new("Negative script offset"))?;
        let end = start.checked_add(width).ok_or_else(|| RuntimeError::new("Script offset overflow"))?;
        self.script.get(start..end).ok_or_else(|| RuntimeError::new("Script operand outside bytecode"))
    }
}

impl ExpressionOps for Boundaries<'_> {
    type Error = RuntimeError;

    unsafe fn transfer(&self, code: *mut i32, kind: Hp2ExprOperand) -> RuntimeResult<bool> {
        use Hp2ExprOperand::*;
        let offset = unsafe { code.read() };
        let width = match kind {
            ExprByte => 1,
            ExprWord => 2,
            _ => 4,
        };
        let bytes = self.operand(offset, width)?;
        let none = kind == ExprName && bytes == [0, 0, 0, 0];
        let next =
            offset.checked_add(width as i32).ok_or_else(|| RuntimeError::new("Script offset overflow"))?;
        unsafe {
            code.write(next);
        }
        self.position.set(next);
        Ok(none)
    }

    unsafe fn read_script(&self, offset: i32, width: i32) -> RuntimeResult<u32> {
        let width = usize::try_from(width).map_err(|_| RuntimeError::new("Invalid script operand width"))?;
        let bytes = self.operand(offset, width)?;
        match width {
            1 => Ok(u32::from(bytes[0])),
            2 => Ok(u32::from(u16::from_ne_bytes([bytes[0], bytes[1]]))),
            4 => Ok(u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            _ => Err(RuntimeError::new("Invalid script operand width")),
        }
    }

    fn version(&self) -> i32 {
        79
    }
    fn tell(&self) -> RuntimeResult<i32> {
        Ok(self.position.get())
    }
    fn seek(&self, position: i32) -> RuntimeResult<()> {
        self.position.set(position);
        Ok(())
    }
    fn teleporter(&self) -> RuntimeResult<bool> {
        Ok(false)
    }
    fn scope<F: FnMut() -> RuntimeResult<u8>>(&self, mut body: F) -> RuntimeResult<u8> {
        let depth = self.depth.get();
        if depth >= MAX_EXPRESSION_DEPTH {
            return Err(RuntimeError::new("Script expression nesting too deep"));
        }
        self.depth.set(depth + 1);
        let result = body();
        self.depth.set(depth);
        result
    }
    fn expression_entry(&self, offset: i32, opcode: u8) -> RuntimeResult<()> {
        if offset == self.target && opcode != token::LABEL_TABLE {
            self.found.set(true);
        }
        Ok(())
    }
    fn debug_lookahead<F: FnOnce() -> RuntimeResult<i32>>(&self, body: F) -> RuntimeResult<i32> {
        let position = self.position.get() as usize;
        match self.script.get(position..) {
            None | Some([]) => Ok(-1),
            Some([token::DEBUG_INFO, ..]) if self.script.len() - position < 5 => Ok(-1),
            Some(_) => body(),
        }
    }
    fn check_alignment(&self, code: i32) -> RuntimeResult<()> {
        if code & 3 == 0 { Ok(()) } else { Err(RuntimeError::new("Unaligned script label table")) }
    }
    fn bad_token(&self, _: u8) -> RuntimeResult<()> {
        Err(RuntimeError::new("Invalid script expression token"))
    }
}

fn is_boundary(script: &[u8], target: i32) -> RuntimeResult<bool> {
    if target < 0 || target as usize >= script.len() {
        return Ok(false);
    }
    let scan =
        Boundaries { script, position: Cell::new(0), depth: Cell::new(0), target, found: Cell::new(false) };
    let mut cursor = 0;
    while cursor <= target {
        let start = cursor;
        // SAFETY: all reads are bounded by the adapter, and the cursor is local.
        unsafe {
            expression_archive::scan_runtime_with(&raw mut cursor, &scan)?;
        }
        if cursor <= start {
            return Err(RuntimeError::new("Script boundary validation did not advance"));
        }
        if scan.found.get() {
            return Ok(true);
        }
    }
    Ok(false)
}

impl CoreAccess<'_> {
    /// # Safety
    /// `node` is live canonical UStruct metadata and its script remains stable during the scan.
    pub(crate) unsafe fn validate_state_resume_offset(
        self,
        node: *mut UStruct,
        offset: i32,
    ) -> RuntimeResult<()> {
        let valid = if node.is_null() {
            false
        } else {
            // SAFETY: the caller supplies a live actual UStruct, including for UState subclasses.
            let script = unsafe { ptr::addr_of!((*node).script).read_unaligned() };
            if script.data.is_null() || script.num <= 0 || script.max < script.num {
                false
            } else {
                // SAFETY: the live array contains `num` initialized script bytes.
                let bytes =
                    unsafe { std::slice::from_raw_parts(script.data.cast::<u8>(), script.num as usize) };
                is_boundary(bytes, offset).map_err(|error| {
                    error.with_context(&format!("validating state resume at original offset {offset}"))
                })?
            }
        };
        if valid {
            Ok(())
        } else {
            Err(RuntimeError::new(&format!(
                "State frame resume points inside script operand data at original offset {offset}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use token::*;

    #[test]
    fn state_resume_boundary_rejects_operands_and_accepts_nested_tokens() {
        // Context header contains the real retail operand bytes 06 00 04.
        let script = [
            CONTEXT,
            SELF,
            0x06,
            0x00,
            0x04,
            FINAL_FUNCTION,
            0x06,
            0x00,
            0x04,
            0x00,
            STRING_CONST,
            0x06,
            0x04,
            0x00,
            INT_CONST,
            0x06,
            0x04,
            0x17,
            0x00,
            END_FUNCTION_PARMS,
            STOP,
        ];
        for offset in [0, 1, 5, 10, 14, 19, 20] {
            assert!(is_boundary(&script, offset).unwrap(), "expected boundary {offset}");
        }
        for offset in [2, 3, 4, 6, 7, 8, 9, 11, 12, 13, 15, 16, 17, 18] {
            assert!(!is_boundary(&script, offset).unwrap(), "operand {offset} accepted");
        }
    }

    #[test]
    fn state_resume_boundary_handles_control_labels_and_debug() {
        let script = [
            JUMP,
            0x06,
            0x00,
            LABEL_TABLE,
            1,
            0,
            0,
            0,
            0x06,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            FIRST_NATIVE,
            END_FUNCTION_PARMS,
            DEBUG_INFO,
            100,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            STOP,
        ];
        for offset in [0, 20, 21, 22, 36] {
            assert!(is_boundary(&script, offset).unwrap(), "expected boundary {offset}");
        }
        for offset in 1..20 {
            assert!(!is_boundary(&script, offset).unwrap(), "metadata {offset} accepted");
        }
        for offset in 23..36 {
            assert!(!is_boundary(&script, offset).unwrap(), "debug data {offset} accepted");
        }
    }

    #[test]
    fn state_resume_boundary_accepts_bool_skip_and_latent_continuations() {
        let script = [
            BOOL_VARIABLE,
            LOCAL_VARIABLE,
            0x06,
            0x00,
            0x04,
            0x17,
            SKIP,
            0x06,
            0x00,
            TRUE,
            FIRST_NATIVE,
            END_FUNCTION_PARMS,
            STOP,
        ];
        for offset in [0, 1, 6, 9, 10, 11, 12] {
            assert!(is_boundary(&script, offset).unwrap(), "expected boundary {offset}");
        }
        for offset in [2, 3, 4, 5, 7, 8] {
            assert!(!is_boundary(&script, offset).unwrap(), "operand {offset} accepted");
        }
    }

    #[test]
    fn state_resume_boundary_bounds_truncated_inputs() {
        assert!(is_boundary(&[INT_CONST, STOP], 0).is_err());
        assert!(is_boundary(&[STRING_CONST, STOP], 1).is_err());
        assert!(is_boundary(&[FIRST_NATIVE], 0).is_err());
        assert!(is_boundary(&[LABEL_TABLE], 0).is_err());
        assert!(is_boundary(&[FIRST_NATIVE, END_FUNCTION_PARMS, DEBUG_INFO], 2).is_err());
        assert!(!is_boundary(&[], 0).unwrap());
        assert!(!is_boundary(&[STOP], -1).unwrap());
        assert!(!is_boundary(&[STOP], 1).unwrap());
        assert!(is_boundary(&[FIRST_NATIVE, END_FUNCTION_PARMS], 0).unwrap());
        assert!(is_boundary(&[FIRST_NATIVE, END_FUNCTION_PARMS], 1).unwrap());
    }
}
