//! Error histories and committed results at saved-bytecode/lowered operand boundaries.
use super::*;
use hp2_core::script_aot::{Frame, rd};

#[repr(C)]
struct Receiver {
    raw: UObject,
    value: i32,
}
const OPS: hp2_core::object_owner::ClassOps =
    hp2_core::core_class_specs::NativeRecordKind::Object.operations();
static CLASSES: &[hp2_core::core_class_specs::NativeClassSpec] =
    &[hp2_core::core_class_specs::NativeClassSpec {
        short_name: "DiagnosticReceiver",
        package: "Core",
        super_name: Some("Object"),
        within: "Object",
        flags: 0,
        object_flags: 4 | 0x0008_0000 | 0x0000_4000 | 0x0400_0000,
        config: "System",
        guid: [0; 4],
        kind: hp2_core::core_class_specs::NativeRecordKind::Object,
        layout: Some(std::alloc::Layout::new::<Receiver>()),
        operations: Some(OPS),
        properties: &[hp2_core::core_class_specs::StartupProperty {
            name: "Value",
            kind: hp2_core::core_class_specs::StartupPropertyKind::Int,
            category: "Fixture",
            property_flags: 1,
            object_flags: 4,
            inner_name: None,
            offset: std::mem::offset_of!(Receiver, value),
            array_dim: 1,
        }],
        defaults: &[],
    }];
const NAMES: [&str; 15] = [
    "Virtual",
    "Global",
    "Final",
    "Argument",
    "Return",
    "Let",
    "Context",
    "NullContext",
    "ClassContext",
    "NullClass",
    "Assert",
    "NativeFinal",
    "NativeVirtual",
    "NativeGlobal",
    "NativeIndexed",
];
const IDS: [&str; 15] = [
    "DiagnosticFixture.Suite.Virtual",
    "DiagnosticFixture.Suite.Global",
    "DiagnosticFixture.Suite.Final",
    "DiagnosticFixture.Suite.Argument",
    "DiagnosticFixture.Suite.Return",
    "DiagnosticFixture.Suite.Let",
    "DiagnosticFixture.Suite.Context",
    "DiagnosticFixture.Suite.NullContext",
    "DiagnosticFixture.Suite.ClassContext",
    "DiagnosticFixture.Suite.NullClass",
    "DiagnosticFixture.Suite.Assert",
    "DiagnosticFixture.Suite.NativeFinal",
    "DiagnosticFixture.Suite.NativeVirtual",
    "DiagnosticFixture.Suite.NativeGlobal",
    "DiagnosticFixture.Suite.NativeIndexed",
];
const FIELDS: [&str; 15] = [
    "DiagnosticFixture.Suite.Virtual.ReturnValue",
    "DiagnosticFixture.Suite.Global.ReturnValue",
    "DiagnosticFixture.Suite.Final.ReturnValue",
    "DiagnosticFixture.Suite.Argument.ReturnValue",
    "DiagnosticFixture.Suite.Return.ReturnValue",
    "DiagnosticFixture.Suite.Let.ReturnValue",
    "DiagnosticFixture.Suite.Context.ReturnValue",
    "DiagnosticFixture.Suite.NullContext.ReturnValue",
    "DiagnosticFixture.Suite.ClassContext.ReturnValue",
    "DiagnosticFixture.Suite.NullClass.ReturnValue",
    "DiagnosticFixture.Suite.Assert.ReturnValue",
    "DiagnosticFixture.Suite.NativeFinal.ReturnValue",
    "DiagnosticFixture.Suite.NativeVirtual.ReturnValue",
    "DiagnosticFixture.Suite.NativeGlobal.ReturnValue",
    "DiagnosticFixture.Suite.NativeIndexed.ReturnValue",
];
const LEAF: &str = "DiagnosticFixture.Suite.Leaf";
const SINK: &str = "DiagnosticFixture.Suite.Sink";
static SCHEMAS: [OnceLock<[ScriptFieldDescriptor; 1]>; 15] = [const { OnceLock::new() }; 15];
static CATALOG: OnceLock<Vec<ScriptBindingDescriptor>> = OnceLock::new();
thread_local! {
    static FUNCTIONS: Cell<[*mut UFunction; 15]> = const { Cell::new([ptr::null_mut(); 15]) };
    static SEEN: Cell<i32> = const { Cell::new(-1) };
    static RECEIVER: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
}

fn fixture_owner(root: &Path) -> CoreOwner {
    // SAFETY: the native class specification describes the live Receiver layout.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.to_owned(),
                system_ini: root.join("System/System.ini"),
                user_ini: root.join("System/User.ini"),
                command_line: Vec::new(),
                output,
                log_file: None,
            },
            CLASSES,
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

fn save(root: &Path) -> [[u8; 32]; 15] {
    let owner = fixture_owner(root);
    let access = owner.access();
    // SAFETY: all reflected records and script buffers are live until package serialization completes.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("DiagnosticFixture", FindName::Add).unwrap(),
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
        let callers = NAMES.map(|name| make_function(access, suite, name));
        let leaf = make_function(access, suite, "Leaf");
        let sink = make_function(access, suite, "Sink");
        let rand = access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text("Core.Object.Rand"),
                1,
            )
            .unwrap()
            .cast::<UFunction>();
        assert!(!rand.is_null(), "retail Core must declare Object.Rand");
        let ret = (*sink.cast::<UStruct>()).children.cast::<UProperty>();
        let input = int_out_parameter(access, sink, "Input", 0, ret.cast());
        (*input).property_flags = 0x80;
        (*ret).offset = 4;
        (*sink.cast::<UStruct>()).children = input.cast();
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
        (*callers[14].cast::<UField>()).next = leaf.cast();
        (*leaf.cast::<UField>()).next = sink.cast();
        let class = access.native_class("Core.DiagnosticReceiver").unwrap();
        let value_name = access.intern_str("Value", FindName::Find).unwrap();
        let value = access
            .find_field(class.cast(), value_name, access.native_class("Property").unwrap())
            .cast::<UProperty>();
        assert!(!value.is_null());
        let mut hashes = [[0; 32]; 15];
        let mut scripts = Vec::new();
        for (n, caller) in callers.into_iter().enumerate() {
            let mut code = Vec::new();
            if n == 10 {
                code.push(generated::EX_Assert as u8);
                code.extend(43_u16.to_le_bytes());
                code.push(generated::EX_False as u8);
                code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
                hashes[n] = hash(&code);
                scripts.push((caller, code));
                continue;
            }
            if n >= 11 {
                match n {
                    11 => {
                        code.push(generated::EX_FinalFunction as u8);
                        code.extend((*rand.cast::<UObject>()).index.to_le_bytes());
                    }
                    12 | 13 => {
                        code.push(if n == 12 {
                            generated::EX_VirtualFunction as u8
                        } else {
                            generated::EX_GlobalFunction as u8
                        });
                        code.extend(i32::from_ne_bytes((*rand.cast::<UObject>()).name).to_le_bytes());
                    }
                    _ => code.push(167), // Core.Object.Rand's canonical native index.
                }
                code.push(generated::EX_FinalFunction as u8);
                code.extend((*leaf.cast::<UObject>()).index.to_le_bytes());
                code.push(generated::EX_EndFunctionParms as u8);
                code.push(generated::EX_EndFunctionParms as u8);
                code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
                hashes[n] = hash(&code);
                scripts.push((caller, code));
                continue;
            }
            if n == 4 {
                code.push(hp2_core::expression_archive::token::RETURN);
            }
            if n == 5 {
                code.extend([generated::EX_Let as u8, generated::EX_InstanceVariable as u8]);
                code.extend((*value.cast::<UObject>()).index.to_le_bytes());
            }
            if n >= 6 {
                code.push(if n >= 8 {
                    generated::EX_ClassContext as u8
                } else {
                    generated::EX_Context as u8
                });
                if n == 6 {
                    code.push(generated::EX_Self as u8);
                } else if n == 8 {
                    code.push(generated::EX_ObjectConst as u8);
                    code.extend(
                        (*access.native_class("Object").unwrap().cast::<UObject>()).index.to_le_bytes(),
                    );
                } else {
                    code.push(generated::EX_NoObject as u8);
                }
                code.extend(6_u16.to_le_bytes());
                code.push(4);
            }
            if n == 0 || n == 1 {
                code.push(if n == 0 {
                    generated::EX_VirtualFunction as u8
                } else {
                    generated::EX_GlobalFunction as u8
                });
                code.extend(i32::from_ne_bytes((*leaf.cast::<UObject>()).name).to_le_bytes());
                code.push(generated::EX_EndFunctionParms as u8);
            } else {
                if n == 3 {
                    code.push(generated::EX_FinalFunction as u8);
                    code.extend((*sink.cast::<UObject>()).index.to_le_bytes());
                }
                code.push(generated::EX_FinalFunction as u8);
                code.extend((*leaf.cast::<UObject>()).index.to_le_bytes());
                code.push(generated::EX_EndFunctionParms as u8);
                if n == 3 {
                    code.push(generated::EX_EndFunctionParms as u8);
                }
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
        sink_code.extend((*input.cast::<UObject>()).index.to_le_bytes());
        sink_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        scripts.push((sink, sink_code));
        let mut scripts = Scripts(scripts);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/DiagnosticFixture.u"), None)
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
    // SAFETY: the compiled owner supplies live function, object and call storage; all callees
    // and reflected destinations are from the same loaded fixture.
    unsafe {
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let n = FUNCTIONS.get().iter().position(|candidate| *candidate == function).unwrap();
        let stepped = |error: RuntimeError| error.with_context("stepping Core VM bytecode");
        if n == 10 {
            return Err(f.assertion_failed("43"));
        }
        if n >= 11 {
            let callee = match n {
                11 => f.resolve_exact(object, "Core.Object.Rand"),
                12 | 13 => f.resolve_name(object, "Rand", n == 13),
                _ => f.resolve_native(167),
            };
            let result = callee
                .and_then(|callee| {
                    f.invoke::<_, 8, 4>(
                        callee,
                        object,
                        0,
                        0,
                        None,
                        |args| {
                            let value = f
                                .resolve_exact(object, LEAF)
                                .and_then(|leaf| {
                                    f.invoke::<_, 4, 4>(
                                        leaf,
                                        object,
                                        0,
                                        0,
                                        None,
                                        |_| Ok(()),
                                        |p, _| rd::<i32>(p),
                                    )
                                })
                                .map_err(|error| {
                                    f.operand_error(generated::EX_FinalFunction as u32, error)
                                })?;
                            args.int(value)
                        },
                        |p, _| rd::<i32>(p),
                    )
                })
                .map(|_| ());
            let result = if n == 14 {
                result
            } else {
                let opcode = match n {
                    11 => generated::EX_FinalFunction,
                    12 => generated::EX_VirtualFunction,
                    _ => generated::EX_GlobalFunction,
                };
                result.map_err(|error| f.operand_error(opcode as u32, error))
            };
            return result.map_err(stepped);
        }
        if n <= 1 {
            let op = if n == 0 { generated::EX_VirtualFunction } else { generated::EX_GlobalFunction };
            return f
                .resolve_name(object, "Leaf", n == 1)
                .map(|_| ())
                .map_err(|error| stepped(f.operand_error(op as u32, error)));
        }
        if n == 7 || n == 9 {
            if n == 7 {
                f.none_context(3)?;
            } else {
                f.none_class(3)?;
            }
            f.note("");
            return Ok(());
        }
        let receiver = if n == 8 { f.class_default(access.native_class("Object")?.cast())? } else { object };
        let result = (|| {
            if n == 3 {
                let sink = f.resolve_exact(receiver, SINK)?;
                f.invoke::<_, 8, 4>(
                    sink,
                    receiver,
                    0,
                    0,
                    None,
                    |args| {
                        let value = f
                            .resolve_exact(receiver, LEAF)
                            .and_then(|leaf| {
                                f.invoke::<_, 4, 4>(
                                    leaf,
                                    receiver,
                                    0,
                                    0,
                                    None,
                                    |_| Ok(()),
                                    |p, _| rd::<i32>(p),
                                )
                            })
                            .map_err(|error| f.operand_error(generated::EX_FinalFunction as u32, error))?;
                        args.int(value)
                    },
                    |p, _| rd::<i32>(p),
                )
                .map(|_| ())
            } else {
                let leaf = f.resolve_exact(receiver, LEAF)?;
                if n == 4 {
                    f.invoke_return::<4, 4>(leaf, receiver, 0, 0, None, |_| Ok(()))
                } else if n == 5 {
                    let l = f.lv((&raw mut (*object.cast::<Receiver>()).value).cast(), "Value", 0);
                    f.invoke_into::<4, 4>(
                        leaf,
                        receiver,
                        0,
                        0,
                        None,
                        l.addr,
                        4,
                        "Core.IntProperty",
                        None,
                        |_| Ok(()),
                    )
                } else {
                    f.invoke::<_, 4, 4>(leaf, receiver, 0, 0, None, |_| Ok(()), |p, _| rd::<i32>(p))
                        .map(|_| ())
                }
            }
        })()
        .map_err(|error| f.operand_error(generated::EX_FinalFunction as u32, error));
        let result = if n == 5 {
            result.map_err(|error| f.operand_error(generated::EX_Let as u32, error))
        } else if n == 6 || n == 8 {
            let op = if n == 6 { generated::EX_Context } else { generated::EX_ClassContext };
            result.map_err(|error| f.operand_error(op as u32, error))
        } else {
            result
        };
        result.map_err(stepped)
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
    if let ScriptScopePhase::Exit { .. } = phase {
        SEEN.set(unsafe { (*RECEIVER.get().cast::<Receiver>()).value });
        return Err(RuntimeError::new("diagnostic fixture leaf exit"));
    }
    Ok(())
}

// Only the event frame's process address is nondeterministic; all diagnostic text and
// every ordered history frame remain part of the comparison.
fn normalize_event_address(value: String) -> String {
    let marker = "Core event 0x";
    let mut rest = value.as_str();
    let mut normalized = String::new();
    while let Some(start) = rest.find(marker) {
        let digits = start + marker.len();
        let end = rest[digits..].find(|c: char| !c.is_ascii_hexdigit()).map_or(rest.len(), |n| digits + n);
        normalized.push_str(&rest[..digits]);
        normalized.push_str("<address>");
        rest = &rest[end..];
    }
    normalized.push_str(rest);
    normalized
}

#[test]
fn operand_error_histories_and_partial_writes_match_interpreter() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("diagnostic-parity-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/DiagnosticFixture.u")).unwrap());
    let mut reference = Vec::new();
    for compiled in [false, true] {
        let owner = fixture_owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(access.native_class("Function").unwrap(), ptr::null_mut(), &text(name), 1)
                .unwrap()
                .cast::<UFunction>()
        };
        let functions = IDS.map(load);
        let leaf = load(LEAF);
        FUNCTIONS.set(functions);
        if compiled {
            let catalog = CATALOG.get_or_init(|| {
                functions
                    .iter()
                    .enumerate()
                    .map(|(n, function)| {
                        let signature = signature(access, *function, IDS[n], [FIELDS[n]], &SCHEMAS[n]);
                        ScriptBindingDescriptor {
                            identity: IDS[n],
                            package_sha256: package_sha,
                            body_sha256: hashes[n],
                            signature,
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
                    access.native_class("Core.DiagnosticReceiver").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        RECEIVER.set(object);
        let guard =
            unsafe { access.install_script_scope_observer("diagnostic-parity", &[leaf], scope).unwrap() };
        let leaf_flags = unsafe { (*leaf).function_flags };
        // A missing native must reject before its argument/scope side effects,
        // preserving the original complete error and every caller destination.
        for case in 0..NAMES.len() * 2 {
            let n = case % NAMES.len();
            let native_missing = case >= NAMES.len();
            let function = functions[n];
            unsafe {
                (*leaf).function_flags = leaf_flags | if native_missing { 0x400 } else { 0 };
            }
            unsafe {
                (*object.cast::<Receiver>()).value = 11;
            }
            SEEN.set(-1);
            let mut params = 0_i32;
            let mut result = -17_i32;
            let outcome = unsafe {
                access.execute_event(object, function, (&raw mut params).cast(), (&raw mut result).cast())
            };
            let error = outcome.err().map(|error| normalize_event_address(error.to_string()));
            let value = unsafe { (*object.cast::<Receiver>()).value };
            assert_eq!(error.is_some(), n != 7 && n != 9, "{} compiled={compiled}", NAMES[n]);
            assert_eq!(
                value,
                if n == 5 && !native_missing { 37 } else { 11 },
                "{} compiled={compiled} native_missing={native_missing}",
                NAMES[n]
            );
            assert_eq!(
                result,
                if n == 4 && !native_missing { 37 } else { -17 },
                "{} compiled={compiled} native_missing={native_missing}",
                NAMES[n]
            );
            assert_eq!(
                SEEN.get(),
                if !native_missing && ((2..=6).contains(&n) || n == 8 || n >= 11) {
                    if n == 5 { 37 } else { 11 }
                } else {
                    -1
                },
                "{} compiled={compiled} native_missing={native_missing}",
                NAMES[n]
            );
            let actual = (error, value, result, SEEN.get());
            if compiled {
                assert_eq!(
                    actual, reference[case],
                    "complete diagnostic for {} native_missing={native_missing}",
                    NAMES[n]
                );
            } else {
                reference.push(actual);
            }
        }
        unsafe {
            (*leaf).function_flags = leaf_flags;
        }
        drop(guard);
        RECEIVER.set(ptr::null_mut());
        FUNCTIONS.set([ptr::null_mut(); 15]);
        owner.shutdown().unwrap();
    }
}
