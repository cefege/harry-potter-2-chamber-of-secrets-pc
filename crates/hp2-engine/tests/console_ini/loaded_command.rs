//! Loaded native ConsoleCommand through the existing native-host VM boundary.
//!
//! The argument thunk belongs to a published native class, not a fabricated
//! script UFunction. The callee remains the genuine loaded Engine export under
//! the default frozen authority. This does not qualify a frame-free native port.
use hp2_abi::engine::generated::{FFrame, TArrayRaw, UFunction, UObject};
use hp2_core::{core_access::CoreAccess, name_owner::FindName};
use std::ptr;

pub(super) unsafe fn real_console(access: CoreAccess<'_>, object: *mut UObject, command: &str) -> String {
    let class = access.native_class("Engine.PlayerPawn").unwrap();
    let name = access.intern_str("ConsoleCommand", FindName::Find).unwrap();
    // SAFETY: the owner retains the published class and its loaded fields.
    let function =
        unsafe { access.find_field(class.cast(), name, access.native_class("Core.Function").unwrap()) }
            .cast::<UFunction>();
    assert!(!function.is_null(), "loaded Engine.PlayerPawn.ConsoleCommand");
    let mut code = vec![0x1c];
    // SAFETY: find_field returned the live canonical function export.
    code.extend(unsafe { (*function.cast::<UObject>()).index }.to_le_bytes());
    code.extend(super::string_arg(command));
    code.push(0x16);
    let mut result = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
    let mut frame = FFrame {
        node: class.cast(),
        object: object.cast(),
        code: code.as_mut_ptr(),
        locals: ptr::null_mut(),
        parent: ptr::null_mut(),
    };
    // SAFETY: this is a native-host argument thunk with a published native
    // class node. The VM authenticates the original loaded callee separately;
    // its argument code, receiver and FString result remain live for the call.
    let operation = unsafe { access.execute_script_frame_step(&raw mut frame, (&raw mut result).cast()) };
    // SAFETY: the native adapter initializes this owned FString header.
    let text =
        unsafe { hp2_core::native_text::code_units(hp2_core::native_text::fstring_units(&raw const result)) }
            .iter()
            .map(|&unit| char::from_u32(unit).expect("valid native FString scalar"))
            .collect();
    // SAFETY: only this local header owns the result allocation.
    unsafe { access.destroy_owned_fstring(&raw mut result) }.unwrap();
    operation.unwrap();
    text
}
