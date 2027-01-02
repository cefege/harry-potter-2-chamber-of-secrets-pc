//! Admission and sticky-singular behavior through saved VM and compiled functions.
use super::*;

const IDENTITY: &str = "AdmissionFixture.Suite.Work";
const SINGULAR: u32 = hp2_core::vm_dispatch::FUNC_SINGULAR;
static FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static FAIL_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
thread_local! {
    static SIGNATURE: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static CONSUME: Cell<bool> = const { Cell::new(false) };
    static REENTER: Cell<bool> = const { Cell::new(false) };
    static FAIL_SCOPE_EXIT: Cell<bool> = const { Cell::new(false) };
    static FAIL_FUNCTION_EXIT: Cell<bool> = const { Cell::new(false) };
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn save(root: &Path) -> [[u8; 32]; 2] {
    let source = owner(root);
    let access = source.access();
    // SAFETY: the public metadata graph and borrowed script survive until save completes.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("AdmissionFixture", FindName::Add).unwrap(),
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
        let function = access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str("Work", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let value = int_out_parameter(access, function, "Value", 0, ptr::null_mut());
        (*suite).properties_align = 4;
        (*suite).children = function.cast();
        (*function.cast::<UStruct>()).children = value.cast();
        (*function.cast::<UStruct>()).properties_size = 4;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function).function_flags = 2 | SINGULAR;
        let failing = access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str("Fail", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let failing_value = int_out_parameter(access, failing, "Value", 0, ptr::null_mut());
        (*function.cast::<UField>()).next = failing.cast();
        (*failing.cast::<UStruct>()).children = failing_value.cast();
        (*failing.cast::<UStruct>()).properties_size = 4;
        (*failing.cast::<UStruct>()).properties_align = 4;
        (*failing).function_flags = 2 | SINGULAR;
        (*failing).num_parms = 1;
        (*failing).parms_size = 4;
        (*failing).return_value_offset = u16::MAX;
        (*function).num_parms = 1;
        (*function).parms_size = 4;
        (*function).return_value_offset = u16::MAX;
        let mut code = vec![generated::EX_Let as u8, generated::EX_LocalVariable as u8];
        code.extend((*value.cast::<UObject>()).index.to_le_bytes());
        code.push(generated::EX_IntConst as u8);
        code.extend(42_i32.to_le_bytes());
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut fail_code = vec![generated::EX_Let as u8, generated::EX_LocalVariable as u8];
        fail_code.extend((*failing_value.cast::<UObject>()).index.to_le_bytes());
        fail_code.push(generated::EX_IntConst as u8);
        fail_code.extend(42_i32.to_le_bytes());
        fail_code.push(generated::EX_Assert as u8);
        fail_code.extend(1_u16.to_le_bytes());
        fail_code.push(generated::EX_False as u8);
        fail_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = [hash(&code), hash(&fail_code)];
        let mut scripts = Scripts(vec![(function, code), (failing, fail_code)]);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: code.as_mut_ptr().cast(),
                num: code.len().try_into().unwrap(),
                max: code.len().try_into().unwrap(),
            };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/AdmissionFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        source.shutdown().unwrap();
        digest
    }
}

unsafe fn body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    LOG.with(|log| log.borrow_mut().push("body"));
    call.set_int(CallValue::Argument(0), 0, 42)
}

unsafe fn pre(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    LOG.with(|log| log.borrow_mut().push("pre"));
    Ok(if CONSUME.get() { ScriptPreCallDecision::Consume } else { ScriptPreCallDecision::Continue })
}

unsafe fn failing_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    call.set_int(CallValue::Argument(0), 0, 42)?;
    Err(RuntimeError::new("Script assertion failed"))
}

unsafe fn scope(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    match phase {
        ScriptScopePhase::Enter => {
            LOG.with(|log| log.borrow_mut().push("scope+"));
            if REENTER.replace(false) {
                let signature = SIGNATURE.get().unwrap();
                let mut nested = 73_i32;
                // SAFETY: the canonical receiver and function and the initialized stack slot live across synchronous reentry.
                let mut call = unsafe {
                    NativeCall::new(
                        &signature,
                        CallStorage { address: (&raw mut nested).cast(), len: 4 },
                        None,
                        &[true],
                        &[],
                    )?
                };
                unsafe {
                    access.execute_script_function(object, function, &mut call)?;
                }
                assert_eq!(nested, 73, "singular reentry must not execute the nested body");
            }
        }
        ScriptScopePhase::Exit { .. } => {
            LOG.with(|log| log.borrow_mut().push("scope-"));
            if FAIL_SCOPE_EXIT.get() {
                return Err(RuntimeError::new("admission scope exit failure"));
            }
        }
    }
    Ok(())
}

fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let phase = match event {
        VmObservation::CompiledCall { phase, .. } => phase,
        VmObservation::FunctionEnter { .. } => CompiledCallPhase::FunctionEnter,
        VmObservation::FunctionExit { .. } => CompiledCallPhase::FunctionExit,
        VmObservation::ScriptCallEnter { .. } => CompiledCallPhase::ScriptCallEnter,
        VmObservation::ScriptCallExit { .. } => CompiledCallPhase::ScriptCallExit,
        _ => return Ok(()),
    };
    let label = match phase {
        CompiledCallPhase::FunctionEnter => "function+",
        CompiledCallPhase::FunctionExit => "function-",
        CompiledCallPhase::ScriptCallEnter => "script+",
        CompiledCallPhase::ScriptCallExit => "script-",
    };
    LOG.with(|log| log.borrow_mut().push(label));
    if phase == CompiledCallPhase::FunctionExit && FAIL_FUNCTION_EXIT.get() {
        return Err(RuntimeError::new("admission function exit failure"));
    }
    Ok(())
}

#[test]
fn void_consumption_singular_reentry_and_error_admission_match_vm() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("admission-call-contract-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_sha = save(&root);
    let package_sha = hash(&fs::read(root.join("System/AdmissionFixture.u")).unwrap());
    let mut reference = Vec::new();
    for compiled in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        // SAFETY: the function is loaded from the freshly saved canonical package.
        let function = unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(IDENTITY),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        assert!(!function.is_null());
        let schema = signature(access, function, IDENTITY, ["AdmissionFixture.Suite.Work.Value"], &FIELDS);
        let failing = unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text("AdmissionFixture.Suite.Fail"),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        assert!(!failing.is_null());
        let fail_schema = signature(
            access,
            failing,
            "AdmissionFixture.Suite.Fail",
            ["AdmissionFixture.Suite.Fail.Value"],
            &FAIL_FIELDS,
        );
        assert_eq!(schema.function_flags & SINGULAR, SINGULAR);
        assert_eq!(unsafe { script_binding::function_profile(access, function).unwrap().1 }, package_sha);
        SIGNATURE.set(Some(schema));
        if compiled {
            let descriptors = [
                ScriptBindingDescriptor {
                    identity: IDENTITY,
                    package_sha256: package_sha,
                    body_sha256: body_sha[0],
                    signature: schema,
                    receiver_fields: &[],
                    body,
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "AdmissionFixture.Suite.Fail",
                    package_sha256: package_sha,
                    body_sha256: body_sha[1],
                    signature: fail_schema,
                    receiver_fields: &[],
                    body: failing_body,
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                },
            ];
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
        let pre_guard = unsafe {
            access.install_script_pre_observer("admission-pre", &[function, failing], pre).unwrap()
        };
        let scope_guard = unsafe {
            access.install_script_scope_observer("admission-scope", &[function, failing], scope).unwrap()
        };
        access.set_vm_observer(Some(observe));
        let mut case = 0;
        for nested in [false, true] {
            for scenario in 0..4 {
                CONSUME.set(scenario == 0);
                REENTER.set(scenario == 1);
                FAIL_SCOPE_EXIT.set(scenario == 2);
                FAIL_FUNCTION_EXIT.set(scenario == 3);
                LOG.with(|log| log.borrow_mut().clear());
                let mut parameter = 7_i32;
                let mut destination = 99_i32;
                let outcome = unsafe {
                    if nested {
                        let outs = [OutDestination {
                            argument: 0,
                            storage: CallStorage { address: (&raw mut destination).cast(), len: 4 },
                            bit_mask: 0,
                        }];
                        let mut call = NativeCall::new(
                            &schema,
                            CallStorage { address: (&raw mut parameter).cast(), len: 4 },
                            None,
                            &[true],
                            &outs,
                        )
                        .unwrap();
                        access.execute_script_function(object, function, &mut call)
                    } else {
                        access.execute_event(object, function, (&raw mut parameter).cast(), ptr::null_mut())
                    }
                };
                if scenario >= 2 {
                    let error = outcome.unwrap_err().to_string();
                    assert!(
                        error.contains(if scenario == 2 {
                            "admission scope exit failure"
                        } else {
                            "admission function exit failure"
                        }),
                        "{error}"
                    );
                } else {
                    outcome.unwrap();
                }
                assert_eq!(
                    parameter,
                    if scenario == 0 { 7 } else { 42 },
                    "body effects, including error partial effects"
                );
                assert_eq!(
                    destination,
                    if nested && scenario == 1 {
                        42
                    } else if nested && scenario == 0 {
                        7
                    } else {
                        99
                    },
                    "nested out copyback occurs only on success"
                );
                assert_eq!(
                    unsafe { (*object).object_flags & SINGULAR != 0 },
                    scenario >= 2,
                    "singular stays sticky only on failure"
                );
                let mut log = LOG.with(|log| log.borrow().clone());
                if compiled {
                    assert_eq!(
                        log.iter().filter(|&&entry| entry == "body").count(),
                        usize::from(scenario != 0)
                    );
                }
                log.retain(|entry| *entry != "body");
                let mut expected = Vec::new();
                if nested {
                    expected.push("script+");
                }
                expected.extend(["function+", "pre"]);
                if scenario != 0 {
                    expected.push("scope+");
                    if scenario == 1 {
                        expected.extend(["script+", "script-"]);
                    }
                    expected.push("scope-");
                }
                if scenario != 2 {
                    expected.push("function-");
                }
                if nested && scenario < 2 {
                    expected.push("script-");
                }
                assert_eq!(log, expected, "nested={nested} scenario={scenario}");
                if compiled {
                    assert_eq!(log, reference[case], "VM and compiled observation order");
                } else {
                    reference.push(log);
                }
                if scenario >= 2 {
                    FAIL_SCOPE_EXIT.set(false);
                    FAIL_FUNCTION_EXIT.set(false);
                    LOG.with(|log| log.borrow_mut().clear());
                    let mut suppressed = 11_i32;
                    unsafe {
                        access
                            .execute_event(object, function, (&raw mut suppressed).cast(), ptr::null_mut())
                            .unwrap();
                    }
                    assert_eq!(suppressed, 11, "sticky singular suppresses the next call");
                    assert!(
                        LOG.with(|log| log.borrow().is_empty()),
                        "suppressed entry has no hooks or function phases"
                    );
                    unsafe {
                        (*object).object_flags &= !SINGULAR;
                    }
                }
                case += 1;
            }
        }
        CONSUME.set(false);
        REENTER.set(false);
        FAIL_SCOPE_EXIT.set(false);
        FAIL_FUNCTION_EXIT.set(false);
        for nested in [false, true] {
            LOG.with(|log| log.borrow_mut().clear());
            let mut parameter = 7_i32;
            let mut destination = 99_i32;
            let result = unsafe {
                if nested {
                    let outs = [OutDestination {
                        argument: 0,
                        storage: CallStorage { address: (&raw mut destination).cast(), len: 4 },
                        bit_mask: 0,
                    }];
                    let mut call = NativeCall::new(
                        &fail_schema,
                        CallStorage { address: (&raw mut parameter).cast(), len: 4 },
                        None,
                        &[true],
                        &outs,
                    )
                    .unwrap();
                    access.execute_script_function(object, failing, &mut call)
                } else {
                    access.execute_event(object, failing, (&raw mut parameter).cast(), ptr::null_mut())
                }
            };
            assert!(result.unwrap_err().to_string().contains("Script assertion failed"));
            assert_eq!(parameter, 42, "effects before body failure remain published");
            assert_eq!(destination, 99, "failed nested body does not copy out");
            assert_ne!(unsafe { (*object).object_flags & SINGULAR }, 0, "body error leaves singular sticky");
            let log = LOG.with(|log| log.borrow().clone());
            let expected = if nested {
                vec!["script+", "function+", "pre", "scope+", "scope-"]
            } else {
                vec!["function+", "pre", "scope+", "scope-"]
            };
            assert_eq!(log, expected);
            if compiled {
                assert_eq!(log, reference[case]);
            } else {
                reference.push(log);
            }
            case += 1;
            unsafe {
                (*object).object_flags &= !SINGULAR;
            }
        }
        CONSUME.set(false);
        REENTER.set(false);
        FAIL_SCOPE_EXIT.set(false);
        FAIL_FUNCTION_EXIT.set(false);
        SIGNATURE.set(None);
        access.set_vm_observer(None);
        drop(scope_guard);
        drop(pre_guard);
        owner.shutdown().unwrap();
    }
}
