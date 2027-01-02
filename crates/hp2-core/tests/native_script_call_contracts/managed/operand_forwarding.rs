//! Saved VM condition forwarding through a compiled wrapper and a raw body writer.
use super::super::*;
use hp2_abi::engine::generated::FFrame;
use hp2_core::script_aot::Frame;

static FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static RESULT: Cell<*mut i32> = const { Cell::new(ptr::null_mut()) };
    static OBSERVED: Cell<i32> = const { Cell::new(-1) };
}

fn save(root: &Path) -> [u8; 32] {
    let owner = owner(root);
    let access = owner.access();
    let digest = unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("OperandForwardFixture", FindName::Add).unwrap(),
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
        let caller = make_function(access, suite, "Caller");
        let wrapper = make_function(access, suite, "Wrapper");
        let leaf = make_function(access, suite, "Leaf");
        (*suite).properties_align = 4;
        (*suite).children = caller.cast();
        (*caller.cast::<UField>()).next = wrapper.cast();
        (*wrapper.cast::<UField>()).next = leaf.cast();
        let mut caller_code = vec![generated::EX_JumpIfNot as u8, 0, 0, generated::EX_FinalFunction as u8];
        caller_code.extend((*wrapper.cast::<UObject>()).index.to_le_bytes());
        caller_code.push(generated::EX_EndFunctionParms as u8);
        caller_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8]);
        caller_code.extend(22_i32.to_le_bytes());
        let false_target = u16::try_from(caller_code.len()).unwrap().to_le_bytes();
        caller_code[1..3].copy_from_slice(&false_target);
        caller_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8]);
        caller_code.extend(11_i32.to_le_bytes());
        caller_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let wrapper_code = call_code(leaf, &[]);
        let mut leaf_code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
        leaf_code.extend(1_i32.to_le_bytes());
        leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = hash(&wrapper_code);
        let mut scripts = Scripts(vec![(caller, caller_code), (wrapper, wrapper_code), (leaf, leaf_code)]);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/OperandForwardFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        digest
    };
    owner.shutdown().unwrap();
    digest
}

unsafe fn compiled_wrapper(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let frame = Frame::enter(access, object, function, call);
        frame.step()?;
        let leaf = frame.resolve_exact(object, "OperandForwardFixture.Suite.Leaf")?;
        frame.invoke_return::<4, 4>(leaf, object, 1, 6, None, |_| Ok(()))
    }
}
unsafe fn raw_leaf(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *mut FFrame,
    result: *mut std::ffi::c_void,
) -> RuntimeResult<ScriptPreCallDecision> {
    RESULT.set(result.cast());
    unsafe {
        result.cast::<i32>().write_unaligned(1);
    }
    if FAIL.get() {
        return Err(RuntimeError::new("raw scalar failure"));
    }
    Ok(ScriptPreCallDecision::Consume)
}
unsafe fn observe(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if matches!(phase, ScriptScopePhase::Exit { .. }) {
        OBSERVED.set(unsafe { RESULT.get().read_unaligned() });
        access.collect_garbage(0, 0, &|_| Ok(()))?;
    }
    Ok(())
}

#[test]
fn constructed_vm_condition_preserves_raw_replacement_write() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("operand-forward-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_sha = save(&root);
    let package_sha = hash(&fs::read(root.join("System/OperandForwardFixture.u")).unwrap());
    for compiled in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(&format!("OperandForwardFixture.Suite.{name}")),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        let caller = load("Caller");
        let wrapper = load("Wrapper");
        let leaf = load("Leaf");
        if compiled {
            let identity = "OperandForwardFixture.Suite.Wrapper";
            let signature = signature(
                access,
                wrapper,
                identity,
                ["OperandForwardFixture.Suite.Wrapper.ReturnValue"],
                &FIELDS,
            );
            let descriptors = [ScriptBindingDescriptor {
                identity,
                package_sha256: package_sha,
                body_sha256: body_sha,
                signature,
                receiver_fields: &[],
                body: compiled_wrapper,
                entry: hp2_core::script_runtime::local_entry::<4, 4>,
            }];
            access.install_compiled_scripts(CATALOG.get_or_init(|| descriptors)).unwrap();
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
        unsafe {
            for value in [object, caller.cast(), wrapper.cast(), leaf.cast()] {
                access.add_root(value);
            }
        }
        let observer =
            unsafe { access.install_script_scope_observer("operand-leaf", &[leaf], observe).unwrap() };
        let replacement = unsafe {
            access.install_script_result_body_replacement("operand-raw-leaf", &[leaf], raw_leaf).unwrap()
        };
        for fail in [false, true] {
            FAIL.set(fail);
            RESULT.set(ptr::null_mut());
            OBSERVED.set(-1);
            let mut params = 0_i32;
            let mut result = 77_i32;
            let outcome = unsafe {
                access.execute_event(object, caller, (&raw mut params).cast(), (&raw mut result).cast())
            };
            assert_eq!(outcome.is_err(), fail, "compiled={compiled}");
            assert_eq!(OBSERVED.get(), 1, "compiled={compiled} fail={fail}");
            assert_eq!(result, if fail { 77 } else { 22 }, "compiled={compiled}");
        }
        drop(replacement);
        drop(observer);
        RESULT.set(ptr::null_mut());
        for value in [object, caller.cast(), wrapper.cast(), leaf.cast()] {
            access.remove_root(value);
        }
        owner.shutdown().unwrap();
    }
}
