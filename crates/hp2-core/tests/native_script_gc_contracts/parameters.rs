//! Array-valued parameters remain roots while either call backend reenters.
use super::*;
use hp2_abi::engine::generated::UArrayProperty;
use hp2_core::core_access::RuntimeError;
use hp2_core::property_value::Hp2ValueOperation;

const EMPTY: TArrayRaw = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
static INNER: ScriptFieldDescriptor = ScriptFieldDescriptor {
    identity: "ArrayParameterGc.Suite.Run.Input.Element",
    kind: "Core.ObjectProperty",
    offset: 0,
    element_size: size_of::<*mut UObject>(),
    array_dim: 1,
    property_flags: 0,
    bit_mask: 0,
    type_identity: Some("Core.Object"),
    inner: None,
    fixed_count: None,
};
static FIELDS: OnceLock<[ScriptFieldDescriptor; 2]> = OnceLock::new();
static RUN_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
static HOP_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static HOP: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static CHECK: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static EMPTY_SIG: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static EXPECTED: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static EXPECTED_INDEX: Cell<i32> = const { Cell::new(-1) };
    static SENTINEL: Cell<i32> = const { Cell::new(-1) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static COLLECTIONS: Cell<usize> = const { Cell::new(0) };
    static NATIVE: Cell<usize> = const { Cell::new(0) };
}
#[repr(C)]
struct Parameters {
    input: TArrayRaw,
    result: *mut UObject,
}

fn invoke(code: &mut Vec<u8>, function: *mut UFunction) {
    operand(code, generated::EX_FinalFunction as u8, function.cast());
    code.push(generated::EX_EndFunctionParms as u8);
}
fn save(root: &Path) -> [[u8; 32]; 2] {
    let owner = owner(root);
    let access = owner.access();
    // SAFETY: the complete metadata graph and borrowed scripts live through saving.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("ArrayParameterGc", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let suite = access
            .construct_object(
                access.native_class("State").unwrap(),
                package,
                access.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let run = function(access, suite, "Run");
        let hop = function(access, suite, "Hop");
        let check = function(access, suite, "Check");
        let input = access
            .construct_object(
                access.native_class("ArrayProperty").unwrap(),
                run.cast(),
                access.intern_str("Input", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        let inner = property(access, input.cast(), "Element", 0, 0);
        (*input.cast::<UArrayProperty>()).inner = inner.cast();
        (*input).array_dim = 1;
        (*input).element_size = size_of::<TArrayRaw>() as i32;
        (*input).offset = 0;
        (*input).property_flags = 0x400080;
        let result = property(access, run.cast(), "ReturnValue", size_of::<TArrayRaw>(), 0x480);
        (*suite).properties_align = 4;
        (*suite).children = run.cast();
        (*run.cast::<UField>()).next = hop.cast();
        (*hop.cast::<UField>()).next = check.cast();
        (*run.cast::<UStruct>()).children = input.cast();
        (*input.cast::<UField>()).next = result.cast();
        (*run.cast::<UStruct>()).constructor_link = input.cast();
        (*run.cast::<UStruct>()).properties_size = size_of::<Parameters>() as i32;
        (*run).num_parms = 2;
        (*run).parms_size = size_of::<Parameters>() as u16;
        (*run).return_value_offset = size_of::<TArrayRaw>() as u16;
        let mut run_code = Vec::new();
        invoke(&mut run_code, hop);
        run_code.extend([
            hp2_core::expression_archive::token::RETURN,
            generated::EX_DynArrayElement as u8,
            generated::EX_IntOne as u8,
        ]);
        operand(&mut run_code, generated::EX_LocalVariable as u8, input.cast());
        run_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut hop_code = Vec::new();
        invoke(&mut hop_code, check);
        hop_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let hashes = [hash(&run_code), hash(&hop_code)];
        let mut scripts = Scripts(vec![
            (run, run_code),
            (hop, hop_code),
            (check, vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
        ]);
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/ArrayParameterGc.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}
unsafe fn checkpoint(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    access.collect_garbage(0, 0, &|_| Ok(()))?;
    COLLECTIONS.set(COLLECTIONS.get() + 1);
    assert_eq!(
        access.object_at(EXPECTED_INDEX.get()),
        EXPECTED.get(),
        "the parameter array is the only reference-bearing root"
    );
    assert!(
        access.object_at(SENTINEL.get()).is_null(),
        "the collector ran and removed the unrooted sentinel"
    );
    if FAIL.get() {
        return Err(RuntimeError::new("array parameter checkpoint failure"));
    }
    Ok(ScriptPreCallDecision::Continue)
}
unsafe fn nested(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    target: *mut UFunction,
) -> RuntimeResult<()> {
    let sig = EMPTY_SIG.get().unwrap();
    // SAFETY: both no-argument functions share this postloaded ABI and synchronous lifetime.
    let mut call =
        unsafe { NativeCall::new(&sig, CallStorage { address: ptr::null_mut(), len: 0 }, None, &[], &[])? };
    unsafe { access.execute_script_function(receiver, target, &mut call) }
}
unsafe fn run(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    unsafe {
        nested(access, receiver, HOP.get())?;
    }
    // SAFETY: the canonical parameter owns two initialized pointer elements and is still rooted.
    let array = unsafe {
        call.value_address(CallValue::Argument(0), 0)?.address.cast::<TArrayRaw>().read_unaligned()
    };
    assert_eq!(array.num, 2);
    let value = unsafe { array.data.cast::<*mut UObject>().add(1).read_unaligned() };
    assert_eq!(access.object_at(EXPECTED_INDEX.get()), value);
    unsafe { call.set_object(CallValue::Return, 0, value) }
}
unsafe fn hop(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    unsafe { nested(access, receiver, CHECK.get()) }
}

#[test]
fn object_array_parameter_survives_mixed_reentry_and_releases_on_error() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("array-parameter-gc-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (a, b) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(a), root.join("System").join(b)).unwrap();
    }
    let hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/ArrayParameterGc.u")).unwrap());
    for native_run in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        // SAFETY: each loaded function is owned by this fresh canonical graph.
        let load = |name| unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(&format!("ArrayParameterGc.Suite.{name}")),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        let run_fn = load("Run");
        let hop_fn = load("Hop");
        let check = load("Check");
        let input = unsafe { (*run_fn.cast::<UStruct>()).children.cast::<UProperty>() };
        let ret = unsafe { (*input.cast::<UField>()).next.cast::<UProperty>() };
        let fields = unsafe {
            [
                ScriptFieldDescriptor {
                    identity: "ArrayParameterGc.Suite.Run.Input",
                    kind: "Core.ArrayProperty",
                    offset: (*input).offset as usize,
                    element_size: (*input).element_size as usize,
                    array_dim: (*input).array_dim as usize,
                    property_flags: (*input).property_flags.into(),
                    bit_mask: 0,
                    type_identity: None,
                    inner: Some(&INNER),
                    fixed_count: None,
                },
                ScriptFieldDescriptor {
                    identity: "ArrayParameterGc.Suite.Run.ReturnValue",
                    kind: "Core.ObjectProperty",
                    offset: (*ret).offset as usize,
                    element_size: (*ret).element_size as usize,
                    array_dim: (*ret).array_dim as usize,
                    property_flags: (*ret).property_flags.into(),
                    bit_mask: 0,
                    type_identity: Some("Core.Object"),
                    inner: None,
                    fixed_count: None,
                },
            ]
        };
        let stored = FIELDS.get_or_init(|| fields);
        assert_eq!(*stored, fields);
        let signature = unsafe {
            ScriptSignature {
                properties_size: (*run_fn.cast::<UStruct>()).properties_size as usize,
                properties_align: (*run_fn.cast::<UStruct>()).properties_align as usize,
                parms_size: (*run_fn).parms_size,
                num_parms: (*run_fn).num_parms,
                return_value_offset: (*run_fn).return_value_offset,
                function_flags: (*run_fn).function_flags,
                fields: stored,
            }
        };
        let empty = unsafe {
            ScriptSignature {
                properties_size: (*hop_fn.cast::<UStruct>()).properties_size as usize,
                properties_align: (*hop_fn.cast::<UStruct>()).properties_align as usize,
                parms_size: (*hop_fn).parms_size,
                num_parms: (*hop_fn).num_parms,
                return_value_offset: (*hop_fn).return_value_offset,
                function_flags: (*hop_fn).function_flags,
                fields: &[],
            }
        };
        assert_eq!((signature.properties_size, signature.properties_align), (24, 4));
        HOP.set(hop_fn);
        CHECK.set(check);
        EMPTY_SIG.set(Some(empty));
        let descriptor = if native_run {
            ScriptBindingDescriptor {
                identity: "ArrayParameterGc.Suite.Run",
                package_sha256: package_sha,
                body_sha256: hashes[0],
                signature,
                receiver_fields: &[],
                body: run,
                entry: hp2_core::script_runtime::local_entry::<24, 4>,
            }
        } else {
            ScriptBindingDescriptor {
                identity: "ArrayParameterGc.Suite.Hop",
                package_sha256: package_sha,
                body_sha256: hashes[1],
                signature: empty,
                receiver_fields: &[],
                body: hop,
                entry: hp2_core::script_runtime::local_entry::<0, 4>,
            }
        };
        access
            .install_compiled_scripts(if native_run {
                RUN_CATALOG.get_or_init(|| [descriptor])
            } else {
                HOP_CATALOG.get_or_init(|| [descriptor])
            })
            .unwrap();
        for f in [run_fn, hop_fn, check] {
            unsafe {
                access.add_root(f.cast());
            }
        }
        let receiver = unsafe {
            access
                .construct_object(
                    access.native_class("Object").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        unsafe {
            access.add_root(receiver);
        }
        let guard = unsafe {
            access.install_script_pre_observer("array-parameter-gc", &[check], checkpoint).unwrap()
        };
        for fail in [false, true] {
            let target = unsafe {
                access
                    .construct_object(
                        access.native_class("Object").unwrap(),
                        access.transient_package(),
                        0,
                        0,
                        ptr::null_mut(),
                    )
                    .unwrap()
            };
            let sentinel = unsafe {
                access
                    .construct_object(
                        access.native_class("Object").unwrap(),
                        access.transient_package(),
                        0,
                        0,
                        ptr::null_mut(),
                    )
                    .unwrap()
            };
            EXPECTED.set(target);
            EXPECTED_INDEX.set(unsafe { (*target).index });
            SENTINEL.set(unsafe { (*sentinel).index });
            FAIL.set(fail);
            COLLECTIONS.set(0);
            NATIVE.set(0);
            let mut elements = [ptr::null_mut(), target];
            let mut source = TArrayRaw { data: elements.as_mut_ptr().cast(), num: 2, max: 2 };
            let mut params = Parameters { input: EMPTY, result: ptr::null_mut() };
            // SAFETY: canonical copy gives the parameter independent allocation ownership.
            unsafe {
                access
                    .property_value(
                        Hp2ValueOperation::ValueCopyComplete,
                        input,
                        (&raw mut params.input).cast(),
                        (&raw mut source).cast(),
                        0,
                        None,
                    )
                    .unwrap();
            }
            let mut call = unsafe {
                NativeCall::new(
                    &signature,
                    CallStorage { address: (&raw mut params).cast(), len: size_of::<Parameters>() },
                    None,
                    &[true],
                    &[],
                )
            }
            .unwrap();
            let outcome = unsafe { access.execute_script_function(receiver, run_fn, &mut call) };
            assert_eq!(COLLECTIONS.get(), 1);
            assert_eq!(NATIVE.get(), 1);
            assert_eq!(outcome.is_err(), fail);
            if fail {
                assert!(
                    outcome.as_ref().unwrap_err().to_string().contains("array parameter checkpoint failure")
                );
            } else {
                assert_eq!(params.result, target, "parameter element used after reentrant GC");
            }
            let result_index = if params.result.is_null() { -1 } else { unsafe { (*params.result).index } };
            unsafe {
                access
                    .property_value(
                        Hp2ValueOperation::ValueDestroy,
                        input,
                        (&raw mut params.input).cast(),
                        ptr::null_mut(),
                        0,
                        None,
                    )
                    .unwrap();
            }
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            let released = access.object_at(EXPECTED_INDEX.get()).is_null();
            assert!(released, "parameter root released after success/error");
            fs::write(root.join(format!("native-{native_run}-fail-{fail}.txt")), format!("target_index={} result_index={result_index} collections={} native_bodies={} error={:?} released={released}\n", EXPECTED_INDEX.get(), COLLECTIONS.get(), NATIVE.get(), outcome.err().map(|e| e.diagnostic().to_vec()))).unwrap();
        }
        drop(guard);
        access.remove_root(receiver);
        for f in [run_fn, hop_fn, check] {
            access.remove_root(f.cast());
        }
        HOP.set(ptr::null_mut());
        CHECK.set(ptr::null_mut());
        EMPTY_SIG.set(None);
        owner.shutdown().unwrap();
    }
}
