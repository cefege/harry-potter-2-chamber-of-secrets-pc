//! Native effects bypass script hooks while their callbacks may reenter a script body.
use super::*;

static FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static RECEIVER: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static SIG: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static REENTER: Cell<bool> = const { Cell::new(false) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static NATIVE: Cell<usize> = const { Cell::new(0) };
    static OUTPUTS: Cell<usize> = const { Cell::new(0) };
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}
fn record(value: &str) {
    LOG.with(|log| log.borrow_mut().push(value.to_owned()));
}
fn output(access: CoreAccess<'_>, _: i32, units: &[u32]) -> RuntimeResult<()> {
    if units != text("native-hook-witness").split_last().unwrap().1 {
        return Ok(());
    }
    record("native-output");
    OUTPUTS.set(OUTPUTS.get() + 1);
    if REENTER.replace(false) {
        let signature = SIG.get().unwrap();
        let mut value = 0_i32;
        // SAFETY: a live native output callback reenters with separate reflected return storage.
        let mut call = unsafe {
            NativeCall::new(
                &signature,
                CallStorage { address: (&raw mut value).cast(), len: 4 },
                None,
                &[],
                &[],
            )?
        };
        unsafe {
            access.execute_script_function(RECEIVER.get(), TARGET.get(), &mut call)?;
        }
        assert_eq!(value, 99, "native output callback executes the next nested script effect");
    }
    if FAIL.get() { Err(RuntimeError::new("native output failure")) } else { Ok(()) }
}
fn callback_owner(root: &Path) -> CoreOwner {
    // SAFETY: saved/constructed hook fixtures and their ABI metadata are trusted.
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
            &[],
            None,
        )
    }
    .unwrap();
    let a = owner.access();
    a.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    unsafe {
        a.static_load_class(
            a.native_class("Commandlet").unwrap(),
            ptr::null_mut(),
            &text("Core.SimpleCommandlet"),
            1,
        )
        .unwrap();
    }
    owner
}
fn load(a: CoreAccess<'_>, identity: &str) -> *mut UFunction {
    unsafe {
        a.static_load_object(a.native_class("Function").unwrap(), ptr::null_mut(), &text(identity), 1)
            .unwrap()
            .cast()
    }
}
fn string(code: &mut Vec<u8>, value: &str) {
    code.push(generated::EX_StringConst as u8);
    code.extend(value.bytes());
    code.push(0);
}
fn save(root: &Path) -> [u8; 32] {
    let owner = callback_owner(root);
    let a = owner.access();
    // SAFETY: all borrowed scripts remain pinned until save completes.
    unsafe {
        let setter = load(a, "Core.Object.SetPropertyText");
        let logger = load(a, "Core.Object.Log");
        assert_eq!((*setter).i_native, 0);
        assert_ne!((*setter).function_flags & hp2_core::vm_dispatch::FUNC_NATIVE, 0);
        assert_ne!((*logger).i_native, 0);
        let p = a
            .construct_object(
                a.native_class("Package").unwrap(),
                ptr::null_mut(),
                a.intern_str("NativeHookFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let suite = a
            .construct_object(
                a.native_class("State").unwrap(),
                p,
                a.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let run = make_function(a, suite, "Run");
        let nested = make_function(a, suite, "Nested");
        (*suite).properties_align = 4;
        (*suite).children = run.cast();
        (*run.cast::<UField>()).next = nested.cast();
        let mut run_code = vec![generated::EX_FinalFunction as u8];
        run_code.extend((*setter.cast::<UObject>()).index.to_le_bytes());
        string(&mut run_code, "HelpCmd");
        string(&mut run_code, "native-property-effect");
        run_code.push(generated::EX_EndFunctionParms as u8);
        run_code.push(generated::EX_FinalFunction as u8);
        run_code.extend((*logger.cast::<UObject>()).index.to_le_bytes());
        string(&mut run_code, "native-hook-witness");
        run_code.push(generated::EX_EndFunctionParms as u8);
        run_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8]);
        run_code.extend(42_i32.to_le_bytes());
        run_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
        code.extend(99_i32.to_le_bytes());
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = hash(&code);
        fs::write(root.join("run-source-bytecode.bin"), &run_code).unwrap();
        fs::write(root.join("nested-source-bytecode.bin"), &code).unwrap();
        let mut scripts = Scripts(vec![(run, run_code), (nested, code)]);
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(a.save_package(p, suite.cast(), 4, &root.join("System/NativeHookFixture.u"), None).unwrap());
        drop(scripts);
        owner.shutdown().unwrap();
        digest
    }
}
unsafe fn nested(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    call.set_int(CallValue::Return, 0, 99)
}
fn identity(a: CoreAccess<'_>, f: *mut UFunction, suffix: &str) {
    let id = unsafe { script_binding::function_identity(a, f).unwrap() };
    record(&format!("{id}:{suffix}"));
}
unsafe fn pre(
    a: CoreAccess<'_>,
    _: *mut UObject,
    f: *mut UFunction,
    _: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    assert_eq!(size, 4);
    identity(a, f, "pre");
    Ok(ScriptPreCallDecision::Continue)
}
unsafe fn scope(
    a: CoreAccess<'_>,
    _: *mut UObject,
    f: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    identity(
        a,
        f,
        match phase {
            ScriptScopePhase::Enter => "scope+",
            ScriptScopePhase::Exit { succeeded: true } => "scope-",
            ScriptScopePhase::Exit { succeeded: false } => "scope-failed",
        },
    );
    Ok(())
}
unsafe fn post(
    a: CoreAccess<'_>,
    _: *mut UObject,
    f: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<()> {
    identity(a, f, "post");
    Ok(())
}
#[derive(Debug, PartialEq)]
struct Outcome {
    result: i32,
    error: Option<Vec<u32>>,
    log: Vec<String>,
    property: Vec<u32>,
}
#[test]
fn actual_native_effects_bypass_hooks_and_reentrant_script_calls_match_vm() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("native-hook-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (a, b) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(a), root.join("System").join(b)).unwrap();
    }
    let digest = save(&root);
    let package_sha = hash(&fs::read(root.join("System/NativeHookFixture.u")).unwrap());
    let mut reference = Vec::new();
    for compiled in [false, true] {
        let owner = callback_owner(&root);
        let a = owner.access();
        let run = load(a, "NativeHookFixture.Suite.Run");
        let target = load(a, "NativeHookFixture.Suite.Nested");
        let signature = signature(
            a,
            target,
            "NativeHookFixture.Suite.Nested",
            ["NativeHookFixture.Suite.Nested.ReturnValue"],
            &FIELDS,
        );
        if compiled {
            a.install_compiled_scripts(CATALOG.get_or_init(|| {
                [ScriptBindingDescriptor {
                    identity: "NativeHookFixture.Suite.Nested",
                    package_sha256: package_sha,
                    body_sha256: digest,
                    signature,
                    receiver_fields: &[],
                    body: nested,
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                }]
            }))
            .unwrap();
        }
        let class = unsafe {
            a.static_load_class(
                a.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                1,
            )
            .unwrap()
        };
        let receiver =
            unsafe { a.construct_object(class, a.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap() };
        let help = unsafe {
            a.find_field(
                class.cast(),
                a.intern_str("HelpCmd", FindName::Find).unwrap(),
                a.native_class("StrProperty").unwrap(),
            )
            .cast::<UProperty>()
        };
        assert!(!help.is_null());
        let help_address = unsafe { a.property_address(receiver, help).unwrap().cast::<TArrayRaw>() };
        let logger = load(a, "Core.Object.Log");
        let setter = load(a, "Core.Object.SetPropertyText");
        let before =
            unsafe { a.install_script_pre_observer("native-bypass-pre", &[run, target], pre).unwrap() };
        let scopes =
            unsafe { a.install_script_scope_observer("native-bypass-scope", &[run, target], scope).unwrap() };
        let after = unsafe { a.install_script_observer("native-bypass-post", &[run, target], post).unwrap() };
        // Both native binding forms reject installation without replacing the active script guards.
        for native in [logger, setter] {
            assert!(
                unsafe { a.install_script_pre_observer("invalid-native-pre", &[run, native], pre) }.is_err()
            );
            assert!(
                unsafe { a.install_script_scope_observer("invalid-native-scope", &[run, native], scope) }
                    .is_err()
            );
            assert!(
                unsafe { a.install_script_observer("invalid-native-post", &[run, native], post) }.is_err()
            );
        }
        TARGET.set(target);
        RECEIVER.set(receiver);
        SIG.set(Some(signature));
        for fail in [false, true] {
            FAIL.set(fail);
            REENTER.set(true);
            NATIVE.set(0);
            OUTPUTS.set(0);
            LOG.with(|log| log.borrow_mut().clear());
            let mut result = -1_i32;
            let outcome =
                unsafe { a.execute_event(receiver, run, (&raw mut result).cast(), ptr::null_mut()) };
            assert_eq!(outcome.is_err(), fail);
            assert_eq!(result, if fail { -1 } else { 42 });
            assert_eq!(OUTPUTS.get(), 1);
            assert!(!REENTER.get());
            assert_eq!(NATIVE.get(), usize::from(compiled));
            let property = unsafe {
                let value = help_address.read_unaligned();
                std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize).to_vec()
            };
            assert_eq!(
                property,
                text("native-property-effect"),
                "named native mutation precedes output failure and survives it"
            );
            let log = LOG.with(|log| log.borrow().clone());
            let mut expected = vec![
                "NativeHookFixture.Suite.Run:pre",
                "NativeHookFixture.Suite.Run:scope+",
                "native-output",
                "NativeHookFixture.Suite.Nested:pre",
                "NativeHookFixture.Suite.Nested:scope+",
                "NativeHookFixture.Suite.Nested:scope-",
                "NativeHookFixture.Suite.Nested:post",
            ];
            expected.push(if fail {
                "NativeHookFixture.Suite.Run:scope-failed"
            } else {
                "NativeHookFixture.Suite.Run:scope-"
            });
            if !fail {
                expected.push("NativeHookFixture.Suite.Run:post");
            }
            assert_eq!(log, expected);
            let outcome =
                Outcome { result, error: outcome.err().map(|e| e.diagnostic().to_vec()), log, property };
            fs::write(root.join(format!("compiled-{compiled}-fail-{fail}.txt")), format!("{outcome:#?}\n"))
                .unwrap();
            if compiled {
                assert_eq!(outcome, reference[usize::from(fail)]);
            } else {
                reference.push(outcome);
            }
        }
        FAIL.set(false);
        REENTER.set(false);
        LOG.with(|log| log.borrow_mut().clear());
        // ProcessEvent rejects indexed natives before inspecting a parameter buffer.
        let outputs = OUTPUTS.get();
        unsafe {
            a.execute_event(receiver, logger, ptr::null_mut(), ptr::null_mut()).unwrap();
        }
        assert_eq!(OUTPUTS.get(), outputs);
        assert!(LOG.with(|log| log.borrow().is_empty()));
        drop(after);
        drop(scopes);
        drop(before);
        TARGET.set(ptr::null_mut());
        RECEIVER.set(ptr::null_mut());
        SIG.set(None);
        owner.shutdown().unwrap();
    }
}
