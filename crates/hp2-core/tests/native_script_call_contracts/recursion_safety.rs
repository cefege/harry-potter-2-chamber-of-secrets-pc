//! Common event-depth safety through saved VM and compiled script bodies.
use super::*;

const IDENTITY: &str = "RecursionSafetyFixture.Suite.Work";
const BODY_MESSAGE: &str = "recursion-safety-body";
const LIMIT: usize = 250;
static FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static RECEIVER: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static REQUESTED: Cell<usize> = const { Cell::new(0) };
    static BODIES: Cell<usize> = const { Cell::new(0) };
    static RESET_AT: Cell<usize> = const { Cell::new(0) };
    static REENTER_CRITICAL: Cell<bool> = const { Cell::new(false) };
    static FAIL_CRITICAL: Cell<bool> = const { Cell::new(false) };
    static CRITICALS: Cell<usize> = const { Cell::new(0) };
    static REENTRY: RefCell<Option<(String, i32)>> = const { RefCell::new(None) };
    static VALUES: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn capture(access: CoreAccess<'_>, category: i32, units: &[u32]) -> RuntimeResult<()> {
    let message: String = units.iter().filter_map(|unit| char::from_u32(*unit)).collect();
    if message == BODY_MESSAGE {
        OUTPUT.with(|output| output.borrow_mut().push("body"));
        let count = BODIES.get() + 1;
        BODIES.set(count);
        if count == RESET_AT.get() {
            // SAFETY: the whole fixture is serialized; this is the public legacy reset,
            // invoked synchronously while the real script entries remain active.
            unsafe {
                hp2_core::vm_guard::reset(1);
            }
        }
        if count > LIMIT + 2 {
            return Err(RuntimeError::new("recursion test escape"));
        }
        if count < REQUESTED.get() {
            let mut value = 7_i32;
            // SAFETY: receiver, saved function and parameter slot remain live through reentry.
            let result = unsafe {
                access.execute_event(RECEIVER.get(), TARGET.get(), (&raw mut value).cast(), ptr::null_mut())
            };
            VALUES.with(|values| values.borrow_mut().push(value));
            result?;
        }
    } else if message.contains("Infinite script recursion") {
        assert_eq!(category, access.intern_str("Critical", FindName::Find)?);
        OUTPUT.with(|output| output.borrow_mut().push("critical"));
        let count = CRITICALS.get() + 1;
        CRITICALS.set(count);
        // Bound even a broken recursively logging implementation without overflowing the test stack.
        if count > 3 {
            return Err(RuntimeError::new("critical callback storm"));
        }
        if RESET_AT.get() == LIMIT + 1 {
            // SAFETY: resetting legacy diagnostics cannot discard outstanding live entries.
            unsafe {
                hp2_core::vm_guard::reset(1);
            }
        }
        if REENTER_CRITICAL.get() {
            let mut value = 7_i32;
            // SAFETY: this synchronous diagnostic reentry uses separate parameter storage.
            let result = unsafe {
                access.execute_event(RECEIVER.get(), TARGET.get(), (&raw mut value).cast(), ptr::null_mut())
            };
            let detail = match result {
                Ok(()) => "unexpected success".to_owned(),
                Err(error) => error.to_string(),
            };
            REENTRY.with(|reentry| *reentry.borrow_mut() = Some((detail, value)));
            OUTPUT.with(|output| output.borrow_mut().push("reentry-returned"));
        }
        if FAIL_CRITICAL.get() {
            return Err(RuntimeError::new("critical output failure"));
        }
    }
    Ok(())
}

fn logging_owner(root: &Path) -> CoreOwner {
    // SAFETY: fixture bytecode and reflected records are built by Core's saver below.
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
    // SAFETY: load Core's canonical metadata before constructing or loading the fixture.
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

fn save(root: &Path) -> [u8; 32] {
    let owner = logging_owner(root);
    let access = owner.access();
    // SAFETY: the source metadata and borrowed bytecode stay live through package save.
    let digest = unsafe {
        let logger = access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text("Core.Object.Log"),
                1,
            )
            .unwrap()
            .cast::<UFunction>();
        assert!(!logger.is_null());
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("RecursionSafetyFixture", FindName::Add).unwrap(),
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
        (*function).function_flags = 2;
        (*function).num_parms = 1;
        (*function).parms_size = 4;
        (*function).return_value_offset = u16::MAX;
        let mut code = vec![generated::EX_Let as u8, generated::EX_LocalVariable as u8];
        code.extend((*value.cast::<UObject>()).index.to_le_bytes());
        code.push(generated::EX_IntConst as u8);
        code.extend(42_i32.to_le_bytes());
        code.push(generated::EX_FinalFunction as u8);
        code.extend((*logger.cast::<UObject>()).index.to_le_bytes());
        code.push(generated::EX_StringConst as u8);
        code.extend(BODY_MESSAGE.bytes());
        code.push(0);
        code.push(generated::EX_EndFunctionParms as u8);
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = hash(&code);
        fs::write(root.join("recursion-source-bytecode.bin"), &code).unwrap();
        let mut scripts = Scripts(vec![(function, code)]);
        let bytes = &mut scripts.0[0].1;
        (*function.cast::<UStruct>()).script = TArrayRaw {
            data: bytes.as_mut_ptr().cast(),
            num: bytes.len().try_into().unwrap(),
            max: bytes.len().try_into().unwrap(),
        };
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/RecursionSafetyFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        digest
    };
    owner.shutdown().unwrap();
    digest
}

unsafe fn body(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    call.set_int(CallValue::Argument(0), 0, 42)?;
    let category = access.intern_str("ScriptLog", FindName::Find)?;
    let units = text(BODY_MESSAGE);
    access.emit_log(category, &units[..units.len() - 1])
}

fn clear_case(requested: usize, reset_at: usize, reenter: bool, fail: bool) {
    REQUESTED.set(requested);
    RESET_AT.set(reset_at);
    REENTER_CRITICAL.set(reenter);
    FAIL_CRITICAL.set(fail);
    BODIES.set(0);
    CRITICALS.set(0);
    REENTRY.with(|value| *value.borrow_mut() = None);
    VALUES.with(|values| values.borrow_mut().clear());
    OUTPUT.with(|output| output.borrow_mut().clear());
}

#[test]
fn saved_vm_and_compiled_events_enforce_live_depth_and_recover() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("recursion-safety-contract-{}", std::process::id()));
    // This generous fixture stack permits deep VM and callback frames; it is not a game-thread qualification.
    std::thread::Builder::new().name("recursion-safety-contract".into()).stack_size(64 * 1024 * 1024)
        .spawn(move || {
            assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
            fs::create_dir_all(root.join("System")).unwrap();
            let core = fs::read(retail.join("System/Core.u")).unwrap();
            assert_eq!(core.len(), 61684); assert_eq!(hash(&core), RETAIL_CORE_SHA);
            fs::write(root.join("System/Core.u"), core).unwrap();
            for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
                fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
            }
            let body_sha = save(&root);
            let package_sha = hash(&fs::read(root.join("System/RecursionSafetyFixture.u")).unwrap());
            for compiled in [false, true] {
                let owner = logging_owner(&root); let access = owner.access();
                // SAFETY: Core loads this canonical function from the just-saved package.
                let function = unsafe { access.static_load_object(access.native_class("Function").unwrap(), ptr::null_mut(),
                    &text(IDENTITY), 1).unwrap().cast::<UFunction>() };
                assert!(!function.is_null());
                let schema = signature(access, function, IDENTITY, ["RecursionSafetyFixture.Suite.Work.Value"], &FIELDS);
                if compiled {
                    access.install_compiled_scripts(CATALOG.get_or_init(|| [ScriptBindingDescriptor {
                        identity: IDENTITY, package_sha256: package_sha, body_sha256: body_sha, signature: schema,
                        receiver_fields: &[], body, entry: hp2_core::script_runtime::local_entry::<4, 4>,
                    }])).unwrap();
                }
                // SAFETY: this canonical receiver and saved function remain live until all calls finish.
                let object = unsafe { access.construct_object(access.native_class("Object").unwrap(), access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap() };
                TARGET.set(function); RECEIVER.set(object);
                for (requested, reset_at, reenter, fail) in [
                    (249, 0, false, false), (250, 0, false, false), (251, 0, false, false),
                    (250, 125, false, false), (251, 125, false, false),
                    (251, 0, true, false), (251, 125, true, false),
                    (251, LIMIT + 1, true, false), (251, LIMIT + 1, true, true),
                    (251, 0, false, true),
                ] {
                    // SAFETY: CTest runs this integration binary serially; no guarded calls are active here.
                    unsafe { hp2_core::vm_guard::reset(1); }
                    clear_case(requested, reset_at, reenter, fail);
                    let mut value = 7_i32;
                    let outcome = unsafe { access.execute_event(object, function, (&raw mut value).cast(), ptr::null_mut()) };
                    let exceeded = requested > LIMIT;
                    if exceeded {
                        let error = outcome.unwrap_err().to_string();
                        assert!(error.contains(if fail { "critical output failure" } else { "Infinite script recursion" }),
                            "compiled={compiled} reset={reset_at} reenter={reenter} fail={fail}: {error}");
                        assert!(error.contains("\n\nHistory: entering Core VM event <- "),
                            "entry rejection preserves its innermost diagnostic context; compiled={compiled}: {error}");
                    } else { outcome.unwrap(); }
                    assert_eq!(value, 42, "outer body effects survive nested failure");
                    assert_eq!(BODIES.get(), requested.min(LIMIT), "rejected body must not run; compiled={compiled}");
                    assert_eq!(CRITICALS.get(), usize::from(exceeded), "one diagnostic only; compiled={compiled}");
                    let values = VALUES.with(|values| values.borrow().clone());
                    assert_eq!(values.len(), requested.min(LIMIT) - 1 + usize::from(exceeded));
                    if exceeded { assert_eq!(values[0], 7, "rejected entry leaves its caller's slot untouched"); }
                    assert!(values[usize::from(exceeded)..].iter().all(|value| *value == 42),
                        "admitted body effects survive unwind: {values:?}");
                    let mut expected = vec!["body"; requested.min(LIMIT)];
                    if exceeded { expected.push("critical"); }
                    if reenter { expected.push("reentry-returned"); }
                    assert_eq!(OUTPUT.with(|output| output.borrow().clone()), expected, "diagnostic ordering; compiled={compiled}");
                    if reenter {
                        let (error, rejected_value) = REENTRY.with(|entry| entry.borrow().clone()).expect("diagnostic reentry completed");
                        assert!(error.contains("Infinite script recursion"), "reentry must fail closed: {error}");
                        assert_eq!(rejected_value, 7, "diagnostic reentry must not execute a body");
                    }
                    // No reset here: recovery must follow balanced unwinding, including after an active legacy reset.
                    clear_case(1, 0, false, false);
                    let mut fresh = 7_i32;
                    unsafe { access.execute_event(object, function, (&raw mut fresh).cast(), ptr::null_mut()).unwrap(); }
                    assert_eq!(fresh, 42); assert_eq!(BODIES.get(), 1); assert_eq!(CRITICALS.get(), 0);
                }
                TARGET.set(ptr::null_mut()); RECEIVER.set(ptr::null_mut());
                owner.shutdown().unwrap();
            }
            // SAFETY: leave the legacy counters clean for other tests in this serial process.
            unsafe { hp2_core::vm_guard::reset(1); }
        }).unwrap().join().unwrap();
}
