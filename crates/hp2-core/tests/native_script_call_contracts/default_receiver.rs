//! Saved class-context calls through the VM and compiled nested-call owner.
use super::*;

const OUTER: &str = "DefaultReceiverFixture.Suite.Outer";
const CHILD: &str = "DefaultReceiverFixture.Suite.Child";
static OUTER_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CHILD_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static CHILD_FUNCTION: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static CHILD_SCHEMA: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static DEFAULT: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static SENTINEL: Cell<i32> = const { Cell::new(-1) };
    static COLLECTIONS: Cell<usize> = const { Cell::new(0) };
    static BODIES: Cell<usize> = const { Cell::new(0) };
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}
fn log(event: &'static str) {
    LOG.with(|log| log.borrow_mut().push(event));
}

fn save(root: &Path) -> [u8; 32] {
    let source = owner(root);
    let access = source.access();
    // SAFETY: this graph and its script buffers remain live through package serialization.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("DefaultReceiverFixture", FindName::Add).unwrap(),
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
        let outer = make_function(access, suite, "Outer");
        let child = make_function(access, suite, "Child");
        (*child).function_flags |= 0x2000; // FUNC_Static
        (*suite).properties_align = 4;
        (*suite).children = outer.cast();
        (*outer.cast::<UField>()).next = child.cast();
        let mut outer_code = vec![
            hp2_core::expression_archive::token::RETURN,
            generated::EX_ClassContext as u8,
            generated::EX_ObjectConst as u8,
        ];
        outer_code.extend((*access.native_class("Object").unwrap().cast::<UObject>()).index.to_le_bytes());
        outer_code.extend(0_u16.to_le_bytes());
        outer_code.push(4);
        outer_code.push(generated::EX_FinalFunction as u8);
        outer_code.extend((*child.cast::<UObject>()).index.to_le_bytes());
        outer_code.extend([
            generated::EX_EndFunctionParms as u8,
            hp2_core::expression_archive::token::RETURN,
            generated::EX_Nothing as u8,
        ]);
        let body_hash = hash(&outer_code);
        let mut child_code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
        child_code.extend(37_i32.to_le_bytes());
        child_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut scripts = Scripts(vec![(outer, outer_code), (child, child_code)]);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/DefaultReceiverFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        source.shutdown().unwrap();
        body_hash
    }
}

unsafe fn outer_body(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODIES.set(BODIES.get() + 1);
    let default = unsafe { access.default_object(access.native_class("Object").unwrap())? };
    assert_eq!(default, DEFAULT.get());
    let mut params = 0_i32;
    let mut result = 0_i32;
    let schema = CHILD_SCHEMA.get().unwrap();
    // SAFETY: the initialized parameter and result slots live throughout the nested call.
    let mut nested = unsafe {
        NativeCall::new(
            &schema,
            CallStorage { address: (&raw mut params).cast(), len: 4 },
            Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
            &[],
            &[],
        )
    }?;
    unsafe {
        access.execute_script_function(default, CHILD_FUNCTION.get(), &mut nested)?;
    }
    call.set_int(CallValue::Return, 0, result)
}

unsafe fn pre(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    if function == CHILD_FUNCTION.get() {
        log("child-pre");
        assert_eq!(object, DEFAULT.get(), "static call must receive the exact class default buffer");
        access.collect_garbage(0, 0, &|_| Ok(()))?;
        COLLECTIONS.set(COLLECTIONS.get() + 1);
        assert!(access.object_at(SENTINEL.get()).is_null(), "collection must reclaim the unrooted sentinel");
        assert_eq!(unsafe { access.default_object(access.native_class("Object").unwrap())? }, object);
    } else {
        log("outer-pre");
    }
    Ok(ScriptPreCallDecision::Continue)
}
unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    function: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    log(match (function == CHILD_FUNCTION.get(), phase) {
        (true, ScriptScopePhase::Enter) => "child+",
        (true, ScriptScopePhase::Exit { .. }) => "child-",
        (false, ScriptScopePhase::Enter) => "outer+",
        (false, ScriptScopePhase::Exit { .. }) => "outer-",
    });
    Ok(())
}

#[test]
fn class_default_nested_static_call_matches_vm_during_collection() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("default-receiver-contract-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_sha = save(&root);
    let package_sha = hash(&fs::read(root.join("System/DefaultReceiverFixture.u")).unwrap());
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
        let outer = load(OUTER);
        let child = load(CHILD);
        assert!(!outer.is_null() && !child.is_null());
        let outer_schema = signature(
            access,
            outer,
            OUTER,
            ["DefaultReceiverFixture.Suite.Outer.ReturnValue"],
            &OUTER_FIELDS,
        );
        let child_schema = signature(
            access,
            child,
            CHILD,
            ["DefaultReceiverFixture.Suite.Child.ReturnValue"],
            &CHILD_FIELDS,
        );
        assert_eq!(unsafe { script_binding::function_profile(access, outer).unwrap().1 }, package_sha);
        CHILD_FUNCTION.set(child);
        CHILD_SCHEMA.set(Some(child_schema));
        let default = unsafe { access.default_object(access.native_class("Object").unwrap()).unwrap() };
        assert!(!default.is_null());
        assert!(!access.contains_object(default));
        DEFAULT.set(default);
        if compiled {
            let descriptors = [ScriptBindingDescriptor {
                identity: OUTER,
                package_sha256: package_sha,
                body_sha256: body_sha,
                signature: outer_schema,
                receiver_fields: &[],
                body: outer_body,
                entry: hp2_core::script_runtime::local_entry::<4, 4>,
            }];
            access.install_compiled_scripts(CATALOG.get_or_init(|| descriptors)).unwrap();
        }
        let receiver = unsafe {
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
        unsafe {
            access.add_root(receiver);
            access.add_root(outer.cast());
            access.add_root(child.cast());
        }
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
        SENTINEL.set(unsafe { (*sentinel).index });
        COLLECTIONS.set(0);
        BODIES.set(0);
        let pre_guard =
            unsafe { access.install_script_pre_observer("default-pre", &[outer, child], pre).unwrap() };
        let scope_guard =
            unsafe { access.install_script_scope_observer("default-scope", &[outer, child], scope).unwrap() };
        LOG.with(|log| log.borrow_mut().clear());
        let mut params = 0_i32;
        let mut result = 0_i32;
        unsafe {
            access
                .execute_event(receiver, outer, (&raw mut params).cast(), (&raw mut result).cast())
                .unwrap();
        }
        assert_eq!(result, 37);
        assert_eq!(COLLECTIONS.get(), 1);
        assert_eq!(BODIES.get(), usize::from(compiled));
        let events = LOG.with(|log| log.borrow().clone());
        assert_eq!(events, ["outer-pre", "outer+", "child-pre", "child+", "child-", "outer-"]);
        if compiled {
            assert_eq!(events, reference);
        } else {
            reference = events;
        }
        for invalid in [std::ptr::dangling_mut::<UObject>(), default.cast::<u8>().wrapping_add(1).cast()] {
            let mut params = 0_i32;
            let mut result = 99_i32;
            let mut call = unsafe {
                NativeCall::new(
                    &child_schema,
                    CallStorage { address: (&raw mut params).cast(), len: 4 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
                    &[],
                    &[],
                )
                .unwrap()
            };
            LOG.with(|log| log.borrow_mut().clear());
            let error = unsafe { access.execute_script_function(invalid, child, &mut call) }.unwrap_err();
            assert!(error.to_string().contains("canonical"), "unexpected rejection: {error}");
            assert_eq!(result, 99);
            assert!(LOG.with(|log| log.borrow().is_empty()));
        }
        drop(scope_guard);
        drop(pre_guard);
        access.remove_root(receiver);
        access.remove_root(outer.cast());
        access.remove_root(child.cast());
        CHILD_FUNCTION.set(ptr::null_mut());
        CHILD_SCHEMA.set(None);
        DEFAULT.set(ptr::null_mut());
        owner.shutdown().unwrap();
    }
}
