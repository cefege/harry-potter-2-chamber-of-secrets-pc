//! A newly-created return survives a collecting callee exit, even when exit fails.
use super::super::*;
use hp2_abi::engine::generated::UObjectProperty;
use hp2_core::script_aot::Frame;
use std::mem::size_of;

const CALLER: &str = "ReturnObjectFixture.Suite.Caller";
const LEAF: &str = "ReturnObjectFixture.Suite.Leaf";
static FIELDS: [OnceLock<[ScriptFieldDescriptor; 1]>; 2] = [const { OnceLock::new() }; 2];
static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
thread_local! {
    static BEFORE: RefCell<Vec<*mut UObject>> = const { RefCell::new(Vec::new()) };
    static RETURNED_OBJECT: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static SENTINEL: Cell<i32> = const { Cell::new(-1) };
    static RETURNED: Cell<i32> = const { Cell::new(-1) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
}
unsafe fn function(access: CoreAccess<'_>, suite: *mut UStruct, name: &str) -> *mut UFunction {
    unsafe {
        let f = access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let p = access
            .construct_object(
                access.native_class("ObjectProperty").unwrap(),
                f.cast(),
                access.intern_str("ReturnValue", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*p).array_dim = 1;
        (*p).element_size = size_of::<*mut UObject>() as i32;
        (*p).offset = 0;
        (*p).property_flags = 0x480;
        (*p.cast::<UObjectProperty>()).property_class = access.native_class("Object").unwrap().cast();
        (*f).function_flags = 2;
        (*f).num_parms = 1;
        (*f).parms_size = size_of::<*mut UObject>() as u16;
        (*f).return_value_offset = 0;
        (*f.cast::<UStruct>()).children = p.cast();
        (*f.cast::<UStruct>()).properties_size = size_of::<*mut UObject>() as i32;
        (*f.cast::<UStruct>()).properties_align = 4;
        f
    }
}
fn save(root: &Path) -> [[u8; 32]; 2] {
    let owner = owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("ReturnObjectFixture", FindName::Add).unwrap(),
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
        let caller = function(access, suite, "Caller");
        let leaf = function(access, suite, "Leaf");
        (*suite).properties_align = 4;
        (*suite).children = caller.cast();
        (*caller.cast::<UField>()).next = leaf.cast();
        let caller_code = call_code(leaf, &[]);
        let mut leaf_code = vec![
            hp2_core::expression_archive::token::RETURN,
            generated::EX_New as u8,
            generated::EX_NoObject as u8,
            generated::EX_NameConst as u8,
        ];
        leaf_code.extend(0_i32.to_le_bytes());
        leaf_code.push(generated::EX_IntZero as u8);
        leaf_code.push(generated::EX_ObjectConst as u8);
        leaf_code.extend((*access.native_class("Object").unwrap().cast::<UObject>()).index.to_le_bytes());
        leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let hashes = [hash(&caller_code), hash(&leaf_code)];
        let mut scripts = Scripts(vec![(caller, caller_code), (leaf, leaf_code)]);
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/ReturnObjectFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}
unsafe fn caller_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let leaf = f.resolve_exact(object, LEAF)?;
        f.invoke_return::<8, 8>(leaf, object, 1, 6, None, |_| Ok(()))
    }
}
unsafe fn leaf_body(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let object = unsafe {
        access.construct_object(
            access.native_class("Object")?,
            access.transient_package(),
            0,
            0,
            ptr::null_mut(),
        )?
    };
    unsafe { call.set_object(CallValue::Return, 0, object) }
}
unsafe fn scope(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if matches!(phase, ScriptScopePhase::Exit { succeeded: true }) {
        // The forwarded destination may be private scratch, not the caller's
        // uninitialized output. Identify the new object without rooting it.
        let class = access.native_class("Object")?;
        let candidates = BEFORE.with(|before| {
            let before = before.borrow();
            (0..access.object_count())
                .map(|index| access.object_at(index))
                .filter(|&object| {
                    !object.is_null()
                        && !before.contains(&object)
                        && unsafe {
                            (*object).class == class.cast()
                                && (*object).outer == access.transient_package().cast()
                        }
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(candidates.len(), 1, "the leaf created exactly one transient Object");
        let returned = candidates[0];
        RETURNED_OBJECT.set(returned);
        let index = unsafe { (*returned).index };
        RETURNED.set(index);
        access.collect_garbage(0, 0, &|_| Ok(()))?;
        assert_eq!(access.object_at(index), returned, "only the forwarded result roots the new object");
        assert!(access.object_at(SENTINEL.get()).is_null(), "collection ran");
        if FAIL.get() {
            return Err(RuntimeError::new("object exit failure"));
        }
    }
    Ok(())
}
#[test]
fn forwarded_new_object_survives_collecting_exit_and_exit_error() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("return-object-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/ReturnObjectFixture.u")).unwrap());
    for mode in 0..4 {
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
        let descriptors = [caller, leaf].map(|f| unsafe {
            let index = usize::from(f == leaf);
            let identity = if index == 0 { CALLER } else { LEAF };
            let field_identity = if index == 0 {
                "ReturnObjectFixture.Suite.Caller.ReturnValue"
            } else {
                "ReturnObjectFixture.Suite.Leaf.ReturnValue"
            };
            let p = (*f.cast::<UStruct>()).children.cast::<UProperty>();
            let fields = FIELDS[index].get_or_init(|| {
                [ScriptFieldDescriptor {
                    identity: field_identity,
                    kind: "Core.ObjectProperty",
                    offset: 0,
                    element_size: size_of::<*mut UObject>(),
                    array_dim: 1,
                    property_flags: (*p).property_flags.into(),
                    bit_mask: 0,
                    type_identity: Some("Core.Object"),
                    inner: None,
                    fixed_count: None,
                }]
            });
            let signature = ScriptSignature {
                properties_size: size_of::<*mut UObject>(),
                properties_align: 4,
                parms_size: size_of::<*mut UObject>() as u16,
                num_parms: 1,
                return_value_offset: 0,
                function_flags: (*f).function_flags,
                fields,
            };
            ScriptBindingDescriptor {
                identity,
                package_sha256: package_sha,
                body_sha256: hashes[index],
                signature,
                receiver_fields: &[],
                body: if index == 0 { caller_body } else { leaf_body },
                entry: hp2_core::script_runtime::local_entry::<8, 4>,
            }
        });
        let catalog = CATALOG.get_or_init(|| descriptors);
        match mode {
            1 => access.install_compiled_scripts(&catalog[..1]).unwrap(),
            2 => access.install_compiled_scripts(&catalog[1..]).unwrap(),
            3 => access.install_compiled_scripts(catalog).unwrap(),
            _ => {}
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
            for object in [receiver, caller.cast(), leaf.cast()] {
                access.add_root(object);
            }
        }
        let guard = unsafe { access.install_script_scope_observer("object-exit", &[leaf], scope).unwrap() };
        for fail in [false, true] {
            for output_only in [false, true] {
                FAIL.set(fail);
                RETURNED.set(-1);
                RETURNED_OBJECT.set(ptr::null_mut());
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
                BEFORE.with(|before| {
                    *before.borrow_mut() = (0..access.object_count())
                        .map(|index| access.object_at(index))
                        .filter(|object| !object.is_null())
                        .collect();
                });
                let mut params = ptr::null_mut::<UObject>();
                let mut output = MaybeUninit::<*mut UObject>::uninit();
                let outcome = unsafe {
                    if output_only {
                        let mut call = NativeCall::new_output(
                            &catalog[0].signature,
                            CallStorage { address: (&raw mut params).cast(), len: size_of::<*mut UObject>() },
                            CallStorage {
                                address: output.as_mut_ptr().cast(),
                                len: size_of::<*mut UObject>(),
                            },
                            &[],
                            &[],
                        )
                        .unwrap();
                        let outcome = access.execute_script_function(receiver, caller, &mut call);
                        assert!(
                            call.return_is_initialized(),
                            "mode={mode} fail={fail}: nested return was published"
                        );
                        outcome
                    } else {
                        output.write(ptr::null_mut());
                        access.execute_event(
                            receiver,
                            caller,
                            (&raw mut params).cast(),
                            output.as_mut_ptr().cast(),
                        )
                    }
                };
                assert_eq!(outcome.is_err(), fail, "mode={mode} output_only={output_only}");
                if fail {
                    assert!(outcome.unwrap_err().to_string().contains("object exit failure"));
                }
                let returned = unsafe { output.assume_init() };
                assert_eq!(returned, RETURNED_OBJECT.get());
                assert_eq!(access.object_at(RETURNED.get()), returned);
                assert!(!returned.is_null());
                access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                assert!(access.object_at(RETURNED.get()).is_null(), "return root ends with the call");
            }
        }
        drop(guard);
        for object in [receiver, caller.cast(), leaf.cast()] {
            access.remove_root(object);
        }
        owner.shutdown().unwrap();
    }
    FAIL.set(false);
}
