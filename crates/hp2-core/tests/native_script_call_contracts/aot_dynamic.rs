//! Saved-bytecode versus compiled-Frame dynamic array indexing.
use super::*;
use hp2_abi::engine::generated::UArrayProperty;
use hp2_core::property_value::Hp2ValueOperation;
use hp2_core::script_aot::{Frame, rd};

const IDENTITY: &str = "SavedAotDynamicFixture.Suite.Read";
static FIELDS: OnceLock<[ScriptFieldDescriptor; 3]> = OnceLock::new();
static INNER: OnceLock<ScriptFieldDescriptor> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static READ_PC: Cell<u32> = const { Cell::new(0) };
    static RUNS: Cell<usize> = const { Cell::new(0) };
}

fn capture(_: CoreAccess<'_>, _: i32, text: &[u32]) -> RuntimeResult<()> {
    LOG.with(|log| log.borrow_mut().push(text.iter().filter_map(|unit| char::from_u32(*unit)).collect()));
    Ok(())
}

fn logging_owner(root: &Path) -> CoreOwner {
    // SAFETY: this test creates and loads trusted fixture metadata and bytecode.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.to_owned(),
                system_ini: root.join("System/System.ini"),
                user_ini: root.join("System/User.ini"),
                command_line: Vec::new(),
                output: capture,
                log_file: None,
            },
            &[],
            None,
        )
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    unsafe {
        access
            .static_load_class(
                access.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                1,
            )
            .unwrap();
    }
    owner
}

fn variable(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_LocalVariable as u8);
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}

fn save(root: &Path) -> ([u8; 32], u32) {
    let owner = logging_owner(root);
    let access = owner.access();
    // SAFETY: all metadata and script buffers remain live through package serialization.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedAotDynamicFixture", FindName::Add).unwrap(),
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
        let function = make_function(access, suite, "Read");
        let result = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        let index = access
            .construct_object(
                access.native_class("IntProperty").unwrap(),
                function.cast(),
                access.intern_str("Index", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*index).offset = 4;
        (*index).array_dim = 1;
        (*index).element_size = 4;
        (*index).property_flags = 0x80;
        let array = access
            .construct_object(
                access.native_class("ArrayProperty").unwrap(),
                function.cast(),
                access.intern_str("Values", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        let inner = access
            .construct_object(
                access.native_class("IntProperty").unwrap(),
                array.cast(),
                access.intern_str("Element", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*inner).offset = 0;
        (*inner).array_dim = 1;
        (*inner).element_size = 4;
        (*array.cast::<UArrayProperty>()).inner = inner.cast();
        (*array).offset = 8;
        (*array).array_dim = 1;
        (*array).element_size = 16;
        (*array).property_flags = 0x400080;
        (*result.cast::<UField>()).next = index.cast();
        (*index.cast::<UField>()).next = array.cast();
        (*function.cast::<UStruct>()).constructor_link = array.cast();
        (*function.cast::<UStruct>()).properties_size = 24;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function).num_parms = 3;
        (*function).parms_size = 24;
        (*suite).properties_align = 4;
        (*suite).children = function.cast();

        // Values[3] = 33; return Values[Index].  The second access's warning PC
        // is the byte after its operands, as in the interpreter's frame.
        let mut code =
            vec![generated::EX_Let as u8, generated::EX_DynArrayElement as u8, generated::EX_IntConst as u8];
        code.extend(3_i32.to_le_bytes());
        variable(&mut code, array);
        code.push(generated::EX_IntConst as u8);
        code.extend(33_i32.to_le_bytes());
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_DynArrayElement as u8]);
        variable(&mut code, index);
        variable(&mut code, array);
        let read_pc = u32::try_from(code.len()).unwrap();
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = hash(&code);
        let mut scripts = Scripts(vec![(function, code)]);
        let bytes = &mut scripts.0[0].1;
        (*function.cast::<UStruct>()).script =
            TArrayRaw { data: bytes.as_mut_ptr().cast(), num: bytes.len() as i32, max: bytes.len() as i32 };
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedAotDynamicFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        (digest, read_pc)
    }
}

unsafe fn schema(function: *mut UFunction) -> ScriptSignature {
    // SAFETY: the loaded function and all its property records are live.
    unsafe {
        let mut property = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        let fields = [
            "SavedAotDynamicFixture.Suite.Read.ReturnValue",
            "SavedAotDynamicFixture.Suite.Read.Index",
            "SavedAotDynamicFixture.Suite.Read.Values",
        ]
        .map(|identity| {
            let is_array = identity.ends_with(".Values");
            let inner = if is_array {
                let p = (*property.cast::<UArrayProperty>()).inner.cast::<UProperty>();
                Some(INNER.get_or_init(|| ScriptFieldDescriptor {
                    identity: "SavedAotDynamicFixture.Suite.Read.Values.Element",
                    kind: "Core.IntProperty",
                    offset: (*p).offset as usize,
                    element_size: (*p).element_size as usize,
                    array_dim: (*p).array_dim as usize,
                    property_flags: (*p).property_flags.into(),
                    bit_mask: 0,
                    type_identity: None,
                    inner: None,
                    fixed_count: None,
                }))
            } else {
                None
            };
            let field = ScriptFieldDescriptor {
                identity,
                kind: if is_array { "Core.ArrayProperty" } else { "Core.IntProperty" },
                offset: (*property).offset as usize,
                element_size: (*property).element_size as usize,
                array_dim: (*property).array_dim as usize,
                property_flags: (*property).property_flags.into(),
                bit_mask: 0,
                type_identity: None,
                inner,
                fixed_count: None,
            };
            property = (*property.cast::<UField>()).next.cast();
            field
        });
        assert!(property.is_null());
        let fields = FIELDS.get_or_init(|| fields);
        ScriptSignature {
            properties_size: (*function.cast::<UStruct>()).properties_size as usize,
            properties_align: (*function.cast::<UStruct>()).properties_align as usize,
            parms_size: (*function).parms_size,
            num_parms: (*function).num_parms,
            return_value_offset: (*function).return_value_offset,
            function_flags: (*function).function_flags,
            fields,
        }
    }
}

unsafe fn body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    RUNS.set(RUNS.get() + 1);
    // SAFETY: the admitted signature supplies the saved function's live local layout.
    unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        let array = f.lv(f.local(8), "Values", 0);
        let item = f.dyn_element(0, array, 3, 4)?;
        item.addr.cast::<i32>().write(33);
        f.step()?;
        let index = rd::<i32>(f.local(4));
        let array = f.lv(f.local(8), "Values", 0);
        let item = f.dyn_element(READ_PC.get(), array, index, 4)?;
        f.ret_int(rd::<i32>(item.addr))
    }
}

#[repr(C)]
struct Parameters {
    result: i32,
    index: i32,
    values: TArrayRaw,
}

#[test]
fn saved_dynamic_array_growth_and_negative_index_match_frame() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("aot-dynamic-contract-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let (body_sha, pc) = save(&root);
    READ_PC.set(pc);
    let package_sha = hash(&fs::read(root.join("System/SavedAotDynamicFixture.u")).unwrap());
    let mut baseline = Vec::new();
    for compiled in [false, true] {
        let owner = logging_owner(&root);
        let access = owner.access();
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
        let signature = unsafe { schema(function) };
        assert_eq!((signature.properties_size, signature.parms_size), (24, 24));
        if compiled {
            let catalog = CATALOG.get_or_init(|| {
                [ScriptBindingDescriptor {
                    identity: IDENTITY,
                    package_sha256: package_sha,
                    body_sha256: body_sha,
                    signature,
                    receiver_fields: &[],
                    body,
                    entry: hp2_core::script_runtime::local_entry::<24, 4>,
                }]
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
        let array_property = unsafe {
            (*(*function.cast::<UStruct>()).children.cast::<UField>())
                .next
                .cast::<UField>()
                .as_ref()
                .unwrap()
                .next
                .cast::<UProperty>()
        };
        for (case, index) in [-1, 0, 3].into_iter().enumerate() {
            // Only the original and assigned slots are observed; growth need not initialize slack.
            let seed = [11_i32, 91, 92, 93];
            let source = TArrayRaw { data: seed.as_ptr().cast_mut().cast(), num: 4, max: 4 };
            let mut params =
                Parameters { result: 0, index, values: TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 } };
            unsafe {
                access
                    .property_value(
                        Hp2ValueOperation::ValueCopyComplete,
                        array_property,
                        (&raw mut params.values).cast(),
                        (&raw const source).cast_mut().cast(),
                        0,
                        None,
                    )
                    .unwrap();
            }
            assert!(params.values.max >= 4);
            params.values.num = 1;
            let mut result = -1_i32;
            LOG.with(|log| log.borrow_mut().clear());
            RUNS.set(0);
            let mut call = unsafe {
                NativeCall::new(
                    &signature,
                    CallStorage { address: (&raw mut params).cast(), len: 24 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
                    &[true, true],
                    &[],
                )
                .unwrap()
            };
            unsafe {
                access.execute_script_function(object, function, &mut call).unwrap();
            }
            assert_eq!(RUNS.get(), usize::from(compiled));
            assert_eq!(params.values.num, 4, "growth, index={index}");
            let values = unsafe {
                let data = params.values.data.cast::<i32>();
                [data.read(), data.add(3).read()]
            };
            let warnings: Vec<_> = LOG.with(|log| {
                log.borrow()
                    .iter()
                    .filter(|line| line.contains("Accessed array out of bounds"))
                    .cloned()
                    .collect()
            });
            assert_eq!(warnings.len(), usize::from(index < 0));
            if index < 0 {
                let marker = "Suite.Read:";
                let suffix = warnings[0].split_once(marker).expect("warning names saved function").1;
                let digits: String = suffix.chars().take_while(char::is_ascii_hexdigit).collect();
                assert_eq!(u32::from_str_radix(&digits, 16).unwrap(), pc, "negative-index warning PC");
            }
            let actual = (result, values, warnings);
            if compiled {
                assert_eq!(actual, baseline[case], "VM versus Frame, index={index}");
            } else {
                baseline.push(actual);
            }
            unsafe {
                access
                    .property_value(
                        Hp2ValueOperation::ValueDestroy,
                        array_property,
                        (&raw mut params.values).cast(),
                        ptr::null_mut(),
                        0,
                        None,
                    )
                    .unwrap();
            }
        }
        owner.shutdown().unwrap();
    }
    for (case, expected) in [11, 11, 33].into_iter().enumerate() {
        assert_eq!(baseline[case].0, expected, "consumer-visible value, case={case}");
        assert_eq!(baseline[case].1, [11, 33], "growth preserves old values and writes the selected element");
    }
}

const LONG_GUARD: &str = "SavedAotGuardFixture.Suite.Long";
const SHORT_GUARD: &str = "SavedAotGuardFixture.Suite.Short";
static LONG_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static SHORT_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static GUARD_CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
thread_local! {
    static GUARD_RUNS: Cell<usize> = const { Cell::new(0) };
}

fn guard_owner(root: &Path, suppressed: bool) -> CoreOwner {
    // SAFETY: the package contains trusted fixture metadata and bytecode.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.to_owned(),
                system_ini: root.join("System/System.ini"),
                user_ini: root.join("System/User.ini"),
                command_line: if suppressed {
                    "game -NoRunaway".chars().map(u32::from).collect()
                } else {
                    Vec::new()
                },
                output: capture,
                log_file: None,
            },
            &[],
            None,
        )
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    unsafe {
        access
            .static_load_class(
                access.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                1,
            )
            .unwrap();
    }
    owner
}

fn save_guard(root: &Path) -> [[u8; 32]; 2] {
    let owner = guard_owner(root, false);
    let access = owner.access();
    // SAFETY: the source owner retains the metadata and both buffers until saving finishes.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedAotGuardFixture", FindName::Add).unwrap(),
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
        let long = make_function(access, suite, "Long");
        let short = make_function(access, suite, "Short");
        (*suite).properties_align = 4;
        (*suite).children = long.cast();
        (*long.cast::<UField>()).next = short.cast();
        // A root EX_Nothing counts once; the return counts once too. Nested
        // expressions inside the return do not receive independent guards.
        let count = usize::try_from(hp2_core::vm_guard::HP2_VM_RUNAWAY_LIMIT).unwrap();
        let mut long_code = vec![generated::EX_Nothing as u8; count - 1];
        long_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_IntOne as u8]);
        let short_code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntOne as u8];
        let mut scripts = Scripts(vec![(long, long_code), (short, short_code)]);
        let hashes = [hash(&scripts.0[0].1), hash(&scripts.0[1].1)];
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: code.as_mut_ptr().cast(),
                num: code.len().try_into().unwrap(),
                max: code.len().try_into().unwrap(),
            };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedAotGuardFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}

unsafe fn long_guard_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    GUARD_RUNS.set(GUARD_RUNS.get() + 1);
    // SAFETY: this body is admitted only for the matching saved function.
    unsafe {
        let mut frame = Frame::enter(access, object, function, call);
        for _ in 0..hp2_core::vm_guard::HP2_VM_RUNAWAY_LIMIT {
            frame.step()?;
        }
        frame.ret_int(1)
    }
}

unsafe fn short_guard_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    GUARD_RUNS.set(GUARD_RUNS.get() + 1);
    // SAFETY: the single step guards the return statement, as in the VM.
    unsafe {
        let mut frame = Frame::enter(access, object, function, call);
        frame.step()?;
        frame.ret_int(1)
    }
}

#[test]
fn saved_statement_guard_counts_returns_and_resets_with_or_without_diagnostics() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("aot-guard-contract-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save_guard(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedAotGuardFixture.u")).unwrap());
    for suppressed in [false, true] {
        let mut baseline = Vec::new();
        for compiled in [false, true] {
            let owner = guard_owner(&root, suppressed);
            let access = owner.access();
            let load = |identity| unsafe {
                access
                    .static_load_object(
                        access.native_class("Function").unwrap(),
                        ptr::null_mut(),
                        &text(identity),
                        1,
                    )
                    .unwrap()
                    .cast::<UFunction>()
            };
            let long = load(LONG_GUARD);
            let short = load(SHORT_GUARD);
            let long_signature = signature(
                access,
                long,
                LONG_GUARD,
                ["SavedAotGuardFixture.Suite.Long.ReturnValue"],
                &LONG_FIELDS,
            );
            let short_signature = signature(
                access,
                short,
                SHORT_GUARD,
                ["SavedAotGuardFixture.Suite.Short.ReturnValue"],
                &SHORT_FIELDS,
            );
            if compiled {
                let catalog = GUARD_CATALOG.get_or_init(|| {
                    [
                        ScriptBindingDescriptor {
                            identity: LONG_GUARD,
                            package_sha256: package_sha,
                            body_sha256: hashes[0],
                            signature: long_signature,
                            receiver_fields: &[],
                            body: long_guard_body,
                            entry: hp2_core::script_runtime::local_entry::<4, 4>,
                        },
                        ScriptBindingDescriptor {
                            identity: SHORT_GUARD,
                            package_sha256: package_sha,
                            body_sha256: hashes[1],
                            signature: short_signature,
                            receiver_fields: &[],
                            body: short_guard_body,
                            entry: hp2_core::script_runtime::local_entry::<4, 4>,
                        },
                    ]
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
            access.reset_script_runaway();
            for (case, function) in [long, short, short, long].into_iter().enumerate() {
                LOG.with(|log| log.borrow_mut().clear());
                GUARD_RUNS.set(0);
                let mut params = 0_i32;
                let mut result = -1_i32;
                unsafe {
                    access
                        .execute_event(object, function, (&raw mut params).cast(), (&raw mut result).cast())
                        .unwrap();
                }
                assert_eq!(result, 1, "guard continues execution, case={case}");
                assert_eq!(GUARD_RUNS.get(), usize::from(compiled));
                let warnings: Vec<_> = LOG.with(|log| {
                    log.borrow()
                        .iter()
                        .filter(|line| line.contains("Runaway loop detected"))
                        .cloned()
                        .collect()
                });
                let expected = usize::from(!suppressed && (case == 1 || case == 3));
                assert_eq!(warnings.len(), expected, "threshold/reset, case={case}, suppressed={suppressed}");
                if expected != 0 {
                    assert!(
                        warnings[0].contains("Runaway loop detected (over 10000000 iterations)"),
                        "{:?}",
                        warnings
                    );
                }
                let actual = (result, warnings);
                if compiled {
                    assert_eq!(
                        actual, baseline[case],
                        "VM versus Frame, case={case}, suppressed={suppressed}"
                    );
                } else {
                    baseline.push(actual);
                }
            }
            access.reset_script_runaway();
            owner.shutdown().unwrap();
        }
    }
}
