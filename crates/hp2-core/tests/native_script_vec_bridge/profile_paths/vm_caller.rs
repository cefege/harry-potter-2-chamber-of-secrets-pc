//! Admission from the original frozen, interpreted Add_PlanePlane expression.
use super::*;

thread_local! {
    static CALLS: RefCell<Vec<(*mut UFunction, bool, Phase)>> = const { RefCell::new(Vec::new()) };
    static SCOPES: Cell<usize> = const { Cell::new(0) };
}

fn observe_call(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let call = match event {
        VmObservation::CompiledCall { function, phase, .. } => (function, true, phase),
        VmObservation::FunctionEnter { function, .. } => (function, false, Phase::FunctionEnter),
        VmObservation::FunctionExit { function, .. } => (function, false, Phase::FunctionExit),
        VmObservation::ScriptCallEnter { function, .. } => (function, false, Phase::ScriptCallEnter),
        VmObservation::ScriptCallExit { function, .. } => (function, false, Phase::ScriptCallExit),
        _ => return Ok(()),
    };
    CALLS.with(|calls| calls.borrow_mut().push(call));
    Ok(())
}

unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    _: hp2_core::ScriptScopePhase,
) -> RuntimeResult<()> {
    SCOPES.set(SCOPES.get() + 1);
    Ok(())
}

unsafe fn function(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    let class = access.native_class("Object").unwrap();
    let name = access.intern_str(name, FindName::Find).unwrap();
    // SAFETY: the fixture has loaded the original Core Object metadata.
    let function = unsafe { access.find_field(class.cast(), name, access.native_class("Function").unwrap()) }
        .cast::<UFunction>();
    assert!(!function.is_null(), "frozen function must exist");
    function
}

#[test]
fn frozen_plane_constructor_preserves_all_four_components() {
    let (owner, object, _) = fixture("frozen-plane-constructor", &[]);
    let access = owner.access();
    // SAFETY: the fixture loaded the frozen Core package into this owner.
    let constructor = unsafe { function(access, "PlaneV") };
    let input = [1.0_f32, -2.0, 3.5, 8.25].map(f32::to_bits);
    let mut parameters = [0_u32; 8];
    parameters[..4].copy_from_slice(&input);
    let mut result = [0_u32; 4];
    access.set_vm_observer(Some(observe_call));
    // SAFETY: the reflected prefix is a Vector, a Float, and 16-byte
    // return storage. Both parameter and result arrays are writable and live.
    unsafe {
        access.execute_event(object, constructor, parameters.as_mut_ptr().cast(), result.as_mut_ptr().cast())
    }
    .expect("interpreted PlaneV constructs and returns its derived Plane");
    assert_eq!(result, input, "PlaneV must preserve W as well as the inherited XYZ");
    assert_eq!(&parameters[..4], &input, "by-value inputs must not be overwritten");
    CALLS.with(|calls| {
        let mut calls = calls.borrow_mut();
        assert!(
            calls.iter().any(|&(f, compiled, phase)| {
                f == constructor && !compiled && phase == Phase::FunctionEnter
            }),
            "test must exercise the bytecode constructor"
        );
        calls.clear();
    });
    access.set_vm_observer(None);
    owner.shutdown().expect("retail Core owner shuts down");
}

#[test]
fn frozen_interpreted_caller_rejects_callee_source_before_hooks_and_effects() {
    // fixture uses CoreOwner::new (default frozen authority), with no catalog.
    let (owner, object, _) = fixture("frozen-vm-caller", &[]);
    let access = owner.access();
    let caller = unsafe { function(access, "Add_PlanePlane") };
    let callee = unsafe { function(access, "PlaneF") };
    assert_ne!(caller, callee);
    access.set_vm_observer(Some(observe_call));

    // Frozen export 463: return PlaneF(A.X+B.X, A.Y+B.Y, A.Z+B.Z, A.W+B.W).
    let input = [1.0_f32, -2.0, 3.5, 8.0, 4.0, 6.0, -1.5, 0.25].map(f32::to_bits);
    let expected = [5.0_f32, 4.0, 2.0, 8.25].map(f32::to_bits);
    let run = |params: &mut [u32; 12], result: &mut [u32; 4]| {
        // SAFETY: the reflected caller takes two 16-byte Planes and returns a
        // 16-byte Plane; the initialized aligned buffers live through the call.
        unsafe {
            access.execute_event(object, caller, params.as_mut_ptr().cast(), result.as_mut_ptr().cast())
        }
    };
    let mut params = [0_u32; 12];
    params[..8].copy_from_slice(&input);
    let mut result = [0_u32; 4];
    run(&mut params, &mut result).unwrap();
    assert_eq!(result, expected);
    CALLS.with(|calls| {
        let calls = calls.borrow();
        assert!(
            calls
                .iter()
                .any(|&(f, compiled, phase)| f == caller && !compiled && phase == Phase::FunctionEnter)
        );
        assert!(
            calls
                .iter()
                .any(|&(f, compiled, phase)| f == callee && !compiled && phase == Phase::FunctionEnter)
        );
    });

    // Install the consuming hook and the scope while the real identity is valid.
    let pre = unsafe { access.install_script_pre_observer("frozen-vm-callee-pre", &[callee], consuming_pre) }
        .unwrap();
    let scope_guard =
        unsafe { access.install_script_scope_observer("frozen-vm-callee-scope", &[callee], scope) }.unwrap();
    let restore = unsafe { RestoreExport::capture(callee) };
    assert!(!restore.linker.is_null());
    CALLS.with(|calls| calls.borrow_mut().clear());
    PRE_CALLS.set(0);
    SCOPES.set(0);
    params[..8].copy_from_slice(&input);
    result = [11, 12, 13, 14];
    // SAFETY: only the attached export row is faulted; the guard restores it
    // before owner teardown, including during an assertion unwind.
    unsafe {
        (*callee.cast::<UObject>())._linker_index = restore.row.checked_add(1).unwrap();
    }
    let error = run(&mut params, &mut result).unwrap_err();
    assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
    assert_eq!(&params[..8], &input, "by-value outer inputs remain unchanged");
    assert_eq!(PRE_CALLS.get(), 0, "callee consuming hook must not run");
    assert_eq!(SCOPES.get(), 0, "callee scope must not run");
    CALLS.with(|calls| {
        let calls = calls.borrow();
        assert!(
            calls
                .iter()
                .any(|&(f, compiled, phase)| f == caller && !compiled && phase == Phase::FunctionEnter),
            "outer caller did execute: {calls:?}"
        );
        assert!(
            calls.iter().all(|&(f, _, _)| f != callee),
            "rejected callee has no admission or body observations: {calls:?}"
        );
    });
    // The event owner may publish outer partial effects on error; do not assert
    // rollback of its result or return-parameter storage.
    drop(restore);
    drop(pre);
    CALLS.with(|calls| calls.borrow_mut().clear());
    params[..8].copy_from_slice(&input);
    result = [0; 4];
    run(&mut params, &mut result).unwrap();
    assert_eq!(result, expected, "restored original expression must execute");
    assert!(SCOPES.get() > 0, "installed scope canary must observe the admitted callee");
    CALLS.with(|calls| {
        assert!(
            calls
                .borrow()
                .iter()
                .any(|&(f, compiled, phase)| f == callee && !compiled && phase == Phase::FunctionEnter)
        )
    });
    drop(scope_guard);
    access.set_vm_observer(None);
    owner.shutdown().unwrap();
}
