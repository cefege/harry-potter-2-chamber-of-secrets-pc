//! Return into a vector destination before a nested scope fails.
use super::super::*;
use hp2_abi::engine::generated::UStructProperty;
use hp2_core::script_aot::Frame;

const CALLER: &str = "ReturnVectorFixture.Suite.Caller";
const LEAF: &str = "ReturnVectorFixture.Suite.Leaf";
static FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! { static FAIL: Cell<bool> = const { Cell::new(false) }; }

unsafe fn vector_function(
    access: CoreAccess<'_>,
    suite: *mut UStruct,
    name: &str,
    vector: *mut UStruct,
) -> *mut UFunction {
    unsafe {
        let function = access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let field = access
            .construct_object(
                access.native_class("StructProperty").unwrap(),
                function.cast(),
                access.intern_str("ReturnValue", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*field).array_dim = 1;
        (*field).element_size = 12;
        (*field).offset = 0;
        (*field).property_flags = 0x480;
        (*field.cast::<UStructProperty>()).r#struct = vector.cast();
        (*function).function_flags = 2;
        (*function).num_parms = 1;
        (*function).parms_size = 12;
        (*function).return_value_offset = 0;
        (*function.cast::<UStruct>()).children = field.cast();
        (*function.cast::<UStruct>()).properties_size = 12;
        (*function.cast::<UStruct>()).properties_align = 4;
        function
    }
}
fn save(root: &Path) -> [u8; 32] {
    let owner = owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("ReturnVectorFixture", FindName::Add).unwrap(),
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
        let vector = access
            .find_field(
                access.native_class("Object").unwrap().cast(),
                access.intern_str("Vector", FindName::Find).unwrap(),
                access.native_class("Struct").unwrap(),
            )
            .cast::<UStruct>();
        assert!(!vector.is_null());
        let caller = vector_function(access, suite, "Caller", vector);
        let leaf = vector_function(access, suite, "Leaf", vector);
        (*suite).properties_align = 4;
        (*suite).children = caller.cast();
        (*caller.cast::<UField>()).next = leaf.cast();
        let caller_code = call_code(leaf, &[]);
        let digest = hash(&caller_code);
        let mut leaf_code = vec![
            hp2_core::expression_archive::token::RETURN,
            hp2_core::expression_archive::token::VECTOR_CONST,
        ];
        for value in [1.25_f32, -2.5, 7.0] {
            leaf_code.extend(value.to_bits().to_le_bytes());
        }
        leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut scripts = Scripts(vec![(caller, caller_code), (leaf, leaf_code)]);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/ReturnVectorFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        digest
    }
}
unsafe fn body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let target = f.resolve_exact(object, LEAF)?;
        f.invoke_return::<12, 12>(target, object, 1, 6, None, |_| Ok(()))
    }
}
unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if matches!(phase, ScriptScopePhase::Exit { succeeded: true }) && FAIL.get() {
        Err(RuntimeError::new("vector fixture exit"))
    } else {
        Ok(())
    }
}
#[test]
fn vector_return_survives_failed_callee_exit() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("return-vector-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_sha = save(&root);
    let package_sha = hash(&fs::read(root.join("System/ReturnVectorFixture.u")).unwrap());
    let mut reference = Vec::new();
    for compiled in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(access.native_class("Function").unwrap(), ptr::null_mut(), &text(name), 1)
                .unwrap()
                .cast::<UFunction>()
        };
        let caller = load(CALLER);
        let leaf = load(LEAF);
        if compiled {
            let field = unsafe { (*caller.cast::<UStruct>()).children.cast::<UProperty>() };
            let fields = FIELDS.get_or_init(|| {
                [ScriptFieldDescriptor {
                    identity: "ReturnVectorFixture.Suite.Caller.ReturnValue",
                    kind: "Core.StructProperty",
                    offset: 0,
                    element_size: 12,
                    array_dim: 1,
                    property_flags: unsafe { (*field).property_flags.into() },
                    bit_mask: 0,
                    type_identity: Some("Core.Object.Vector"),
                    inner: None,
                    fixed_count: None,
                }]
            });
            let schema = ScriptSignature {
                properties_size: 12,
                properties_align: 4,
                parms_size: 12,
                num_parms: 1,
                return_value_offset: 0,
                function_flags: unsafe { (*caller).function_flags },
                fields,
            };
            access
                .install_compiled_scripts(CATALOG.get_or_init(|| {
                    [ScriptBindingDescriptor {
                        identity: CALLER,
                        package_sha256: package_sha,
                        body_sha256: body_sha,
                        signature: schema,
                        receiver_fields: &[],
                        body,
                        entry: hp2_core::script_runtime::local_entry::<12, 4>,
                    }]
                }))
                .unwrap();
        }
        let object = unsafe {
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
        let guard = unsafe { access.install_script_scope_observer("vector-exit", &[leaf], scope).unwrap() };
        for (case, fail) in [false, true].into_iter().enumerate() {
            FAIL.set(fail);
            let mut params = [0_f32; 3];
            let mut result = [-1_f32; 3];
            let outcome = unsafe {
                access.execute_event(object, caller, params.as_mut_ptr().cast(), result.as_mut_ptr().cast())
            };
            let actual = (outcome.is_err(), result.map(f32::to_bits));
            assert_eq!(actual, (fail, [1.25_f32, -2.5, 7.0].map(f32::to_bits)));
            if compiled {
                assert_eq!(actual, reference[case]);
            } else {
                reference.push(actual);
            }
        }
        drop(guard);
        owner.shutdown().unwrap();
    }
    FAIL.set(false);
}
