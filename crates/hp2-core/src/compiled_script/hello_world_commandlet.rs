//! Frozen retail HelloWorldCommandlet behavior.

use super::generated_accessors::{
    FIELD_CORE_HELLOWORLDCOMMANDLET_INTPARM_2C365FB28614_OFFSET,
    FIELD_CORE_HELLOWORLDCOMMANDLET_STRPARM_B3A235E738BA_OFFSET,
};
use crate::core_access::{CoreAccess, RuntimeResult};
use crate::name_owner::FindName;
use crate::script_call::{CallValue, NativeCall};
use hp2_abi::engine::generated::{TArrayRaw, UFunction, UObject};

pub(super) fn literal(text: &[crate::ansi::Tchar]) -> &[u32] {
    // SAFETY: every supported TCHAR is a 32-bit integer with u32 alignment;
    // this immutable view preserves its code-unit bits and the input lifetime.
    unsafe { std::slice::from_raw_parts(text.as_ptr().cast(), text.len()) }
}

pub(super) fn message(prefix: &[crate::ansi::Tchar], suffix_capacity: usize) -> Vec<u32> {
    let mut text = Vec::with_capacity(prefix.len() + suffix_capacity);
    text.extend_from_slice(literal(prefix));
    text
}

pub(super) fn append_number(
    text: &mut Vec<u32>,
    format: impl FnOnce(&mut [std::mem::MaybeUninit<crate::ansi::Tchar>; 512]),
) {
    let mut buffer = [std::mem::MaybeUninit::uninit(); 512];
    format(&mut buffer);
    // Append directly to the final message instead of allocating another string.
    for item in &buffer {
        // SAFETY: the engine formatter writes a terminated string.
        let unit = unsafe { item.assume_init() };
        if unit == 0 {
            break;
        }
        text.push(unit as u32);
    }
}

/// # Safety
/// The unaligned FString and its code units must stay live and immutable for the
/// returned borrow. Consume it before any callback that could replace its storage.
pub(super) unsafe fn string_value<'a>(address: *const TArrayRaw) -> &'a [u32] {
    // SAFETY: the caller supplies a live initialized, potentially packed FString.
    let value = unsafe { address.read_unaligned() };
    if value.num <= 0 || value.data.is_null() {
        return &[];
    }
    // SAFETY: the initialized FString owns num readable TCHARs.
    let units = unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) };
    &units[..units.iter().position(|unit| *unit == 0).unwrap_or(units.len())]
}

pub(super) fn log(access: CoreAccess<'_>, text: &[u32]) -> RuntimeResult<()> {
    let category = access.intern_str("ScriptLog", FindName::Find)?;
    if access.name_suppressed(category) {
        return Ok(());
    }
    access.emit_log(category, text)
}

/// Executes the frozen retail HelloWorldCommandlet.Main.
///
/// # Safety
/// The caller supplies a live receiver and the validated retail call layout.
pub unsafe fn main(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    log(access, literal(&const { crate::ansi::wide(b"Hello, world!") }))?;
    let params = unsafe { string_value(call.value_address(CallValue::Argument(0), 0)?.address.cast()) };
    if !params.is_empty() {
        let mut text = message(&const { crate::ansi::wide(b"Command line parameters=") }, params.len());
        text.extend_from_slice(params);
        log(access, &text)?;
    }
    // SAFETY: the binding validated this receiver field against the retail layout.
    let value = unsafe {
        receiver
            .cast::<u8>()
            .add(FIELD_CORE_HELLOWORLDCOMMANDLET_INTPARM_2C365FB28614_OFFSET)
            .cast::<i32>()
            .read_unaligned()
    };
    if value != 0 {
        let mut text = message(&const { crate::ansi::wide(b"You specified intparm=") }, 11);
        append_number(&mut text, |buffer| crate::ansi::format_int(value, buffer));
        log(access, &text)?;
    }
    // SAFETY: the binding validated this receiver FString against the retail layout.
    let text = unsafe {
        string_value(
            receiver.cast::<u8>().add(FIELD_CORE_HELLOWORLDCOMMANDLET_STRPARM_B3A235E738BA_OFFSET).cast(),
        )
    };
    if !text.is_empty() {
        let mut output = message(&const { crate::ansi::wide(b"You specified strparm=") }, text.len());
        output.extend_from_slice(text);
        log(access, &output)?;
    }
    Ok(())
}
