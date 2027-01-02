//! Differential return-result forwarding through the real saved-script VM and Frame.
use super::super::*;
use hp2_core::script_aot::{Frame, cv, rd};

const NAMES: [&str; 10] = [
    "Direct",
    "Context",
    "NullContext",
    "NullContextZero",
    "ClassContext",
    "NullClass",
    "NullClassZero",
    "Cast",
    "Arithmetic",
    "Argument",
];
const IDS: [&str; 10] = [
    "ReturnForwardFixture.Suite.Direct",
    "ReturnForwardFixture.Suite.Context",
    "ReturnForwardFixture.Suite.NullContext",
    "ReturnForwardFixture.Suite.NullContextZero",
    "ReturnForwardFixture.Suite.ClassContext",
    "ReturnForwardFixture.Suite.NullClass",
    "ReturnForwardFixture.Suite.NullClassZero",
    "ReturnForwardFixture.Suite.Cast",
    "ReturnForwardFixture.Suite.Arithmetic",
    "ReturnForwardFixture.Suite.Argument",
];
const FIELDS: [&str; 10] = [
    "ReturnForwardFixture.Suite.Direct.ReturnValue",
    "ReturnForwardFixture.Suite.Context.ReturnValue",
    "ReturnForwardFixture.Suite.NullContext.ReturnValue",
    "ReturnForwardFixture.Suite.NullContextZero.ReturnValue",
    "ReturnForwardFixture.Suite.ClassContext.ReturnValue",
    "ReturnForwardFixture.Suite.NullClass.ReturnValue",
    "ReturnForwardFixture.Suite.NullClassZero.ReturnValue",
    "ReturnForwardFixture.Suite.Cast.ReturnValue",
    "ReturnForwardFixture.Suite.Arithmetic.ReturnValue",
    "ReturnForwardFixture.Suite.Argument.ReturnValue",
];
static SCHEMAS: [OnceLock<[ScriptFieldDescriptor; 1]>; 10] = [const { OnceLock::new() }; 10];
static CATALOG: OnceLock<Vec<ScriptBindingDescriptor>> = OnceLock::new();
thread_local! {
    static FUNCTIONS: Cell<[*mut UFunction; 10]> = const { Cell::new([ptr::null_mut(); 10]) };
    static LEAF: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static FAILURE: Cell<u8> = const { Cell::new(0) };
    static EVENTS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn save(root: &Path) -> [[u8; 32]; 10] {
    let owner = owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("ReturnForwardFixture", FindName::Add).unwrap(),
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
        let callers: [*mut UFunction; 10] = NAMES.map(|name| make_function(access, suite, name));
        let leaf = make_function(access, suite, "Leaf");
        let sink = make_function(access, suite, "Sink");
        let sink_return = (*sink.cast::<UStruct>()).children.cast::<UProperty>();
        let sink_input = int_out_parameter(access, sink, "Input", 0, sink_return.cast());
        (*sink_input).property_flags = 0x80;
        (*sink_return).offset = 4;
        (*sink.cast::<UStruct>()).children = sink_input.cast();
        (*sink.cast::<UStruct>()).properties_size = 8;
        (*sink).parms_size = 8;
        (*sink).num_parms = 2;
        (*sink).return_value_offset = 4;
        (*leaf).function_flags |= 0x2000;
        (*suite).properties_align = 4;
        (*suite).children = callers[0].cast();
        for pair in callers.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*callers[9].cast::<UField>()).next = leaf.cast();
        (*leaf.cast::<UField>()).next = sink.cast();
        let mut scripts = Vec::new();
        let mut hashes = [[0; 32]; 10];
        for (n, caller) in callers.into_iter().enumerate() {
            let mut code = vec![hp2_core::expression_archive::token::RETURN];
            if (1..=6).contains(&n) {
                code.push(if n >= 4 {
                    generated::EX_ClassContext as u8
                } else {
                    generated::EX_Context as u8
                });
                if n == 1 {
                    code.push(generated::EX_Self as u8);
                } else if n == 4 {
                    code.push(generated::EX_ObjectConst as u8);
                    code.extend(
                        (*access.native_class("Object").unwrap().cast::<UObject>()).index.to_le_bytes(),
                    );
                } else {
                    code.push(generated::EX_NoObject as u8);
                }
                code.extend(6_u16.to_le_bytes());
                code.push(if n == 3 || n == 6 { 0 } else { 4 });
            }
            if n == 7 {
                code.extend([69, 64]);
            } // float-to-int(int-to-float(Leaf()))
            if n == 8 {
                code.push(146);
            } // int addition, evaluated through argument scratch
            if n == 9 {
                code.push(generated::EX_FinalFunction as u8);
                code.extend((*sink.cast::<UObject>()).index.to_le_bytes());
            }
            code.push(generated::EX_FinalFunction as u8);
            code.extend((*leaf.cast::<UObject>()).index.to_le_bytes());
            code.push(generated::EX_EndFunctionParms as u8);
            if n == 8 {
                code.push(generated::EX_IntConst as u8);
                code.extend(1_i32.to_le_bytes());
                code.push(generated::EX_EndFunctionParms as u8);
            }
            if n == 9 {
                code.push(generated::EX_EndFunctionParms as u8);
            }
            code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
            hashes[n] = hash(&code);
            scripts.push((caller, code));
        }
        let mut leaf_code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
        leaf_code.extend(37_i32.to_le_bytes());
        leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        scripts.push((leaf, leaf_code));
        let mut sink_code =
            vec![hp2_core::expression_archive::token::RETURN, generated::EX_LocalVariable as u8];
        sink_code.extend((*sink_input.cast::<UObject>()).index.to_le_bytes());
        sink_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        scripts.push((sink, sink_code));
        let mut scripts = Scripts(scripts);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/ReturnForwardFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}

unsafe fn body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        let n = FUNCTIONS.get().iter().position(|candidate| *candidate == function).unwrap();
        if n == 9 {
            let sink = f.resolve_exact(object, "ReturnForwardFixture.Suite.Sink")?;
            return f.invoke_return::<8, 4>(sink, object, 0, 0, None, |args| {
                let leaf = f.resolve_exact(object, "ReturnForwardFixture.Suite.Leaf")?;
                let value = f.invoke::<_, 4, 4>(
                    leaf,
                    object,
                    0,
                    0,
                    None,
                    |_| Ok(()),
                    |address, _| rd::<i32>(address),
                )?;
                args.int(value)
            });
        }
        if n >= 7 {
            let target = f.resolve_exact(object, "ReturnForwardFixture.Suite.Leaf")?;
            let value =
                f.invoke::<_, 4, 4>(target, object, 0, 0, None, |_| Ok(()), |address, _| rd::<i32>(address))?;
            let result = if n == 7 {
                cv::float_to_int(cv::int_to_float(value))
            } else {
                hp2_core::vm_scalar::integer(146, value, 1, 0)
            };
            return f.ret_int(result);
        }
        let receiver = match n {
            0 | 1 => object,
            4 => access.native_class("Object")?.cast(),
            _ => ptr::null_mut(),
        };
        if receiver.is_null() {
            if n >= 4 {
                f.none_class(3)?;
            } else {
                f.none_context(3)?;
            }
            f.note("");
            if n != 3 && n != 6 {
                f.clear_return()?;
            }
            return Ok(());
        }
        let receiver = if n == 4 { f.class_default(receiver)? } else { receiver };
        let target = f.resolve_exact(receiver, "ReturnForwardFixture.Suite.Leaf")?;
        f.invoke_return::<4, 4>(target, receiver, 0, 0, None, |_| Ok(()))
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
    match phase {
        ScriptScopePhase::Enter => {
            EVENTS.with(|events| events.borrow_mut().push("enter"));
            if FAILURE.get() == 1 {
                return Err(RuntimeError::new("forward fixture enter"));
            }
        }
        ScriptScopePhase::Exit { .. } => {
            EVENTS.with(|events| events.borrow_mut().push("exit"));
            if FAILURE.get() == 2 {
                return Err(RuntimeError::new("forward fixture exit"));
            }
        }
    }
    Ok(())
}

#[test]
fn direct_and_context_returns_preserve_partial_scalar_effects() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("return-forward-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/ReturnForwardFixture.u")).unwrap());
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
        let functions = IDS.map(load);
        let leaf = load("ReturnForwardFixture.Suite.Leaf");
        FUNCTIONS.set(functions);
        LEAF.set(leaf);
        if compiled {
            let catalog = CATALOG.get_or_init(|| {
                functions
                    .iter()
                    .enumerate()
                    .map(|(n, function)| {
                        let schema = signature(access, *function, IDS[n], [FIELDS[n]], &SCHEMAS[n]);
                        ScriptBindingDescriptor {
                            identity: IDS[n],
                            package_sha256: package_sha,
                            body_sha256: hashes[n],
                            signature: schema,
                            receiver_fields: &[],
                            body,
                            entry: hp2_core::script_runtime::local_entry::<4, 4>,
                        }
                    })
                    .collect()
            });
            access.install_compiled_scripts(catalog).unwrap();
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
        let guard =
            unsafe { access.install_script_scope_observer("return-forward", &[leaf], scope).unwrap() };
        let mut case = 0;
        for (n, function) in functions.into_iter().enumerate() {
            for failure in 0..=2 {
                FAILURE.set(failure);
                EVENTS.with(|events| events.borrow_mut().clear());
                let mut params = 0_i32;
                let mut result = -17_i32;
                let outcome = unsafe {
                    access.execute_event(object, function, (&raw mut params).cast(), (&raw mut result).cast())
                };
                let events = EVENTS.with(|events| events.borrow().clone());
                let actual = (outcome.is_err(), result, events);
                let null = matches!(n, 2 | 3 | 5 | 6);
                let expected = if null {
                    if n == 3 || n == 6 { -17 } else { 0 }
                } else if failure == 1 || (n >= 7 && failure == 2) {
                    -17
                } else if n == 8 {
                    38
                } else {
                    37
                };
                assert_eq!(actual.0, !null && failure != 0, "{} failure={failure}", NAMES[n]);
                assert_eq!(actual.1, expected, "{} failure={failure}", NAMES[n]);
                if compiled {
                    assert_eq!(actual, reference[case], "{} failure={failure}", NAMES[n]);
                } else {
                    reference.push(actual);
                }
                case += 1;
            }
        }
        drop(guard);
        FAILURE.set(0);
        FUNCTIONS.set([ptr::null_mut(); 10]);
        LEAF.set(ptr::null_mut());
        owner.shutdown().unwrap();
    }
}
