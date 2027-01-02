//! Frozen source and redirect-target admission, including synchronous reentry.
use super::*;

// PlaneF and PlaneV have different argument groupings but the same initialized
// 32-byte plain-float prefix and 16-byte Plane result. The nested view describes
// the resolved PlaneV target, as required by execute_script_function.
const PLANE_V_SIGNATURE: ScriptSignature = ScriptSignature {
    properties_size: 48,
    properties_align: 4,
    parms_size: 32,
    num_parms: 3,
    return_value_offset: 16,
    function_flags: 8194,
    fields: &[
        field("Core.Object.PlaneV.V", "Core.StructProperty", 0, 12, 128, Some("Core.Object.Vector"), 0),
        field("Core.Object.PlaneV.W", "Core.FloatProperty", 12, 4, 128, None, 0),
        field(
            "Core.Object.PlaneV.ReturnValue",
            "Core.StructProperty",
            16,
            16,
            1408,
            Some("Core.Object.Plane"),
            0,
        ),
        field("Core.Object.PlaneV.p", "Core.StructProperty", 32, 16, 0, Some("Core.Object.Plane"), 0),
    ],
};

thread_local! {
    static SEEN: RefCell<Vec<(*mut UFunction, Phase)>> = const { RefCell::new(Vec::new()) };
}

fn observe_redirect(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let pair = match event {
        VmObservation::CompiledCall { function, phase, .. } => (function, phase),
        VmObservation::FunctionEnter { function, .. } => (function, Phase::FunctionEnter),
        VmObservation::FunctionExit { function, .. } => (function, Phase::FunctionExit),
        VmObservation::ScriptCallEnter { function, .. } => (function, Phase::ScriptCallEnter),
        VmObservation::ScriptCallExit { function, .. } => (function, Phase::ScriptCallExit),
        _ => return Ok(()),
    };
    SEEN.with(|seen| seen.borrow_mut().push(pair));
    Ok(())
}

unsafe fn plane_function(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    let class = access.native_class("Object").unwrap();
    let name = access.intern_str(name, FindName::Find).unwrap();
    // SAFETY: the fixture loaded the authentic Core Object class and metadata.
    let function = unsafe { access.find_field(class.cast(), name, access.native_class("Function").unwrap()) }
        .cast::<UFunction>();
    assert!(!function.is_null(), "frozen plane function must exist");
    function
}

unsafe fn call_redirect(
    access: CoreAccess<'_>,
    object: *mut UObject,
    source: *mut UFunction,
    entry: Entry,
    parameters: &mut [u32; 8],
    result: &mut [u32; 4],
    source_closure: &Cell<usize>,
) -> RuntimeResult<()> {
    let storage = CallStorage { address: parameters.as_mut_ptr().cast(), len: 32 };
    let output = result.as_mut_ptr().cast();
    // SAFETY: both genuine plane functions use the same plain-float byte
    // layout, and their initialized prefix and result remain live across reentry.
    unsafe {
        match entry {
            Entry::Event => access.execute_event(object, source, storage.address.cast(), output),
            Entry::Nested => {
                let mut call = NativeCall::new(
                    &PLANE_V_SIGNATURE,
                    storage,
                    Some(CallStorage { address: output.cast(), len: 16 }),
                    &[true; 2],
                    &[],
                )?;
                access.execute_script_function(object, source, &mut call)
            }
            Entry::Lowered => access.execute_lowered_script_function(object, source, storage, output, || {
                source_closure.set(source_closure.get() + 1);
                Ok(())
            }),
        }
    }
}

#[test]
fn redirected_frozen_source_and_target_are_authenticated_before_effects() {
    let (owner, object, _) = fixture("redirect-profile", &[]);
    let access = owner.access();
    let source = unsafe { plane_function(access, "PlaneF") };
    let target = unsafe { plane_function(access, "PlaneV") };
    assert_ne!(source, target);
    let redirect = unsafe { access.install_script_redirect(object, source, target) }.unwrap();
    access.set_vm_observer(Some(observe_redirect));
    let input = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 4.0_f32.to_bits()];
    for entry in ENTRIES {
        SEEN.with(|seen| seen.borrow_mut().clear());
        let mut params = [input[0], input[1], input[2], input[3], 0, 0, 0, 0];
        let mut result = [11, 12, 13, 14];
        let closure = Cell::new(0);
        unsafe { call_redirect(access, object, source, entry, &mut params, &mut result, &closure) }.unwrap();
        assert_eq!(result, input, "{entry:?}: real PlaneV result");
        assert_eq!(closure.get(), 0, "{entry:?}: source closure is not the target");
        SEEN.with(|seen| {
            let seen = seen.borrow();
            assert!(
                seen.iter().any(|&(f, phase)| f == target && phase == Phase::FunctionEnter),
                "{entry:?}: target must execute: {seen:?}"
            );
            assert!(seen.iter().all(|&(f, _)| f != source), "{entry:?}: source must not execute: {seen:?}");
        });
    }
    let pre = unsafe {
        access.install_script_pre_observer("redirect-profile-consumer", &[source, target], consuming_pre)
    }
    .unwrap();
    for faulted in [source, target] {
        for bad_row in [false, true] {
            let restore = unsafe { RestoreExport::capture(faulted) };
            assert!(!restore.linker.is_null());
            // SAFETY: only the identity changes; RestoreExport restores it before teardown.
            unsafe {
                if bad_row {
                    (*faulted.cast::<UObject>())._linker_index = restore.row.checked_add(1).unwrap();
                } else {
                    (*faulted.cast::<UObject>())._linker = object.cast();
                }
            }
            for entry in ENTRIES {
                reset();
                SEEN.with(|seen| seen.borrow_mut().clear());
                let mut params = [input[0], input[1], input[2], input[3], 7, 8, 9, 10];
                let before = params;
                let mut result = [11, 12, 13, 14];
                let closure = Cell::new(0);
                let error = unsafe {
                    call_redirect(access, object, source, entry, &mut params, &mut result, &closure)
                }
                .unwrap_err();
                assert!(
                    error.to_string().contains("Frozen export linker identity mismatch"),
                    "{entry:?}: {error}"
                );
                assert_eq!(params, before, "{entry:?}: no prefix or out effects");
                assert_eq!(result, [11, 12, 13, 14]);
                assert_eq!(closure.get(), 0);
                assert_eq!(PRE_CALLS.get(), 0);
                assert_eq!(BODY_CALLS.get(), 0);
                assert!(
                    SEEN.with(|seen| seen.borrow().is_empty()),
                    "{entry:?}: no observations before rejection"
                );
            }
            drop(restore);
        }
    }
    drop(pre);
    drop(redirect);
    access.set_vm_observer(None);
    owner.shutdown().unwrap();
}

#[test]
fn rejected_redirected_reentry_preserves_outer_lowered_partial_effects() {
    let (owner, object, outer) = fixture("redirect-reentry", &[]);
    let access = owner.access();
    let source = unsafe { plane_function(access, "PlaneF") };
    let target = unsafe { plane_function(access, "PlaneV") };
    let redirect = unsafe { access.install_script_redirect(object, source, target) }.unwrap();
    let pre = unsafe {
        access.install_script_pre_observer("redirect-inner-consumer", &[source, target], consuming_pre)
    }
    .unwrap();
    access.set_vm_observer(Some(observe_redirect));
    let restore = unsafe { RestoreExport::capture(target) };
    assert!(!restore.linker.is_null());
    // SAFETY: the outer Vec remains valid and the target identity is restored on unwind.
    unsafe {
        (*target.cast::<UObject>())._linker = object.cast();
    }
    for entry in ENTRIES {
        reset();
        SEEN.with(|seen| seen.borrow_mut().clear());
        let mut outer_params = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 0, 0, 0];
        let storage = CallStorage { address: outer_params.as_mut_ptr().cast(), len: 24 };
        let mut outer_result = vector([21, 22, 23]);
        let outer_output = &raw mut outer_result;
        let mut inner_params =
            [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 4.0_f32.to_bits(), 7, 8, 9, 10];
        let before = inner_params;
        let mut inner_result = [11, 12, 13, 14];
        let closure = Cell::new(0);
        let outer_effect = Cell::new(0);
        // SAFETY: both calls borrow disjoint initialized storage synchronously.
        let outcome = unsafe {
            access.execute_lowered_script_function(object, outer, storage, outer_output.cast(), || {
                outer_effect.set(outer_effect.get() + 1);
                outer_output.write(vector([31, 32, 33]));
                call_redirect(access, object, source, entry, &mut inner_params, &mut inner_result, &closure)?;
                outer_effect.set(outer_effect.get() + 100);
                Ok(())
            })
        };
        let error = outcome.unwrap_err();
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{entry:?}: {error}");
        assert_eq!(outer_effect.get(), 1, "{entry:?}: prior outer effect survives, later effect does not");
        assert_eq!(
            bits(outer_result),
            [31, 32, 33],
            "{entry:?}: published outer result survives inner rejection"
        );
        assert_eq!(inner_params, before);
        assert_eq!(inner_result, [11, 12, 13, 14]);
        assert_eq!(closure.get(), 0);
        assert_eq!(PRE_CALLS.get(), 0);
        assert_eq!(BODY_CALLS.get(), 0);
        SEEN.with(|seen| {
            let seen = seen.borrow();
            assert!(seen.iter().any(|&(f, phase)| f == outer && phase == Phase::FunctionEnter));
            assert!(
                seen.iter().all(|&(f, _)| f == outer),
                "{entry:?}: inner observations forbidden: {seen:?}"
            );
        });
    }
    drop(restore);
    access.set_vm_observer(None);
    drop(pre);
    drop(redirect);
    owner.shutdown().unwrap();
}
