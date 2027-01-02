//! Saved-script assignment into a live reflected receiver field on leaf exit failure.
use super::*;
use hp2_core::script_aot::{Frame, rd};

#[repr(C)]
struct Receiver {
    raw: UObject,
    value: i32,
    bits: u32,
    text: TArrayRaw,
    target: *mut UObject,
    vector: [f32; 3],
}
const OPS: hp2_core::object_owner::ClassOps =
    hp2_core::core_class_specs::NativeRecordKind::Object.operations();
static CLASSES: &[hp2_core::core_class_specs::NativeClassSpec] =
    &[hp2_core::core_class_specs::NativeClassSpec {
        short_name: "AssignmentReceiver",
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
        properties: &[
            hp2_core::core_class_specs::StartupProperty {
                name: "Value",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Int,
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, value),
                array_dim: 1,
            },
            hp2_core::core_class_specs::StartupProperty {
                name: "Bits",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Bool { bit_mask: 64 },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, bits),
                array_dim: 1,
            },
            hp2_core::core_class_specs::StartupProperty {
                name: "Text",
                kind: hp2_core::core_class_specs::StartupPropertyKind::String,
                category: "Fixture",
                property_flags: 0x400001,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, text),
                array_dim: 1,
            },
            hp2_core::core_class_specs::StartupProperty {
                name: "Target",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Object { class: "Object" },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, target),
                array_dim: 1,
            },
            hp2_core::core_class_specs::StartupProperty {
                name: "Vector",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Struct {
                    name: "AssignmentVector",
                    fields: &[
                        hp2_core::core_class_specs::StartupStructField {
                            name: "X",
                            kind: hp2_core::core_class_specs::StartupScalarKind::Float,
                            offset: 0,
                        },
                        hp2_core::core_class_specs::StartupStructField {
                            name: "Y",
                            kind: hp2_core::core_class_specs::StartupScalarKind::Float,
                            offset: 4,
                        },
                        hp2_core::core_class_specs::StartupStructField {
                            name: "Z",
                            kind: hp2_core::core_class_specs::StartupScalarKind::Float,
                            offset: 8,
                        },
                    ],
                },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, vector),
                array_dim: 1,
            },
        ],
        defaults: &[],
    }];
const NAMES: [&str; 9] = [
    "Run",
    "Context",
    "NullContext",
    "NullContextZero",
    "ClassContext",
    "NullClass",
    "NullClassZero",
    "Cast",
    "Arithmetic",
];
const IDS: [&str; 9] = [
    "AssignmentForwardFixture.Suite.Run",
    "AssignmentForwardFixture.Suite.Context",
    "AssignmentForwardFixture.Suite.NullContext",
    "AssignmentForwardFixture.Suite.NullContextZero",
    "AssignmentForwardFixture.Suite.ClassContext",
    "AssignmentForwardFixture.Suite.NullClass",
    "AssignmentForwardFixture.Suite.NullClassZero",
    "AssignmentForwardFixture.Suite.Cast",
    "AssignmentForwardFixture.Suite.Arithmetic",
];
const FIELD_IDS: [&str; 9] = [
    "AssignmentForwardFixture.Suite.Run.ReturnValue",
    "AssignmentForwardFixture.Suite.Context.ReturnValue",
    "AssignmentForwardFixture.Suite.NullContext.ReturnValue",
    "AssignmentForwardFixture.Suite.NullContextZero.ReturnValue",
    "AssignmentForwardFixture.Suite.ClassContext.ReturnValue",
    "AssignmentForwardFixture.Suite.NullClass.ReturnValue",
    "AssignmentForwardFixture.Suite.NullClassZero.ReturnValue",
    "AssignmentForwardFixture.Suite.Cast.ReturnValue",
    "AssignmentForwardFixture.Suite.Arithmetic.ReturnValue",
];
const LEAF: &str = "AssignmentForwardFixture.Suite.Leaf";
static FIELDS: [OnceLock<[ScriptFieldDescriptor; 1]>; 9] = [const { OnceLock::new() }; 9];
static CATALOG: OnceLock<Vec<ScriptBindingDescriptor>> = OnceLock::new();
thread_local! {
    static SEEN: Cell<i32> = const { Cell::new(-1) };
    static OLD_TEMP: Cell<bool> = const { Cell::new(false) };
    static FUNCTIONS: Cell<[*mut UFunction; 9]> = const { Cell::new([ptr::null_mut(); 9]) };
    static RECEIVER: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static WARNINGS: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
}

fn capture(_: CoreAccess<'_>, _: i32, value: &[u32]) -> RuntimeResult<()> {
    WARNINGS.with(|warnings| warnings.borrow_mut().push(value.to_vec()));
    Ok(())
}

fn fixture_owner(root: &Path) -> CoreOwner {
    // SAFETY: the registered class layout describes Receiver and its reflected property.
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

fn save(root: &Path) -> [[u8; 32]; 9] {
    let owner = fixture_owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("AssignmentForwardFixture", FindName::Add).unwrap(),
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
        (*leaf).function_flags |= 0x2000;
        (*suite).properties_align = 4;
        (*suite).children = callers[0].cast();
        for pair in callers.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*callers[8].cast::<UField>()).next = leaf.cast();
        let class = access.native_class("Core.AssignmentReceiver").unwrap();
        let name = access.intern_str("Value", FindName::Find).unwrap();
        let property = access
            .find_field(class.cast(), name, access.native_class("Property").unwrap())
            .cast::<UProperty>();
        assert!(!property.is_null());
        let mut hashes = [[0; 32]; 9];
        let mut scripts = Vec::new();
        for (n, caller) in callers.into_iter().enumerate() {
            let mut code = vec![generated::EX_Let as u8, generated::EX_InstanceVariable as u8];
            code.extend((*property.cast::<UObject>()).index.to_le_bytes());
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
            }
            if n == 8 {
                code.push(146);
            }
            code.push(generated::EX_FinalFunction as u8);
            code.extend((*leaf.cast::<UObject>()).index.to_le_bytes());
            code.push(generated::EX_EndFunctionParms as u8);
            if n == 8 {
                code.push(generated::EX_IntConst as u8);
                code.extend(1_i32.to_le_bytes());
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
        let mut scripts = Scripts(scripts);
        for (function, bytes) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: bytes.as_mut_ptr().cast(),
                num: bytes.len() as i32,
                max: bytes.len() as i32,
            };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/AssignmentForwardFixture.u"), None)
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
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let l = f.lv((&raw mut (*object.cast::<Receiver>()).value).cast(), "Value", 0);
        let n = FUNCTIONS.get().iter().position(|candidate| *candidate == function).unwrap();
        if matches!(n, 2 | 3 | 5 | 6) {
            if n >= 4 {
                f.none_class(8)?;
            } else {
                f.none_context(8)?;
            }
            f.note("");
            if n == 2 || n == 5 {
                ptr::write_bytes(l.addr, 0, 4);
            }
            return Ok(());
        }
        let receiver = if n == 4 { f.class_default(access.native_class("Object")?.cast())? } else { object };
        let leaf = f.resolve_exact(receiver, LEAF)?;
        if OLD_TEMP.get() || n >= 7 {
            let value = f.invoke::<_, 4, 4>(leaf, receiver, 0, 0, None, |_| Ok(()), |p, _| rd::<i32>(p))?;
            let value = if n == 7 {
                hp2_core::script_aot::cv::float_to_int(hp2_core::script_aot::cv::int_to_float(value))
            } else if n == 8 {
                hp2_core::vm_scalar::integer(146, value, 1, 0)
            } else {
                value
            };
            l.addr.cast::<i32>().write(value);
        } else {
            f.invoke_into::<4, 4>(leaf, receiver, 0, 0, None, l.addr, 4, "Core.IntProperty", None, |_| {
                Ok(())
            })?;
        }
        Ok(())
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
        return Err(RuntimeError::new("assignment leaf exit"));
    }
    Ok(())
}

#[test]
fn leaf_exit_observes_assignment_before_error() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("assignment-forward-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_sha = save(&root);
    let package_sha = hash(&fs::read(root.join("System/AssignmentForwardFixture.u")).unwrap());
    let mut reference_warnings = Vec::new();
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
                        let sig = signature(access, *function, IDS[n], [FIELD_IDS[n]], &FIELDS[n]);
                        ScriptBindingDescriptor {
                            identity: IDS[n],
                            package_sha256: package_sha,
                            body_sha256: body_sha[n],
                            signature: sig,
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
                    access.native_class("Core.AssignmentReceiver").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        RECEIVER.set(object);
        let guard =
            unsafe { access.install_script_scope_observer("assignment-forward", &[leaf], scope).unwrap() };
        for (n, function) in functions.into_iter().enumerate() {
            for old_temp in [false, true] {
                if old_temp && (!compiled || n != 0) {
                    continue;
                }
                OLD_TEMP.set(old_temp);
                SEEN.set(-1);
                WARNINGS.with(|warnings| warnings.borrow_mut().clear());
                unsafe {
                    (*object.cast::<Receiver>()).value = 11;
                }
                let mut params = 0_i32;
                let mut result = 0_i32;
                let outcome = unsafe {
                    access.execute_event(object, function, (&raw mut params).cast(), (&raw mut result).cast())
                };
                let null = matches!(n, 2 | 3 | 5 | 6);
                if null {
                    let warnings = WARNINGS.with(|warnings| warnings.borrow().clone());
                    assert_eq!(warnings.len(), 1, "{} warning", NAMES[n]);
                    if compiled {
                        assert_eq!(warnings, reference_warnings[n], "{} warning and PC", NAMES[n]);
                    } else {
                        while reference_warnings.len() <= n {
                            reference_warnings.push(Vec::new());
                        }
                        reference_warnings[n] = warnings;
                    }
                }
                assert_eq!(outcome.is_err(), !null, "{} compiled={compiled}", NAMES[n]);
                let expected = if n == 2 || n == 5 {
                    0
                } else if null || n >= 7 || old_temp {
                    11
                } else {
                    37
                };
                let observed = if null {
                    -1
                } else if n >= 7 || old_temp {
                    11
                } else {
                    37
                };
                assert_eq!(
                    SEEN.get(),
                    observed,
                    "observer {} compiled={compiled} old_temp={old_temp}",
                    NAMES[n]
                );
                assert_eq!(
                    unsafe { (*object.cast::<Receiver>()).value },
                    expected,
                    "after {} compiled={compiled} old_temp={old_temp}",
                    NAMES[n]
                );
            }
        }
        if compiled {
            OLD_TEMP.set(false);
            unsafe {
                (*object.cast::<Receiver>()).value = 11;
            }
            let signature = signature(access, functions[0], IDS[0], [FIELD_IDS[0]], &FIELDS[0]);
            let mut params = 0_i32;
            let mut result = -17_i32;
            let mut call = unsafe {
                NativeCall::new_output(
                    &signature,
                    CallStorage { address: (&raw mut params).cast(), len: 4 },
                    CallStorage { address: (&raw mut result).cast(), len: 4 },
                    &[],
                    &[],
                )
                .unwrap()
            };
            assert!(unsafe { access.execute_script_function(object, functions[0], &mut call) }.is_err());
            assert!(!call.return_is_initialized(), "assignment to a field must not publish the outer result");
            assert_eq!(result, -17);
            assert_eq!(unsafe { (*object.cast::<Receiver>()).value }, 37);
        }
        drop(guard);
        OLD_TEMP.set(false);
        owner.shutdown().unwrap();
    }
}

const TYPE_CALLERS: [&str; 5] = [
    "AssignmentTypesFixture.Suite.String",
    "AssignmentTypesFixture.Suite.Object",
    "AssignmentTypesFixture.Suite.Vector",
    "AssignmentTypesFixture.Suite.Bool",
    "AssignmentTypesFixture.Suite.Out",
];
const TYPE_FIELDS: [&str; 5] = [
    "AssignmentTypesFixture.Suite.String.ReturnValue",
    "AssignmentTypesFixture.Suite.Object.ReturnValue",
    "AssignmentTypesFixture.Suite.Vector.ReturnValue",
    "AssignmentTypesFixture.Suite.Bool.ReturnValue",
    "AssignmentTypesFixture.Suite.Out.ReturnValue",
];
const TYPE_LEAVES: [&str; 5] = [
    "AssignmentTypesFixture.Suite.StringLeaf",
    "AssignmentTypesFixture.Suite.ObjectLeaf",
    "AssignmentTypesFixture.Suite.VectorLeaf",
    "AssignmentTypesFixture.Suite.BoolLeaf",
    "AssignmentTypesFixture.Suite.OutLeaf",
];
static TYPE_FIELDS_SCHEMA: [OnceLock<[ScriptFieldDescriptor; 1]>; 5] = [const { OnceLock::new() }; 5];
static TYPE_CATALOG: OnceLock<Vec<ScriptBindingDescriptor>> = OnceLock::new();
thread_local! {
    static TYPE_FUNCTIONS: Cell<[*mut UFunction; 5]> = const { Cell::new([ptr::null_mut(); 5]) };
    static TYPE_CASE: Cell<usize> = const { Cell::new(0) };
    static TYPE_TEXT: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static TYPE_OBJECT: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static TYPE_VECTOR: Cell<[u32; 3]> = const { Cell::new([0; 3]) };
    static TYPE_BITS: Cell<u32> = const { Cell::new(0) };
    static TYPE_SENTINEL: Cell<i32> = const { Cell::new(-1) };
    static TYPE_FAIL: Cell<bool> = const { Cell::new(true) };
    static TYPE_OUT: Cell<i32> = const { Cell::new(-1) };
}

unsafe fn type_leaf(
    access: CoreAccess<'_>,
    suite: *mut UStruct,
    name: &str,
    n: usize,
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
        let kind = ["StrProperty", "ObjectProperty", "StructProperty", "BoolProperty"][n];
        let property = access
            .construct_object(
                access.native_class(kind).unwrap(),
                function.cast(),
                access.intern_str("ReturnValue", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        let size = [16, std::mem::size_of::<*mut UObject>(), 12, 4][n];
        (*property).array_dim = 1;
        (*property).element_size = size as i32;
        (*property).offset = 0;
        (*property).property_flags = if n == 0 { 0x400480 } else { 0x480 };
        if n == 0 {
            (*function.cast::<UStruct>()).constructor_link = property.cast();
        }
        if n == 1 {
            (*property.cast::<generated::UObjectProperty>()).property_class =
                access.native_class("Object").unwrap().cast();
        }
        if n == 2 {
            (*property.cast::<generated::UStructProperty>()).r#struct = vector.cast();
        }
        if n == 3 {
            (*property.cast::<generated::UBoolProperty>()).bit_mask = 1;
        }
        (*function).function_flags = 2 | 0x2000;
        (*function).num_parms = 1;
        (*function).parms_size = size as u16;
        (*function).return_value_offset = 0;
        (*function.cast::<UStruct>()).children = property.cast();
        (*function.cast::<UStruct>()).properties_size = size as i32;
        (*function.cast::<UStruct>()).properties_align = 4;
        function
    }
}

fn save_types(root: &Path) -> [[u8; 32]; 5] {
    let owner = fixture_owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("AssignmentTypesFixture", FindName::Add).unwrap(),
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
        let callers =
            ["String", "Object", "Vector", "Bool", "Out"].map(|name| make_function(access, suite, name));
        let class = access.native_class("Core.AssignmentReceiver").unwrap();
        let properties = ["Text", "Target", "Vector", "Bits", "Value"].map(|name| {
            let index = access.intern_str(name, FindName::Find).unwrap();
            let property = access
                .find_field(class.cast(), index, access.native_class("Property").unwrap())
                .cast::<UProperty>();
            assert!(!property.is_null());
            property
        });
        let vector = (*properties[2].cast::<generated::UStructProperty>()).r#struct.cast::<UStruct>();
        let leaves: [*mut UFunction; 5] = std::array::from_fn(|n| {
            if n < 4 {
                type_leaf(access, suite, ["StringLeaf", "ObjectLeaf", "VectorLeaf", "BoolLeaf"][n], n, vector)
            } else {
                let leaf = make_function(access, suite, "OutLeaf");
                let result = (*leaf.cast::<UStruct>()).children.cast::<UProperty>();
                let second = int_out_parameter(access, leaf, "Second", 4, result.cast());
                let first = int_out_parameter(access, leaf, "First", 0, second.cast());
                (*result).offset = 8;
                (*leaf.cast::<UStruct>()).children = first.cast();
                (*leaf.cast::<UStruct>()).properties_size = 12;
                (*leaf).num_parms = 3;
                (*leaf).parms_size = 12;
                (*leaf).return_value_offset = 8;
                (*leaf).function_flags |= 0x2000;
                leaf
            }
        });
        (*suite).properties_align = 4;
        (*suite).children = callers[0].cast();
        for pair in callers.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*callers[4].cast::<UField>()).next = leaves[0].cast();
        for pair in leaves.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        let mut scripts = Vec::new();
        let mut hashes = [[0; 32]; 5];
        for n in 0..5 {
            let mut code = vec![if n == 3 { generated::EX_LetBool as u8 } else { generated::EX_Let as u8 }];
            if n == 3 {
                code.push(generated::EX_BoolVariable as u8);
            }
            code.push(generated::EX_InstanceVariable as u8);
            code.extend((*properties[n].cast::<UObject>()).index.to_le_bytes());
            code.push(generated::EX_FinalFunction as u8);
            code.extend((*leaves[n].cast::<UObject>()).index.to_le_bytes());
            if n == 4 {
                for _ in 0..2 {
                    code.push(generated::EX_InstanceVariable as u8);
                    code.extend((*properties[n].cast::<UObject>()).index.to_le_bytes());
                }
            }
            code.extend([
                generated::EX_EndFunctionParms as u8,
                hp2_core::expression_archive::token::RETURN,
                generated::EX_Nothing as u8,
            ]);
            hashes[n] = hash(&code);
            scripts.push((callers[n], code));
            let mut leaf = Vec::new();
            if n == 4 {
                let first = (*leaves[n].cast::<UStruct>()).children.cast::<UProperty>();
                let second = (*first.cast::<UField>()).next.cast::<UProperty>();
                for (property, value) in [(first, 21_i32), (second, 22_i32)] {
                    leaf.extend([generated::EX_Let as u8, generated::EX_LocalVariable as u8]);
                    leaf.extend((*property.cast::<UObject>()).index.to_le_bytes());
                    leaf.push(generated::EX_IntConst as u8);
                    leaf.extend(value.to_le_bytes());
                }
            }
            leaf.push(hp2_core::expression_archive::token::RETURN);
            match n {
                0 => leaf.extend([generated::EX_StringConst as u8, b'N', b'E', b'W', 0]),
                1 => {
                    leaf.extend([
                        generated::EX_New as u8,
                        generated::EX_NoObject as u8,
                        generated::EX_NameConst as u8,
                    ]);
                    leaf.extend(0_i32.to_le_bytes());
                    leaf.extend([generated::EX_IntZero as u8, generated::EX_ObjectConst as u8]);
                    leaf.extend(
                        (*access.native_class("Object").unwrap().cast::<UObject>()).index.to_le_bytes(),
                    );
                }
                2 => {
                    leaf.push(hp2_core::expression_archive::token::VECTOR_CONST);
                    for value in [1.25_f32, -2.5, 7.0] {
                        leaf.extend(value.to_bits().to_le_bytes());
                    }
                }
                3 => leaf.push(0x27),
                _ => {
                    leaf.push(generated::EX_IntConst as u8);
                    leaf.extend(37_i32.to_le_bytes());
                }
            }
            leaf.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
            scripts.push((leaves[n], leaf));
        }
        let mut scripts = Scripts(scripts);
        for (function, bytes) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: bytes.as_mut_ptr().cast(),
                num: bytes.len() as i32,
                max: bytes.len() as i32,
            };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/AssignmentTypesFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}

unsafe fn type_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let n = TYPE_FUNCTIONS.get().iter().position(|candidate| *candidate == function).unwrap();
        let receiver = object.cast::<Receiver>();
        let address = match n {
            0 => (&raw mut (*receiver).text).cast(),
            1 => (&raw mut (*receiver).target).cast(),
            2 => (&raw mut (*receiver).vector).cast(),
            3 => (&raw mut (*receiver).bits).cast(),
            _ => (&raw mut (*receiver).value).cast(),
        };
        let l = f.lv(address, ["Text", "Target", "Vector", "Bits", "Value"][n], if n == 3 { 64 } else { 0 });
        let leaf = f.resolve_exact(object, TYPE_LEAVES[n])?;
        match n {
            0 => f.invoke_into::<16, 16>(
                leaf,
                object,
                0,
                0,
                None,
                l.addr,
                16,
                "Core.StrProperty",
                None,
                |_| Ok(()),
            )?,
            1 => f.invoke_into::<8, 8>(
                leaf,
                object,
                0,
                0,
                None,
                l.addr,
                8,
                "Core.ObjectProperty",
                None,
                |_| Ok(()),
            )?,
            2 => f.invoke_into::<12, 12>(
                leaf,
                object,
                0,
                0,
                None,
                l.addr,
                12,
                "Core.StructProperty",
                None,
                |_| Ok(()),
            )?,
            3 => {
                let value =
                    f.invoke::<_, 4, 4>(leaf, object, 0, 0, None, |_| Ok(()), |p, _| rd::<u32>(p) != 0)?;
                hp2_core::script_aot::wr_bool(l.addr, 64, value);
            }
            _ => f.invoke_into::<12, 4>(
                leaf,
                object,
                0,
                0,
                None,
                l.addr,
                4,
                "Core.IntProperty",
                None,
                |args| {
                    args.out(hp2_core::script_aot::Slot::Int, l)?;
                    args.out(hp2_core::script_aot::Slot::Int, l)
                },
            )?,
        }
        Ok(())
    }
}

unsafe fn type_scope(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if let ScriptScopePhase::Exit { .. } = phase {
        unsafe {
            let receiver = RECEIVER.get().cast::<Receiver>();
            match TYPE_CASE.get() {
                0 => {
                    let value = (&raw const (*receiver).text).read_unaligned();
                    let units = if value.num == 0 {
                        &[][..]
                    } else {
                        std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize)
                    };
                    TYPE_TEXT.with(|seen| *seen.borrow_mut() = units.to_vec());
                }
                1 => {
                    let value = (*receiver).target;
                    assert!(!value.is_null(), "leaf assigned its new object before exit");
                    let index = (*value).index;
                    TYPE_OBJECT.set(value);
                    access.collect_garbage(0, 0, &|_| Ok(()))?;
                    assert_eq!(access.object_at(index), value, "assigned object survives collecting exit");
                    assert!(
                        access.object_at(TYPE_SENTINEL.get()).is_null(),
                        "collection reclaimed the unrooted sentinel"
                    );
                }
                2 => TYPE_VECTOR.set((*receiver).vector.map(f32::to_bits)),
                3 => TYPE_BITS.set((*receiver).bits),
                _ => TYPE_OUT.set((*receiver).value),
            }
        }
        if TYPE_FAIL.get() {
            return Err(RuntimeError::new("assignment typed leaf exit"));
        }
    }
    Ok(())
}

#[test]
fn managed_object_vector_and_bool_assignment_on_exit_failure() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("assignment-types-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save_types(&root);
    let package_sha = hash(&fs::read(root.join("System/AssignmentTypesFixture.u")).unwrap());
    for compiled in [false, true] {
        let owner = fixture_owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(access.native_class("Function").unwrap(), ptr::null_mut(), &text(name), 1)
                .unwrap()
                .cast::<UFunction>()
        };
        let callers = TYPE_CALLERS.map(load);
        let leaves = TYPE_LEAVES.map(load);
        TYPE_FUNCTIONS.set(callers);
        if compiled {
            let catalog = TYPE_CATALOG.get_or_init(|| {
                callers
                    .iter()
                    .enumerate()
                    .map(|(n, function)| {
                        let sig = signature(
                            access,
                            *function,
                            TYPE_CALLERS[n],
                            [TYPE_FIELDS[n]],
                            &TYPE_FIELDS_SCHEMA[n],
                        );
                        ScriptBindingDescriptor {
                            identity: TYPE_CALLERS[n],
                            package_sha256: package_sha,
                            body_sha256: hashes[n],
                            signature: sig,
                            receiver_fields: &[],
                            body: type_body,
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
                    access.native_class("Core.AssignmentReceiver").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        unsafe {
            access.add_root(object);
            for value in callers.into_iter().chain(leaves) {
                access.add_root(value.cast());
            }
        }
        RECEIVER.set(object);
        let guard =
            unsafe { access.install_script_scope_observer("assignment-types", &leaves, type_scope).unwrap() };
        for (n, &caller) in callers.iter().enumerate() {
            for fail in if n == 4 { &[true, false][..] } else { &[true][..] } {
                TYPE_CASE.set(n);
                TYPE_FAIL.set(*fail);
                TYPE_OBJECT.set(ptr::null_mut());
                let receiver = object.cast::<Receiver>();
                unsafe {
                    access.assign_fstring(&raw mut (*receiver).text, &[79, 76, 68, 0]).unwrap();
                    (*receiver).value = 11;
                    (*receiver).vector = [-1.0; 3];
                    (*receiver).bits = 0x85;
                    (*receiver).target = access
                        .construct_object(
                            access.native_class("Object").unwrap(),
                            access.transient_package(),
                            0,
                            0,
                            ptr::null_mut(),
                        )
                        .unwrap();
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
                TYPE_SENTINEL.set(unsafe { (*sentinel).index });
                let mut params = 0_i32;
                let mut result = 0_i32;
                let outcome = unsafe {
                    access.execute_event(object, caller, (&raw mut params).cast(), (&raw mut result).cast())
                };
                assert_eq!(outcome.is_err(), *fail, "case={n} compiled={compiled}");
                unsafe {
                    match n {
                        0 => {
                            assert_eq!(TYPE_TEXT.with(|v| v.borrow().clone()), [78, 69, 87, 0]);
                            let value = (&raw const (*receiver).text).read_unaligned();
                            assert_eq!(
                                std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize),
                                &[78, 69, 87, 0]
                            );
                        }
                        1 => assert_eq!((*receiver).target, TYPE_OBJECT.get()),
                        2 => {
                            assert_eq!(TYPE_VECTOR.get(), [1.25_f32, -2.5, 7.0].map(f32::to_bits));
                            assert_eq!((*receiver).vector.map(f32::to_bits), TYPE_VECTOR.get());
                        }
                        3 => {
                            assert_eq!(TYPE_BITS.get(), 0x85);
                            assert_eq!((*receiver).bits, 0x85);
                        }
                        _ => {
                            assert_eq!(TYPE_OUT.get(), 37);
                            assert_eq!((*receiver).value, if *fail { 37 } else { 22 });
                        }
                    }
                }
            }
        }
        drop(guard);
        {
            for value in callers.into_iter().chain(leaves) {
                access.remove_root(value.cast());
            }
            access.remove_root(object);
        }
        owner.shutdown().unwrap();
    }
}
