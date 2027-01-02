//! Saved-bytecode assignment behavior compared with an actual compiled Frame body.
use super::*;
use hp2_core::script_aot::{Frame, wr_bool};

#[repr(C)]
struct Receiver {
    raw: UObject,
    bits: u32,
}

const OBJECT_OPS: hp2_core::object_owner::ClassOps =
    hp2_core::core_class_specs::NativeRecordKind::Object.operations();
static CLASSES: &[hp2_core::core_class_specs::NativeClassSpec] =
    &[hp2_core::core_class_specs::NativeClassSpec {
        short_name: "NoneBoolReceiver",
        package: "Core",
        super_name: Some("Object"),
        within: "Object",
        flags: 0,
        object_flags: 4 | 0x0008_0000 | 0x0000_4000 | 0x0400_0000,
        config: "System",
        guid: [0; 4],
        kind: hp2_core::core_class_specs::NativeRecordKind::Object,
        layout: Some(std::alloc::Layout::new::<Receiver>()),
        operations: Some(OBJECT_OPS),
        properties: &[
            hp2_core::core_class_specs::StartupProperty {
                name: "bFirst",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Bool { bit_mask: 64 },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, bits),
                array_dim: 1,
            },
            hp2_core::core_class_specs::StartupProperty {
                name: "bSecond",
                kind: hp2_core::core_class_specs::StartupPropertyKind::Bool { bit_mask: 128 },
                category: "Fixture",
                property_flags: 1,
                object_flags: 4,
                inner_name: None,
                offset: std::mem::offset_of!(Receiver, bits),
                array_dim: 1,
            },
        ],
        defaults: &[],
    }];
const FUNCTION: &str = "SavedNoneBoolFixture.Suite.Run";
static FIELDS: OnceLock<[ScriptFieldDescriptor; 2]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static RUNS: Cell<usize> = const { Cell::new(0) };
}

fn capture(_: CoreAccess<'_>, _: i32, text: &[u32]) -> RuntimeResult<()> {
    LOG.with(|log| log.borrow_mut().push(text.iter().filter_map(|unit| char::from_u32(*unit)).collect()));
    Ok(())
}

fn fixture_owner(root: &Path) -> CoreOwner {
    // SAFETY: the class layout and lifecycle describe Receiver, and fixture metadata is trusted.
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

fn field(access: CoreAccess<'_>, name: &str) -> *mut UProperty {
    let class = access.native_class("Core.NoneBoolReceiver").unwrap();
    let name = access.intern_str(name, FindName::Find).unwrap();
    let property = unsafe { access.find_field(class.cast(), name, access.native_class("Property").unwrap()) }
        .cast::<UProperty>();
    assert!(!property.is_null());
    property
}

fn variable(code: &mut Vec<u8>, opcode: u8, property: *mut UProperty) {
    code.push(opcode);
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}
fn bool_instance(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_BoolVariable as u8);
    variable(code, generated::EX_InstanceVariable as u8, property);
}

fn save(root: &Path) -> [u8; 32] {
    let owner = fixture_owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedNoneBoolFixture", FindName::Add).unwrap(),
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
        let function = make_function(access, suite, "Run");
        let effect = access
            .construct_object(
                access.native_class("IntProperty").unwrap(),
                function.cast(),
                access.intern_str("Effect", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*effect).array_dim = 1;
        (*effect).element_size = 4;
        (*effect).offset = 4;
        let result = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        (*result.cast::<UField>()).next = effect.cast();
        (*function.cast::<UStruct>()).properties_size = 8;
        (*suite).properties_align = 4;
        (*suite).children = function.cast();

        // Each null context skips its instance property; nested RHS assignments expose effects.
        let mut code =
            vec![generated::EX_Let as u8, generated::EX_Context as u8, generated::EX_NoObject as u8];
        code.extend(5_u16.to_le_bytes());
        code.push(4);
        variable(&mut code, generated::EX_InstanceVariable as u8, field(access, "bFirst"));
        code.push(generated::EX_Let as u8);
        variable(&mut code, generated::EX_LocalVariable as u8, effect);
        code.push(generated::EX_IntConst as u8);
        code.extend(42_i32.to_le_bytes());
        code.extend([generated::EX_LetBool as u8, generated::EX_Context as u8, generated::EX_NoObject as u8]);
        code.extend(5_u16.to_le_bytes());
        code.push(4);
        variable(&mut code, generated::EX_InstanceVariable as u8, field(access, "bFirst"));
        code.push(generated::EX_LetBool as u8);
        bool_instance(&mut code, field(access, "bFirst"));
        code.push(0x27); // True
        code.push(generated::EX_LetBool as u8);
        bool_instance(&mut code, field(access, "bSecond"));
        code.push(0x28); // False
        code.push(hp2_core::expression_archive::token::RETURN);
        variable(&mut code, generated::EX_LocalVariable as u8, effect);
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = hash(&code);
        let mut scripts = Scripts(vec![(function, code)]);
        let bytes = &mut scripts.0[0].1;
        (*function.cast::<UStruct>()).script =
            TArrayRaw { data: bytes.as_mut_ptr().cast(), num: bytes.len() as i32, max: bytes.len() as i32 };
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedNoneBoolFixture.u"), None)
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
    RUNS.set(RUNS.get() + 1);
    unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        f.none_context(3)?;
        f.assign_none(11)?;
        f.lv(f.local(4), "Effect", 0).addr.cast::<i32>().write(42);
        f.step()?;
        f.note("");
        f.none_context(25)?;
        let bits = (&raw mut (*object.cast::<Receiver>()).bits).cast::<u8>();
        let first = f.lv(bits, "bFirst", 64);
        wr_bool(first.addr, first.mask, true);
        f.step()?;
        let second = f.lv(bits, "bSecond", 128);
        wr_bool(second.addr, second.mask, false);
        f.step()?;
        f.note("Effect");
        f.ret_int(f.local(4).cast::<i32>().read())
    }
}

#[test]
fn none_assignments_evaluate_rhs_and_packed_bool_writes_preserve_neighbors() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("none-bool-contract-{}", std::process::id()));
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
    let package_sha = hash(&fs::read(root.join("System/SavedNoneBoolFixture.u")).unwrap());
    let mut baseline = Vec::new();
    for compiled in [false, true] {
        let owner = fixture_owner(&root);
        let access = owner.access();
        let function = unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(FUNCTION),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        assert!(!function.is_null());
        if compiled {
            let sig = signature(
                access,
                function,
                FUNCTION,
                ["SavedNoneBoolFixture.Suite.Run.ReturnValue", "SavedNoneBoolFixture.Suite.Run.Effect"],
                &FIELDS,
            );
            assert_eq!((sig.properties_size, sig.properties_align), (8, 4));
            let catalog = CATALOG.get_or_init(|| {
                [ScriptBindingDescriptor {
                    identity: FUNCTION,
                    package_sha256: package_sha,
                    body_sha256: body_sha,
                    signature: sig,
                    receiver_fields: &[],
                    body,
                    entry: hp2_core::script_runtime::local_entry::<8, 4>,
                }]
            });
            access.install_compiled_scripts(catalog).unwrap();
        }
        let object = unsafe {
            access
                .construct_object(
                    access.native_class("Core.NoneBoolReceiver").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        unsafe {
            (*object.cast::<Receiver>()).bits = 0x85;
        }
        LOG.with(|log| log.borrow_mut().clear());
        RUNS.set(0);
        let mut params = 0_i32;
        let mut result = -1_i32;
        unsafe {
            access
                .execute_event(object, function, (&raw mut params).cast(), (&raw mut result).cast())
                .unwrap();
        }
        assert_eq!(result, 42, "None Let must evaluate its RHS, compiled={compiled}");
        assert_eq!(
            unsafe { (*object.cast::<Receiver>()).bits },
            0x45,
            "None LetBool evaluates its RHS and both masks preserve neighbors, compiled={compiled}"
        );
        assert_eq!(RUNS.get(), usize::from(compiled));
        let warnings: Vec<_> = LOG.with(|log| {
            log.borrow()
                .iter()
                .filter(|line| {
                    line.contains("Attempt to assigned variable through None")
                        || line.contains("Accessed None")
                })
                .cloned()
                .collect()
        });
        assert_eq!(warnings.len(), 3, "two null contexts and only None Let warns: {warnings:?}");
        assert!(
            warnings.iter().any(|line| line.contains("Suite.Run:000B")
                && line.contains("Attempt to assigned variable through None")),
            "original warning offset: {warnings:?}"
        );
        if compiled {
            assert_eq!(warnings, baseline, "exact warning text and offset");
        } else {
            baseline = warnings;
        }
        owner.shutdown().unwrap();
    }
}
