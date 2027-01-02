//! Frame-free script diagnostic formatting and output.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::name_owner::FindName;
use hp2_abi::engine::generated::{UObject, UStruct};

impl CoreAccess<'_> {
    /// Emits a script diagnostic with the legacy Logf payload limit.
    ///
    /// # Safety
    /// Unless the input category is suppressed, receiver and node must be live canonical objects owned by this Core runtime.
    pub unsafe fn log_script(
        self,
        receiver: *mut UObject,
        node: *mut UStruct,
        offset: u32,
        event: &str,
        text: &[u32],
    ) -> RuntimeResult<()> {
        unsafe {
            self.log_script_message(receiver, node, offset, event, if text.len() < 4096 { text } else { &[] })
        }
    }

    /// Emits a script diagnostic without the intermediate Logf payload limit.
    ///
    /// # Safety
    /// Unless the input category is suppressed, receiver and node must be live canonical objects owned by this Core runtime.
    pub unsafe fn log_script_message(
        self,
        receiver: *mut UObject,
        node: *mut UStruct,
        offset: u32,
        event: &str,
        text: &[u32],
    ) -> RuntimeResult<()> {
        log_with_context(self, event, text, || (receiver, node, offset))
    }
}

pub(crate) fn log_with_context(
    access: CoreAccess<'_>,
    event: &str,
    text: &[u32],
    context: impl FnOnce() -> (*mut UObject, *mut UStruct, u32),
) -> RuntimeResult<()> {
    let input = access.intern_str(event, FindName::Find)?;
    if access.name_suppressed(input) {
        return Ok(());
    }
    let (object, node, offset) = context();
    let mut message = crate::core_lifetime::object_full_name(access, object)?;
    message.extend(" (".chars().map(u32::from));
    message.extend(crate::core_lifetime::object_full_name(access, node.cast())?);
    message.push(u32::from(b':'));
    let digits = (32 - offset.leading_zeros()).div_ceil(4).max(4);
    for digit in (0..digits).rev() {
        message.push(u32::from(b"0123456789ABCDEF"[((offset >> (digit * 4)) & 15) as usize]));
    }
    message.extend(") ".chars().map(u32::from));
    message.extend_from_slice(text);
    if message.len() >= 4096 {
        message.clear();
    }
    if event == "Critical" || access.is_strict() {
        return Err(RuntimeError::from_utf32(message));
    }
    let category = access.intern_str("ScriptWarning", FindName::Find)?;
    if access.name_suppressed(category) { Ok(()) } else { access.emit_log(category, &message) }
}

#[cfg(test)]
#[path = "script_diagnostics_tests.rs"]
mod tests;
