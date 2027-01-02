//! Real frozen Vec metadata: source admission is independent of body selection.
use super::*;
use std::ffi::c_void;

// Inactive catalog canary. Engine is not loaded by this Core-only fixture.
unsafe fn unrelated_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    panic!("unrelated Engine catalog body must not execute");
}
static UNRELATED_CATALOG: &[ScriptBindingDescriptor] = &[ScriptBindingDescriptor {
    identity: "Engine.Actor.BeginPlay",
    package_sha256: [
        0xe6, 0xe8, 0xf3, 0xc3, 0xe6, 0xe3, 0x46, 0xbd, 0x53, 0x00, 0x8e, 0x89, 0xf1, 0x70, 0x6d, 0x7a, 0x47,
        0x19, 0x31, 0x7a, 0x34, 0xdd, 0xfb, 0x90, 0xd7, 0x30, 0x40, 0xab, 0xcf, 0x5f, 0xc2, 0x9c,
    ],
    body_sha256: [0; 32],
    signature: ScriptSignature {
        properties_size: 0,
        properties_align: 1,
        parms_size: 0,
        num_parms: 0,
        return_value_offset: u16::MAX,
        function_flags: 2050,
        fields: &[],
    },
    receiver_fields: &[],
    body: unrelated_body,
    entry: hp2_core::script_runtime::local_entry::<0, 1>,
}];

struct RestoreExport {
    function: *mut UFunction,
    linker: *mut c_void,
    row: i32,
    flags: u32,
    native: u16,
}
impl RestoreExport {
    unsafe fn capture(function: *mut UFunction) -> Self {
        // SAFETY: the fixture retains the complete canonical function.
        unsafe {
            Self {
                function,
                linker: (*function.cast::<UObject>())._linker.cast(),
                row: (*function.cast::<UObject>())._linker_index,
                flags: (*function).function_flags,
                native: (*function).i_native,
            }
        }
    }
}
impl Drop for RestoreExport {
    fn drop(&mut self) {
        // SAFETY: no collection occurs while the temporarily corrupted fields
        // are installed. Restore before owner teardown, including on assertion.
        unsafe {
            (*self.function.cast::<UObject>())._linker = self.linker.cast();
            (*self.function.cast::<UObject>())._linker_index = self.row;
            (*self.function).function_flags = self.flags;
            (*self.function).i_native = self.native;
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Entry {
    Event,
    Nested,
    Lowered,
}
const ENTRIES: [Entry; 3] = [Entry::Event, Entry::Nested, Entry::Lowered];

unsafe fn invoke(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    entry: Entry,
    parameters: &mut [u32; 6],
    result: &mut FVector,
    lowered_calls: &Cell<usize>,
) -> RuntimeResult<()> {
    let parameters = CallStorage { address: parameters.as_mut_ptr().cast(), len: 24 };
    let result_address = ptr::from_mut(result);
    // SAFETY: canonical Vec metadata and initialized, correctly aligned storage
    // remain live across this synchronous call; only source identity is faulted.
    unsafe {
        match entry {
            Entry::Event => {
                access.execute_event(object, function, parameters.address.cast(), result_address.cast())
            }
            Entry::Nested => {
                let mut call = NativeCall::new(
                    &SIGNATURE,
                    parameters,
                    Some(CallStorage { address: result_address.cast(), len: 12 }),
                    &[true; 3],
                    &[],
                )?;
                access.execute_script_function(object, function, &mut call)
            }
            Entry::Lowered => access.execute_lowered_script_function(
                object,
                function,
                parameters,
                result_address.cast(),
                || {
                    lowered_calls.set(lowered_calls.get() + 1);
                    let input = parameters.address.cast::<u32>();
                    result_address.write(vector([input.read(), input.add(1).read(), input.add(2).read()]));
                    Ok(())
                },
            ),
        }
    }
}

unsafe fn successful_controls(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    compiled: bool,
) {
    for entry in ENTRIES {
        reset();
        let input = [0x8000_0000, 0x3fc0_0000, 0xff7f_ffff];
        let mut parameters = [input[0], input[1], input[2], 0, 0, 0];
        let mut result = vector([11, 12, 13]);
        let lowered_calls = Cell::new(0);
        unsafe { invoke(access, object, function, entry, &mut parameters, &mut result, &lowered_calls) }
            .unwrap();
        assert_eq!(bits(result), input, "{entry:?}: admitted Vec must produce its real value");
        assert_eq!(BODY_CALLS.get(), usize::from(compiled));
        assert_eq!(lowered_calls.get(), usize::from(matches!(entry, Entry::Lowered) && !compiled));
    }
}

unsafe fn rejected_entries(access: CoreAccess<'_>, object: *mut UObject, function: *mut UFunction) {
    reset();
    for entry in ENTRIES {
        let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 7, 8, 9];
        let original = parameters;
        let mut result = vector([11, 12, 13]);
        let lowered_calls = Cell::new(0);
        let outcome =
            unsafe { invoke(access, object, function, entry, &mut parameters, &mut result, &lowered_calls) };
        assert!(outcome.is_err(), "{entry:?}: rejected source cannot enter a call");
        assert_eq!(parameters, original, "{entry:?}: rejection cannot publish parameter effects");
        assert_eq!(bits(result), [11, 12, 13]);
        assert_eq!(lowered_calls.get(), 0);
        assert_eq!(PRE_CALLS.get(), 0);
        assert_eq!(BODY_CALLS.get(), 0);
        assert!(
            TRACE.with(|trace| trace.borrow().is_empty()),
            "{entry:?}: rejection precedes admission observations"
        );
    }
}

#[test]
fn source_identity_precedes_cached_dispatch_hooks_and_lowered_entry() {
    for (name, catalog, compiled) in
        [("empty", &[][..], false), ("unrelated", UNRELATED_CATALOG, false), ("same", CATALOG, true)]
    {
        let (owner, object, function) = fixture(&format!("source-path-{name}"), catalog);
        let access = owner.access();
        for warm in [false, true] {
            if warm {
                unsafe {
                    successful_controls(access, object, function, compiled);
                }
            }
            for fault in 0..3 {
                // Register while metadata is valid: hook installation correctly
                // rejects Native claims; later corruption cannot bypass this hook.
                let pre = unsafe {
                    access.install_script_pre_observer("source-profile-consumer", &[function], consuming_pre)
                }
                .unwrap();
                let restore = unsafe { RestoreExport::capture(function) };
                assert!(!restore.linker.is_null(), "fixture must start with its real attached export");
                // SAFETY: only identity fields change, and RestoreExport prevents
                // teardown from seeing a foreign/retired linker even on failure.
                unsafe {
                    if fault == 1 {
                        (*function.cast::<UObject>())._linker_index = restore.row.checked_add(1).unwrap();
                    } else {
                        (*function.cast::<UObject>())._linker = object.cast();
                    }
                    if fault == 2 {
                        (*function).function_flags |= 0x400;
                        (*function).i_native = 284;
                    }
                    rejected_entries(access, object, function);
                }
                drop(restore);
                drop(pre);
            }
        }
        let old_linker = unsafe { (*function.cast::<UObject>())._linker };
        let mut package = function.cast::<UObject>();
        while !unsafe { (*package).outer }.is_null() {
            package = unsafe { (*package).outer.cast() };
        }
        // Exercise real loader detach, not a null-linker exemption fabricated by
        // this fixture. Immutable frozen origin must keep the valid body usable.
        unsafe { access.reset_loaders(package, false, true) }.unwrap();
        assert!(unsafe { (*function.cast::<UObject>())._linker }.is_null());
        unsafe {
            successful_controls(access, object, function, compiled);
        }
        let pre = unsafe {
            access.install_script_pre_observer("retired-source-consumer", &[function], consuming_pre)
        }
        .unwrap();
        let restore = unsafe { RestoreExport::capture(function) };
        unsafe {
            (*function.cast::<UObject>())._linker = old_linker;
            rejected_entries(access, object, function);
        }
        drop(restore);
        drop(pre);
        access.set_vm_observer(None);
        owner.shutdown().unwrap();
    }
}

#[path = "profile_paths/redirects.rs"]
mod redirects;

#[path = "profile_paths/vm_caller.rs"]
mod vm_caller;
