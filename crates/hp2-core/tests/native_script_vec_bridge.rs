//! Narrow prerequisite witnesses, not the complete native-script acceptance set.
//! The fixture ports authentic retail Object.Vec only inside this test binary.
use hp2_abi::{
    FVector,
    engine::generated::{self, TArrayRaw, UFunction, UObject, UStruct},
};
use hp2_core::core_access::{
    CompiledCallPhase as Phase, CoreAccess, CoreOptions, CoreOwner, CoreProcessMode, RuntimeError,
    RuntimeResult, VmObservation,
};
use hp2_core::name_owner::FindName;
use hp2_core::script_binding::{ScriptBindingDescriptor, ScriptFieldDescriptor, ScriptSignature};
use hp2_core::script_call::{CallStorage, CallValue, NativeCall};
use hp2_core::sha256::{self, Sha256Context};
use std::{
    cell::{Cell, RefCell},
    fs,
    mem::MaybeUninit,
    path::PathBuf,
    ptr,
};

#[path = "native_script_vec_bridge/resolution.rs"]
mod resolution;

#[path = "native_script_vec_bridge/profile_paths.rs"]
mod profile_paths;

const CORE_SHA: [u8; 32] = [
    0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d, 0x86,
    0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
];
const BODY_SHA: [u8; 32] = [
    0xce, 0x20, 0x4b, 0xb0, 0x64, 0x25, 0x1a, 0x70, 0xba, 0x7b, 0xe1, 0xd6, 0x5f, 0x8b, 0x6e, 0x52, 0xad,
    0x66, 0x04, 0xe9, 0x85, 0x25, 0xd7, 0x03, 0xf2, 0xbe, 0xed, 0xc8, 0x32, 0xc9, 0xc9, 0xb6,
];
const fn field(
    identity: &'static str,
    kind: &'static str,
    offset: usize,
    size: usize,
    flags: u64,
    type_identity: Option<&'static str>,
    mask: u32,
) -> ScriptFieldDescriptor {
    ScriptFieldDescriptor {
        identity,
        kind,
        offset,
        element_size: size,
        array_dim: 1,
        property_flags: flags,
        bit_mask: mask,
        type_identity,
        inner: None,
        fixed_count: None,
    }
}
const SIGNATURE: ScriptSignature = ScriptSignature {
    properties_size: 36,
    properties_align: 4,
    parms_size: 24,
    num_parms: 4,
    return_value_offset: 12,
    function_flags: 8195,
    fields: &[
        field("Core.Object.Vec.X", "Core.FloatProperty", 0, 4, 128, None, 0),
        field("Core.Object.Vec.Y", "Core.FloatProperty", 4, 4, 128, None, 0),
        field("Core.Object.Vec.Z", "Core.FloatProperty", 8, 4, 128, None, 0),
        field(
            "Core.Object.Vec.ReturnValue",
            "Core.StructProperty",
            12,
            12,
            1408,
            Some("Core.Object.Vector"),
            0,
        ),
        field("Core.Object.Vec.V", "Core.StructProperty", 24, 12, 0, Some("Core.Object.Vector"), 0),
    ],
};
const DESCRIPTOR: ScriptBindingDescriptor = ScriptBindingDescriptor {
    identity: "Core.Object.Vec",
    package_sha256: CORE_SHA,
    body_sha256: BODY_SHA,
    signature: SIGNATURE,
    receiver_fields: &[],
    body: vec_body,
    entry: hp2_core::script_runtime::local_entry::<36, 4>,
};
static CATALOG: &[ScriptBindingDescriptor] = &[DESCRIPTOR];
static BAD_LAYOUT: &[ScriptBindingDescriptor] = &[ScriptBindingDescriptor {
    signature: ScriptSignature { properties_size: 40, ..SIGNATURE },
    ..DESCRIPTOR
}];
static BAD_PROFILE: &[ScriptBindingDescriptor] =
    &[ScriptBindingDescriptor { package_sha256: [0; 32], ..DESCRIPTOR }];
static BAD_RECEIVER: &[ScriptBindingDescriptor] = &[ScriptBindingDescriptor {
    receiver_fields: &[field("Core.Object.ObjectFlags", "Core.IntProperty", 52, 4, 4098, None, 0)],
    ..DESCRIPTOR
}];

/// Script object index and address, captured to check GC identity.
type ObjectIdentity = (i32, usize);

thread_local! {
    static VEC_FN: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static BODY_CALLS: Cell<usize> = const { Cell::new(0) };
    static FAIL_BODY: Cell<bool> = const { Cell::new(false) };
    static PRE_CALLS: Cell<usize> = const { Cell::new(0) };
    static READY: Cell<Option<bool>> = const { Cell::new(None) };
    static FAIL_EXIT: Cell<bool> = const { Cell::new(false) };
    static GC: Cell<Option<(ObjectIdentity, ObjectIdentity)>> = const { Cell::new(None) };
    static TRACE: RefCell<Vec<(bool, bool, Phase)>> = const { RefCell::new(Vec::new()) };
    static RESULTS: RefCell<Vec<[u32; 3]>> = const { RefCell::new(Vec::new()) };
}
fn bits(vector: FVector) -> [u32; 3] {
    [vector.x.to_bits(), vector.y.to_bits(), vector.z.to_bits()]
}
fn vector(words: [u32; 3]) -> FVector {
    FVector { x: f32::from_bits(words[0]), y: f32::from_bits(words[1]), z: f32::from_bits(words[2]) }
}
fn reset() {
    BODY_CALLS.set(0);
    READY.set(None);
    FAIL_EXIT.set(false);
    FAIL_BODY.set(false);
    PRE_CALLS.set(0);
    GC.set(None);
    TRACE.with(|trace| trace.borrow_mut().clear());
    RESULTS.with(|results| results.borrow_mut().clear());
}
// Authentic source: local Vector V; V.X=X; V.Y=Y; V.Z=Z; return V.
// Counters/readiness probes are fixture instrumentation, not production bodies.
unsafe fn vec_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODY_CALLS.set(BODY_CALLS.get() + 1);
    READY.set(Some(call.vector(CallValue::Return, 0).is_ok()));
    let value = FVector {
        x: call.float(CallValue::Argument(0), 0)?,
        y: call.float(CallValue::Argument(1), 0)?,
        z: call.float(CallValue::Argument(2), 0)?,
    };
    call.set_vector(CallValue::Local(4), 0, value)?;
    call.set_vector(CallValue::Return, 0, call.vector(CallValue::Local(4), 0)?)?;
    assert_eq!(bits(call.vector(CallValue::Return, 0)?), bits(value));
    if FAIL_BODY.get() {
        return Err(RuntimeError::new("injected compiled Vec body failure"));
    }
    Ok(())
}
fn observe(access: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (compiled, function, phase, result) = match event {
        VmObservation::CompiledCall { phase, function, result, .. } => (true, function, phase, result),
        VmObservation::FunctionEnter { function, .. } => {
            (false, function, Phase::FunctionEnter, ptr::null_mut())
        }
        VmObservation::FunctionExit { function, result, .. } => {
            (false, function, Phase::FunctionExit, result)
        }
        VmObservation::ScriptCallEnter { function, .. } => {
            (false, function, Phase::ScriptCallEnter, ptr::null_mut())
        }
        VmObservation::ScriptCallExit { function, result, .. } => {
            (false, function, Phase::ScriptCallExit, result)
        }
        _ => return Ok(()),
    };
    let is_vec = function == VEC_FN.get();
    TRACE.with(|trace| trace.borrow_mut().push((compiled, is_vec, phase)));
    if is_vec
        && phase == Phase::FunctionEnter
        && let Some((receiver, sentinel)) = GC.take()
    {
        access.collect_garbage_with(0x0400_0000, 0, false, &|_| Ok(()))?;
        assert_eq!(
            access.object_at(receiver.0) as usize,
            receiver.1,
            "active receiver must survive collecting reentry"
        );
        assert_ne!(
            access.object_at(sentinel.0) as usize,
            sentinel.1,
            "unrooted witness must actually be collected"
        );
    }
    if is_vec && phase == Phase::FunctionExit {
        if !result.is_null() {
            // SAFETY: successful Vec wrote its complete separate FVector result.
            RESULTS.with(|results| {
                results.borrow_mut().push(bits(unsafe { result.cast::<FVector>().read_unaligned() }))
            });
        }
        if FAIL_EXIT.get() {
            return Err(RuntimeError::new("injected Vec observer failure"));
        }
    }
    Ok(())
}
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
unsafe fn consuming_pre(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    PRE_CALLS.set(PRE_CALLS.get() + 1);
    Ok(hp2_core::ScriptPreCallDecision::Consume)
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut context = MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0; 32];
    // SAFETY: init fully initializes the context; the fixture fits u32 length.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest
}
fn fixture(
    case: &str,
    catalog: &'static [ScriptBindingDescriptor],
) -> (CoreOwner, *mut UObject, *mut UFunction) {
    // SAFETY: controlled custom-catalog fixture; frozen authentication is unchanged.
    fixture_with_owner(case, catalog, |options| unsafe {
        CoreOwner::new_for_script_reference(options, &[], None)
    })
}

fn fixture_with_owner(
    case: &str,
    catalog: &'static [ScriptBindingDescriptor],
    create_owner: impl FnOnce(CoreOptions) -> RuntimeResult<CoreOwner>,
) -> (CoreOwner, *mut UObject, *mut UFunction) {
    reset();
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("{case}-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(source.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(source.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let owner = create_owner(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/System.ini"),
        user_ini: root.join("System/User.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    access.install_compiled_scripts(catalog).unwrap();
    let name: Vec<u32> = "Core.SimpleCommandlet".chars().map(u32::from).chain([0]).collect();
    // SAFETY: initialized owner and exact staged retail package.
    unsafe {
        access
            .static_load_class(access.native_class("Commandlet").unwrap(), ptr::null_mut(), &name, 1)
            .unwrap();
    }
    let class = access.native_class("Object").unwrap();
    let function = unsafe {
        access.find_field(
            class.cast(),
            access.intern_str("Vec", FindName::Find).unwrap(),
            access.native_class("Function").unwrap(),
        )
    }
    .cast::<UFunction>();
    assert!(!function.is_null());
    let object =
        unsafe { access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()) }
            .unwrap();
    VEC_FN.set(function);
    access.set_vm_observer(Some(observe));
    (owner, object, function)
}

unsafe fn bootstrap_vec(
    access: CoreAccess<'_>,
    _: *mut generated::UClass,
    object: *mut UObject,
) -> RuntimeResult<()> {
    // Native identities exist, but the caller has not selected a process role.
    // A zero linker context filters every export; select the fixture's client
    // role before opening the package, just as the ordinary fixture does.
    let original_mode = access.process_mode();
    access.set_process_mode(CoreProcessMode { is_client: true, ..original_mode });
    let outcome = (|| -> RuntimeResult<()> {
        // USystem's search paths are not initialized during native constructors.
        unsafe {
            access.load_package(&access.data_root().join("System/Core.u"), 1)?;
        }
        let name: Vec<u32> = "Core.SimpleCommandlet".chars().map(u32::from).chain([0]).collect();
        unsafe {
            access.static_load_class(access.native_class("Commandlet")?, ptr::null_mut(), &name, 1)?;
        }
        let function = unsafe {
            access.find_field(
                access.native_class("Object")?.cast(),
                access.intern_str("Vec", FindName::Find)?,
                access.native_class("Function")?,
            )
        }
        .cast::<UFunction>();
        assert!(!function.is_null(), "frozen Vec must load during native class registration");
        VEC_FN.set(function);
        access.set_vm_observer(Some(observe));
        access.set_process_mode(CoreProcessMode { is_scriptable: true, ..access.process_mode() });
        let mut parameters = [1.0_f32, 2.0, 3.0, 0.0, 0.0, 0.0];
        unsafe {
            access.execute_event(object, function, parameters.as_mut_ptr().cast(), ptr::null_mut())?;
        }
        assert_eq!(&parameters[3..], &[1.0, 2.0, 3.0], "bootstrap must receive the actual Vec result");
        Ok(())
    })();
    access.set_process_mode(original_mode);
    access.set_vm_observer(None);
    outcome
}

static BOOTSTRAP_CLASSES: &[hp2_core::core_class_specs::NativeClassSpec] =
    &[hp2_core::core_class_specs::NativeClassSpec {
        short_name: "CompiledBootstrapProbe",
        package: "Core",
        super_name: Some("Object"),
        within: "Object",
        flags: 0,
        object_flags: 4,
        config: "System",
        guid: [0; 4],
        kind: hp2_core::core_class_specs::NativeRecordKind::Object,
        layout: None,
        operations: Some(hp2_core::object_owner::ClassOps {
            static_constructor: bootstrap_vec,
            ..hp2_core::core_class_specs::NativeRecordKind::Object.operations()
        }),
        properties: &[],
        defaults: &[],
    }];

#[test]
fn frozen_compiled_body_is_available_during_native_class_bootstrap() {
    let (owner, _, _) = fixture_with_owner("bootstrap-catalog", &[], |options| {
        // SAFETY: the probe uses Object's exact layout and lifecycle. Its sole
        // callback synchronously executes authentic, hash-verified Core.Vec.
        unsafe { CoreOwner::with_native_classes_and_context(options, BOOTSTRAP_CLASSES, ()) }
    });
    assert_eq!(
        TRACE.with(|trace| trace.borrow().clone()),
        [(true, true, Phase::FunctionEnter), (true, true, Phase::FunctionExit),],
        "bootstrap must not silently fall back to the VM"
    );
    owner.shutdown().unwrap();
}

#[test]
fn authentic_vec_event_bits_ignored_return_and_error_copyback_match_vm() {
    let inputs: [[u32; 3]; 2] = [[0x8000_0000, 0x7fc0_1234, 0x7f80_0000], [1, 0x3f80_0000, 0xff7f_ffff]];
    for compiled in [false, true] {
        for fail in [false, true] {
            let (owner, object, function) =
                fixture(&format!("event-{compiled}-{fail}"), if compiled { CATALOG } else { &[] });
            let access = owner.access();
            FAIL_EXIT.set(fail);
            for input in inputs {
                let mut parameters = [input[0], input[1], input[2], 0, 0, 0];
                let outcome = unsafe {
                    access.execute_event(object, function, parameters.as_mut_ptr().cast(), ptr::null_mut())
                };
                assert_eq!(outcome.is_err(), fail);
                assert_eq!(
                    &parameters[3..],
                    &input,
                    "ignored return is copied back even after observer failure"
                );
            }
            assert_eq!(BODY_CALLS.get(), if compiled { 2 } else { 0 });
            assert_eq!(
                TRACE.with(|trace| trace.borrow().clone()),
                vec![
                    (compiled, true, Phase::FunctionEnter),
                    (compiled, true, Phase::FunctionExit),
                    (compiled, true, Phase::FunctionEnter),
                    (compiled, true, Phase::FunctionExit)
                ]
            );
            access.set_vm_observer(None);
            owner.shutdown().unwrap();
        }
    }
}

#[test]
fn marshalled_native_caller_reaches_vm_and_compiled_without_event_origin() {
    let input: [u32; 3] = [0x8000_0000, 0x7fc0_1234, 1];
    for compiled in [false, true] {
        let (owner, object, function) =
            fixture(&format!("nested-{compiled}"), if compiled { CATALOG } else { &[] });
        let access = owner.access();
        let mut parameters = [input[0], input[1], input[2], 0, 0, 0];
        let mut result = vector([0; 3]);
        let mut call = unsafe {
            NativeCall::new(
                &SIGNATURE,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 24 },
                Some(CallStorage { address: (&raw mut result).cast(), len: 12 }),
                &[true; 3],
                &[],
            )
        }
        .unwrap();
        unsafe { access.execute_script_function(object, function, &mut call) }.unwrap();
        assert_eq!(bits(result), input);
        assert_eq!(
            TRACE.with(|trace| trace.borrow().clone()),
            vec![
                (compiled, true, Phase::ScriptCallEnter),
                (compiled, true, Phase::FunctionEnter),
                (compiled, true, Phase::FunctionExit),
                (compiled, true, Phase::ScriptCallExit)
            ]
        );
        if compiled {
            assert_eq!(READY.get(), Some(true));
        }
        access.set_vm_observer(None);
        owner.shutdown().unwrap();
    }
}

#[test]
fn actual_vm_wrapper_calls_compiled_vec_with_output_only_statement_result() {
    // Only this case invents executable metadata. The other cases retain the
    // production owner's frozen-package authentication.
    let (owner, object, function) = fixture_with_owner("vm-wrapper", CATALOG, |options| unsafe {
        CoreOwner::new_for_script_fixtures(options, &[], None)
    });
    let access = owner.access();
    let input: [u32; 3] = [0x8000_0000, 0x7fc0_1234, 1];
    let mut code = vec![generated::EX_FinalFunction as u8];
    code.extend(unsafe { (*function.cast::<UObject>()).index }.to_le_bytes());
    for word in input {
        code.push(generated::EX_FloatConst as u8);
        code.extend(word.to_le_bytes());
    }
    code.extend([
        generated::EX_EndFunctionParms as u8,
        hp2_core::expression_archive::token::RETURN,
        generated::EX_Nothing as u8,
    ]);
    let wrapper = unsafe {
        access.construct_object(
            access.native_class("Function").unwrap(),
            access.native_class("Object").unwrap().cast(),
            access.intern_str("VecBridgeWrapper", FindName::Add).unwrap(),
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap()
    .cast::<UFunction>();
    unsafe {
        access.add_root(wrapper.cast());
        (*wrapper).function_flags = 0;
        (*wrapper).parms_size = 0;
        (*wrapper).return_value_offset = u16::MAX;
        (*wrapper.cast::<UStruct>()).properties_size = 0;
        (*wrapper.cast::<UStruct>()).properties_align = 4;
        (*wrapper.cast::<UStruct>()).script = TArrayRaw {
            data: code.as_mut_ptr().cast(),
            num: code.len().try_into().unwrap(),
            max: code.len().try_into().unwrap(),
        };
    }
    // Detach borrowed code before any assertion can unwind the rooted owner.
    struct Detach<'a>(CoreAccess<'a>, *mut UFunction);
    impl Drop for Detach<'_> {
        fn drop(&mut self) {
            unsafe {
                (*self.1.cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            }
            self.0.remove_root(self.1.cast());
        }
    }
    let detach = Detach(access, wrapper);
    unsafe { access.execute_event(object, wrapper, ptr::null_mut(), ptr::null_mut()) }.unwrap();
    assert_eq!(BODY_CALLS.get(), 1);
    assert_eq!(READY.get(), Some(false));
    assert_eq!(RESULTS.with(|results| results.borrow().clone()), vec![input]);
    assert_eq!(
        TRACE.with(|trace| trace.borrow().clone()),
        vec![
            (false, false, Phase::FunctionEnter),
            (true, true, Phase::ScriptCallEnter),
            (true, true, Phase::FunctionEnter),
            (true, true, Phase::FunctionExit),
            (true, true, Phase::ScriptCallExit),
            (false, false, Phase::FunctionExit)
        ]
    );
    drop(detach);
    access.set_vm_observer(None);
    owner.shutdown().unwrap();
}

#[test]
fn active_receiver_survives_collecting_callback_but_not_call_return() {
    for compiled in [false, true] {
        let (owner, object, function) =
            fixture(&format!("gc-{compiled}"), if compiled { CATALOG } else { &[] });
        let access = owner.access();
        let sentinel = unsafe {
            access.construct_object(
                access.native_class("Object").unwrap(),
                access.transient_package(),
                0,
                0x4000,
                ptr::null_mut(),
            )
        }
        .unwrap();
        let receiver = (unsafe { (*object).index }, object as usize);
        GC.set(Some((receiver, (unsafe { (*sentinel).index }, sentinel as usize))));
        let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 0, 0, 0];
        let mut result = MaybeUninit::<FVector>::uninit();
        unsafe {
            access.execute_event(object, function, parameters.as_mut_ptr().cast(), result.as_mut_ptr().cast())
        }
        .unwrap();
        assert!(GC.get().is_none());
        assert_eq!(
            bits(unsafe { result.assume_init() }),
            [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits()]
        );
        if compiled {
            assert_eq!(READY.get(), Some(false));
        }
        access.set_vm_observer(None);
        access.collect_garbage_with(0x0400_0000, 0, false, &|_| Ok(())).unwrap();
        assert_ne!(access.object_at(receiver.0) as usize, receiver.1, "call root must not leak");
        owner.shutdown().unwrap();
    }
}

#[test]
fn incompatible_full_layout_rejects_before_observers_or_effects() {
    let (owner, object, function) = fixture("bad-layout", BAD_LAYOUT);
    let access = owner.access();
    // A consuming hook would hide the malformed binding if dispatch reached it.
    let pre =
        unsafe { access.install_script_pre_observer("bad-vec-layout", &[function], consuming_pre) }.unwrap();
    for nested in [false, true] {
        let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 7, 8, 9];
        let before = parameters;
        let mut result = vector([11, 12, 13]);
        let outcome = if nested {
            let mut call = unsafe {
                NativeCall::new(
                    &SIGNATURE,
                    CallStorage { address: parameters.as_mut_ptr().cast(), len: 24 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 12 }),
                    &[true; 3],
                    &[],
                )
            }
            .unwrap();
            unsafe { access.execute_script_function(object, function, &mut call) }
        } else {
            unsafe {
                access.execute_event(
                    object,
                    function,
                    parameters.as_mut_ptr().cast(),
                    (&raw mut result).cast(),
                )
            }
        };
        assert!(outcome.unwrap_err().to_string().contains("compiled script function signature mismatch"));
        assert_eq!(parameters, before);
        assert_eq!(bits(result), [11, 12, 13]);
        assert_eq!(PRE_CALLS.get(), 0);
        assert_eq!(BODY_CALLS.get(), 0);
        assert!(TRACE.with(|trace| trace.borrow().is_empty()));
    }
    drop(pre);
    access.set_vm_observer(None);
    owner.shutdown().unwrap();
}

#[test]
fn compiled_body_error_does_not_retry_in_vm() {
    for nested in [false, true] {
        let (owner, object, function) = fixture(&format!("body-error-{nested}"), CATALOG);
        let access = owner.access();
        FAIL_BODY.set(true);
        let input = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits()];
        let mut parameters = [input[0], input[1], input[2], 0, 0, 0];
        let mut result = vector([11, 12, 13]);
        let outcome = if nested {
            let mut call = unsafe {
                NativeCall::new(
                    &SIGNATURE,
                    CallStorage { address: parameters.as_mut_ptr().cast(), len: 24 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 12 }),
                    &[true; 3],
                    &[],
                )
            }
            .unwrap();
            unsafe { access.execute_script_function(object, function, &mut call) }
        } else {
            unsafe {
                access.execute_event(
                    object,
                    function,
                    parameters.as_mut_ptr().cast(),
                    (&raw mut result).cast(),
                )
            }
        };
        assert!(outcome.unwrap_err().to_string().contains("injected compiled Vec body failure"));
        assert_eq!(BODY_CALLS.get(), 1);
        let trace = TRACE.with(|trace| trace.borrow().clone());
        assert!(
            trace
                .iter()
                .any(|&(compiled, is_vec, phase)| compiled && is_vec && phase == Phase::FunctionEnter)
        );
        assert!(
            trace.iter().all(|&(compiled, _, _)| compiled),
            "compiled failure must not enter the VM: {trace:?}"
        );
        access.set_vm_observer(None);
        owner.shutdown().unwrap();
    }
}

#[test]
fn incompatible_receiver_field_rejects_before_observers_or_body() {
    let (owner, object, function) = fixture("bad-receiver", BAD_RECEIVER);
    let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 7, 8, 9];
    let before = parameters;
    let mut result = vector([11, 12, 13]);
    assert!(
        unsafe {
            owner.access().execute_event(
                object,
                function,
                parameters.as_mut_ptr().cast(),
                (&raw mut result).cast(),
            )
        }
        .is_err()
    );
    assert_eq!(parameters, before);
    assert_eq!(bits(result), [11, 12, 13]);
    assert_eq!(BODY_CALLS.get(), 0);
    assert!(TRACE.with(|trace| trace.borrow().is_empty()));
    owner.access().set_vm_observer(None);
    owner.shutdown().unwrap();
}

#[test]
fn packed_local_bool_and_whole_result_bool_have_distinct_alias_semantics() {
    const SIG: ScriptSignature = ScriptSignature {
        properties_size: 4,
        properties_align: 4,
        parms_size: 4,
        num_parms: 2,
        return_value_offset: 0,
        function_flags: 0,
        fields: &[
            field("Fixture.F.A", "Core.BoolProperty", 0, 4, 128, None, 2),
            field("Fixture.F.ReturnValue", "Core.BoolProperty", 0, 4, 1408, None, 4),
        ],
    };
    let mut parameter = 0x82_u32;
    let mut result = 0x80_u32;
    let mut call = unsafe {
        NativeCall::new(
            &SIG,
            CallStorage { address: (&raw mut parameter).cast(), len: 4 },
            Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
            &[true],
            &[],
        )
    }
    .unwrap();
    call.set_boolean(CallValue::Return, 0, true).unwrap();
    assert_eq!(result, 1);
    assert!(call.boolean(CallValue::Return, 0).unwrap());
    call.set_boolean(CallValue::Argument(0), 0, false).unwrap();
    assert_eq!(parameter, 0x80);
    let mut alias = 0x82_u32;
    let storage = CallStorage { address: (&raw mut alias).cast(), len: 4 };
    let mut call = unsafe { NativeCall::new(&SIG, storage, Some(storage), &[true], &[]) }.unwrap();
    call.set_boolean(CallValue::Return, 0, true).unwrap();
    assert_eq!(alias, 1);
    assert!(!call.boolean(CallValue::Argument(0), 0).unwrap());
}

#[test]
fn incompatible_catalog_profile_is_rejected_on_already_loaded_package() {
    let (owner, object, function) = fixture("bad-profile", &[]);
    assert!(owner.access().install_compiled_scripts(BAD_PROFILE).is_err());
    assert_eq!(BODY_CALLS.get(), 0);
    assert!(TRACE.with(|trace| trace.borrow().is_empty()));
    let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 0, 0, 0];
    let mut result = MaybeUninit::<FVector>::uninit();
    unsafe {
        owner.access().execute_event(
            object,
            function,
            parameters.as_mut_ptr().cast(),
            result.as_mut_ptr().cast(),
        )
    }
    .unwrap();
    assert_eq!(
        bits(unsafe { result.assume_init() }),
        [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits()]
    );
    assert_eq!(BODY_CALLS.get(), 0, "failed installation must leave the old VM-only registry intact");
    owner.access().set_vm_observer(None);
    owner.shutdown().unwrap();
}
