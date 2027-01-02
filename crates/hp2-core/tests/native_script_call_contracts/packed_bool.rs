//! Saved-package boolean calls and ordered packed out destinations.
use super::*;
use hp2_abi::engine::generated::UBoolProperty;

#[repr(C)]
struct PackedReceiver {
    raw: UObject,
    bits: u32,
}

const OBJECT_OPS: hp2_core::object_owner::ClassOps =
    hp2_core::core_class_specs::NativeRecordKind::Object.operations();
static CLASSES: &[hp2_core::core_class_specs::NativeClassSpec] =
    &[hp2_core::core_class_specs::NativeClassSpec {
        short_name: "PackedCallReceiver",
        package: "Engine",
        super_name: Some("Object"),
        within: "Object",
        flags: 0,
        object_flags: 4 | 0x0008_0000 | 0x0000_4000 | 0x0400_0000,
        config: "System",
        guid: [0; 4],
        kind: hp2_core::core_class_specs::NativeRecordKind::Object,
        layout: Some(std::alloc::Layout::new::<PackedReceiver>()),
        operations: Some(OBJECT_OPS),
        properties: &[
            hp2_core::core_class_specs::StartupProperty {
                name: "bPackedFirst",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Bool { bit_mask: 64 },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(PackedReceiver, bits),
                array_dim: 1,
            },
            hp2_core::core_class_specs::StartupProperty {
                name: "bPackedSecond",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Bool { bit_mask: 128 },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(PackedReceiver, bits),
                array_dim: 1,
            },
        ],
        defaults: &[],
    }];

fn fixture_owner(root: &Path) -> CoreOwner {
    // SAFETY: the catalog's layout, properties and Object lifecycle describe PackedReceiver.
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
fn packed_fields(access: CoreAccess<'_>) -> (*mut UProperty, *mut UProperty) {
    let class = access.native_class("Engine.PackedCallReceiver").unwrap();
    let property_class = access.native_class("Property").unwrap();
    let field = |name| {
        let name = access.intern_str(name, FindName::Find).unwrap();
        let field = unsafe { access.find_field(class.cast(), name, property_class) }.cast::<UProperty>();
        assert!(!field.is_null());
        field
    };
    (field("bPackedFirst"), field("bPackedSecond"))
}

static FIELDS: OnceLock<[ScriptFieldDescriptor; 4]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static BODIES: Cell<usize> = const { Cell::new(0) };
    static OBSERVED: RefCell<Vec<(bool, bool, bool)>> = const { RefCell::new(Vec::new()) };
}

unsafe fn bool_property(
    access: CoreAccess<'_>,
    outer: *mut UObject,
    name: &str,
    flags: u32,
    offset: i32,
    mask: u32,
) -> *mut UProperty {
    let property = unsafe {
        access
            .construct_object(
                access.native_class("BoolProperty").unwrap(),
                outer,
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UProperty>();
    unsafe {
        (*property).array_dim = 1;
        (*property).element_size = 4;
        (*property).offset = offset;
        (*property).property_flags = flags;
        (*property.cast::<UBoolProperty>()).bit_mask = mask;
    }
    property
}
fn local(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_LocalVariable as u8);
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}
fn bool_local(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_BoolVariable as u8);
    local(code, property);
}
fn bool_instance(code: &mut Vec<u8>, property: *mut UProperty) {
    code.extend([generated::EX_BoolVariable as u8, generated::EX_InstanceVariable as u8]);
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}
fn save(root: &Path) -> [u8; 32] {
    let source = fixture_owner(root);
    let access = source.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("PackedCallFixture", FindName::Add).unwrap(),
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
                access.intern_str("Leaf", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let callers = ["CallerSame", "CallerDistinct"].map(|name| {
            access
                .construct_object(
                    access.native_class("Function").unwrap(),
                    suite.cast(),
                    access.intern_str(name, FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UFunction>()
        });
        let mut fields = Vec::new();
        for (index, (name, flags)) in
            [("First", 0x180), ("Second", 0x180), ("Input", 0x80), ("ReturnValue", 0x480)]
                .into_iter()
                .enumerate()
        {
            fields.push(bool_property(access, function.cast(), name, flags, (index * 4) as i32, 1));
        }
        for pair in fields.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*function.cast::<UStruct>()).children = fields[0].cast();
        (*function.cast::<UStruct>()).properties_size = 16;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function).function_flags = 2;
        (*function).num_parms = 4;
        (*function).parms_size = 16;
        (*function).return_value_offset = 12;
        let mut inputs = Vec::new();
        for caller in callers {
            let value = bool_property(access, caller.cast(), "Value", 0x80, 0, 1);
            let result = bool_property(access, caller.cast(), "ReturnValue", 0x480, 4, 1);
            (*value.cast::<UField>()).next = result.cast();
            (*caller.cast::<UStruct>()).children = value.cast();
            (*caller.cast::<UStruct>()).properties_size = 8;
            (*caller.cast::<UStruct>()).properties_align = 4;
            (*caller).function_flags = 2;
            (*caller).num_parms = 2;
            (*caller).parms_size = 8;
            (*caller).return_value_offset = 4;
            inputs.push(value);
        }
        (*suite).properties_align = 4;
        (*suite).children = function.cast();
        (*function.cast::<UField>()).next = callers[0].cast();
        (*callers[0].cast::<UField>()).next = callers[1].cast();
        let mut code = Vec::new();
        for (property, literal) in [(fields[0], 0x27), (fields[1], 0x28)] {
            code.push(0x14);
            bool_local(&mut code, property);
            code.push(literal);
        }
        code.push(hp2_core::expression_archive::token::RETURN);
        bool_local(&mut code, fields[2]);
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let body_hash = hash(&code);
        let (packed_a, packed_b) = packed_fields(access);
        let mut scripts = Scripts(vec![(function, code)]);
        for (index, caller) in callers.into_iter().enumerate() {
            let mut arguments = Vec::new();
            bool_instance(&mut arguments, packed_a);
            bool_instance(&mut arguments, if index == 0 { packed_a } else { packed_b });
            bool_local(&mut arguments, inputs[index]);
            scripts.0.push((caller, call_code(function, &arguments)));
        }
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/PackedCallFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        source.shutdown().unwrap();
        body_hash
    }
}
fn load(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("PackedCallFixture.Suite.{name}")),
                1,
            )
            .unwrap()
            .cast()
    }
}
fn schema(function: *mut UFunction) -> ScriptSignature {
    unsafe {
        let mut property = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        let fields = [
            "PackedCallFixture.Suite.Leaf.First",
            "PackedCallFixture.Suite.Leaf.Second",
            "PackedCallFixture.Suite.Leaf.Input",
            "PackedCallFixture.Suite.Leaf.ReturnValue",
        ]
        .map(|identity| {
            assert!(!property.is_null());
            let field = ScriptFieldDescriptor {
                identity,
                kind: "Core.BoolProperty",
                offset: (*property).offset.try_into().unwrap(),
                element_size: (*property).element_size.try_into().unwrap(),
                array_dim: (*property).array_dim.try_into().unwrap(),
                property_flags: (*property).property_flags.into(),
                bit_mask: (*property.cast::<UBoolProperty>()).bit_mask,
                type_identity: None,
                inner: None,
                fixed_count: None,
            };
            property = (*property.cast::<UField>()).next.cast();
            field
        });
        assert!(property.is_null());
        let stored = FIELDS.get_or_init(|| fields);
        assert_eq!(*stored, fields);
        ScriptSignature {
            properties_size: (*function.cast::<UStruct>()).properties_size.try_into().unwrap(),
            properties_align: (*function.cast::<UStruct>()).properties_align.try_into().unwrap(),
            parms_size: (*function).parms_size,
            num_parms: (*function).num_parms,
            return_value_offset: (*function).return_value_offset,
            function_flags: (*function).function_flags,
            fields: stored,
        }
    }
}
unsafe fn body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODIES.set(BODIES.get() + 1);
    let input = call.boolean(CallValue::Argument(2), 0)?;
    call.set_boolean(CallValue::Argument(0), 0, true)?;
    call.set_boolean(CallValue::Argument(1), 0, false)?;
    call.set_boolean(CallValue::Return, 0, input)
}
unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    params: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    let fields = FIELDS.get().unwrap();
    let values = std::array::from_fn::<_, 3, _>(|i| unsafe {
        params.add(fields[i].offset).cast::<u32>().read_unaligned() & fields[i].bit_mask != 0
    });
    OBSERVED.with(|events| events.borrow_mut().push((values[0], values[1], values[2])));
    if matches!(phase, ScriptScopePhase::Exit { succeeded: true }) && FAIL.get() {
        return Err(RuntimeError::new("packed fixture exit error"));
    }
    Ok(())
}

#[test]
fn boolean_nested_copyback_and_results_match_vm() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("packed-call-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let engine = fs::read(retail.join("System/Engine.u")).unwrap();
    assert_eq!(
        hash(&engine),
        [
            0xe6, 0xe8, 0xf3, 0xc3, 0xe6, 0xe3, 0x46, 0xbd, 0x53, 0x00, 0x8e, 0x89, 0xf1, 0x70, 0x6d, 0x7a,
            0x47, 0x19, 0x31, 0x7a, 0x34, 0xdd, 0xfb, 0x90, 0xd7, 0x30, 0x40, 0xab, 0xcf, 0x5f, 0xc2, 0x9c
        ]
    );
    fs::write(root.join("System/Engine.u"), engine).unwrap();
    let body_hash = save(&root);
    let package_sha = hash(&fs::read(root.join("System/PackedCallFixture.u")).unwrap());
    let mut reference = Vec::new();
    for compiled in [false, true] {
        let owner = fixture_owner(&root);
        let access = owner.access();
        let leaf = load(access, "Leaf");
        let callers = [load(access, "CallerSame"), load(access, "CallerDistinct")];
        let signature = schema(leaf);
        let (first, second) = packed_fields(access);
        let (mask_a, mask_b) = unsafe {
            assert_eq!((*first).offset, (*second).offset);
            assert_eq!((*first).offset as usize, std::mem::offset_of!(PackedReceiver, bits));
            ((*first.cast::<UBoolProperty>()).bit_mask, (*second.cast::<UBoolProperty>()).bit_mask)
        };
        assert_ne!(mask_a, 0);
        assert_ne!(mask_b, 0);
        assert_eq!(mask_a & mask_b, 0);
        for (caller, destination) in callers.into_iter().zip([first, second]) {
            let script = unsafe { &(*caller.cast::<UStruct>()).script };
            let code = unsafe { std::slice::from_raw_parts(script.data.cast::<u8>(), script.num as usize) };
            assert_eq!(
                &code[..2],
                &[hp2_core::expression_archive::token::RETURN, generated::EX_FinalFunction as u8]
            );
            assert_eq!(access.object_at(i32::from_le_bytes(code[2..6].try_into().unwrap())), leaf.cast());
            for (offset, property) in [(6, first), (12, destination)] {
                assert_eq!(
                    &code[offset..offset + 2],
                    &[generated::EX_BoolVariable as u8, generated::EX_InstanceVariable as u8]
                );
                assert_eq!(
                    access.object_at(i32::from_le_bytes(code[offset + 2..offset + 6].try_into().unwrap())),
                    property.cast(),
                    "reloaded expression property resolves to the canonical packed instance field"
                );
            }
        }
        assert_eq!((signature.properties_size, signature.properties_align), (16, 4));
        if compiled {
            let catalog = CATALOG.get_or_init(|| {
                [ScriptBindingDescriptor {
                    identity: "PackedCallFixture.Suite.Leaf",
                    package_sha256: package_sha,
                    body_sha256: body_hash,
                    signature,
                    receiver_fields: &[],
                    body,
                    entry: hp2_core::script_runtime::local_entry::<16, 4>,
                }]
            });
            access.install_compiled_scripts(catalog).unwrap();
        }
        let object = unsafe {
            access
                .construct_object(
                    access.native_class("Engine.PackedCallReceiver").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        let guard = unsafe { access.install_script_scope_observer("packed-values", &[leaf], scope).unwrap() };
        let mut case = 0;
        for typed in [false, true] {
            for distinct in [false, true] {
                for input in [false, true] {
                    for fail in [false, true] {
                        FAIL.set(fail);
                        BODIES.set(0);
                        OBSERVED.with(|events| events.borrow_mut().clear());
                        let mut words = [0_u32; 4];
                        let mut destination = 0x8000_0000 | mask_b;
                        let mut result = 0x1234_5678_u32;
                        unsafe {
                            (*object.cast::<PackedReceiver>()).bits = destination;
                        }
                        let outcome = unsafe {
                            if typed {
                                for (i, value) in [false, true, input].into_iter().enumerate() {
                                    let field = &signature.fields[i];
                                    let slot =
                                        words.as_mut_ptr().cast::<u8>().add(field.offset).cast::<u32>();
                                    if value {
                                        *slot |= field.bit_mask;
                                    }
                                }
                                let destinations = [0, 1].map(|argument| OutDestination {
                                    argument,
                                    storage: CallStorage { address: (&raw mut destination).cast(), len: 4 },
                                    bit_mask: if argument == 1 && distinct { mask_b } else { mask_a },
                                });
                                let mut call = NativeCall::new(
                                    &signature,
                                    CallStorage { address: words.as_mut_ptr().cast(), len: 16 },
                                    Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
                                    &[true, true, true],
                                    &destinations,
                                )
                                .unwrap();
                                access.execute_script_function(object, leaf, &mut call)
                            } else {
                                words[0] = u32::from(input);
                                access.execute_event(
                                    object,
                                    callers[usize::from(distinct)],
                                    words.as_mut_ptr().cast(),
                                    (&raw mut result).cast(),
                                )
                            }
                        };
                        if !typed {
                            destination = unsafe { (*object.cast::<PackedReceiver>()).bits };
                        }
                        let expected = if fail {
                            0x8000_0000 | mask_b
                        } else if distinct {
                            0x8000_0000 | mask_a
                        } else {
                            0x8000_0000 | mask_b
                        };
                        let observation = (
                            outcome.err().map(|e| e.diagnostic().to_owned()),
                            words,
                            result,
                            destination,
                            OBSERVED.with(|events| events.borrow().clone()),
                        );
                        fs::write(root.join(format!("mode-{}-case-{case}.txt", usize::from(compiled))), format!("typed={typed} distinct={distinct} input={input} fail={fail} masks={mask_a:#x},{mask_b:#x}\n{observation:#?}\n")).unwrap();
                        assert_eq!(observation.0.is_some(), fail);
                        assert_eq!(BODIES.get(), usize::from(compiled));
                        assert_eq!(observation.4.len(), 2, "callee scope enters and exits once");
                        let expected_second = typed || distinct;
                        assert_eq!(
                            observation.4[0],
                            (false, expected_second, input),
                            "callee argument values"
                        );
                        assert_eq!(
                            observation.4[1],
                            (true, false, input),
                            "callee partial parameter effects"
                        );
                        if typed {
                            let bit = |index: usize| {
                                let field = &signature.fields[index];
                                words[field.offset / 4] & field.bit_mask != 0
                            };
                            assert_eq!(
                                (bit(0), bit(1), bit(2)),
                                (true, false, input),
                                "nested parameter writes remain visible even on scope error"
                            );
                        }
                        assert_eq!(
                            destination, expected,
                            "ordered packed copyback, typed={typed}, distinct={distinct}, fail={fail}"
                        );
                        assert_eq!(result, u32::from(input), "direct result survives scope failure");
                        if !compiled {
                            reference.push(observation);
                        } else {
                            assert_eq!(
                                observation, reference[case],
                                "typed={typed} input={input} fail={fail}"
                            );
                        }
                        case += 1;
                    }
                }
            }
        }
        FAIL.set(false);
        drop(guard);
        owner.shutdown().unwrap();
    }
}
