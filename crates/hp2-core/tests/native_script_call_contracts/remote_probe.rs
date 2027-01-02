//! Canonical ClassOps remote routing and real probe masks, not event-gate mocks.
use super::*;
use hp2_abi::engine::generated::FStateFrame;
use hp2_core::core_class_specs::{NativeClassSpec, NativeRecordKind};
use hp2_core::object_owner::ClassOps;
use std::ffi::c_void;

const SINGULAR: u32 = hp2_core::vm_dispatch::FUNC_SINGULAR;
static WORK_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static PROBE_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
thread_local! {
    static ROUTING: Cell<Remote> = const { Cell::new(Remote::Continue) };
    static REENTER: Cell<bool> = const { Cell::new(false) };
    static SIGNATURE: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static NATIVE: Cell<usize> = const { Cell::new(0) };
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Remote {
    Continue,
    Consume,
    Error,
}
fn log(value: &'static str) {
    LOG.with(|log| log.borrow_mut().push(value));
}

unsafe fn remote(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *mut c_void,
) -> RuntimeResult<bool> {
    log("remote");
    assert!(!params.is_null());
    // SAFETY: both saved functions have one initialized IntProperty parameter.
    unsafe {
        params.cast::<i32>().write_unaligned(55);
    }
    if REENTER.replace(false) {
        log("remote-reentry+");
        let signature = SIGNATURE.get().unwrap();
        let mut value = 73_i32;
        // SAFETY: separate initialized storage lives through synchronous native callback reentry.
        let mut call = unsafe {
            NativeCall::new(
                &signature,
                CallStorage { address: (&raw mut value).cast(), len: 4 },
                None,
                &[true],
                &[],
            )?
        };
        unsafe {
            access.execute_script_function(object, function, &mut call)?;
        }
        assert_eq!(value, 42, "remote reentry precedes setting the outer singular guard");
        log("remote-reentry-");
    }
    match ROUTING.get() {
        Remote::Continue => Ok(false),
        Remote::Consume => Ok(true),
        Remote::Error => Err(RuntimeError::new("remote admission failure")),
    }
}
const BASE: ClassOps = NativeRecordKind::Object.operations();
static CLASSES: &[NativeClassSpec] = &[NativeClassSpec {
    short_name: "AdmissionReceiver",
    package: "Engine",
    super_name: Some("Object"),
    within: "Object",
    flags: 0,
    object_flags: 4 | 0x0008_0000 | 0x0000_4000 | 0x0400_0000,
    config: "System",
    guid: [0; 4],
    kind: NativeRecordKind::Object,
    layout: Some(std::alloc::Layout::new::<UObject>()),
    operations: Some(ClassOps { process_remote_function: remote, ..BASE }),
    properties: &[],
    defaults: &[],
}];
fn callback_owner(root: &Path) -> CoreOwner {
    // SAFETY: the native declaration retains the complete Object layout and base lifecycle.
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
fn save(root: &Path) -> [[u8; 32]; 2] {
    let owner = callback_owner(root);
    let access = owner.access();
    // SAFETY: metadata and script allocations remain owned until save and detachment.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("RemoteProbeFixture", FindName::Add).unwrap(),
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
        (*suite).properties_align = 4;
        let mut scripts = Scripts(Vec::new());
        let mut hashes = [[0; 32]; 2];
        for (i, name) in ["Work", "Spawned"].into_iter().enumerate() {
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
            let value = int_out_parameter(access, f, "Value", 0, ptr::null_mut());
            (*f.cast::<UStruct>()).children = value.cast();
            (*f.cast::<UStruct>()).properties_size = 4;
            (*f.cast::<UStruct>()).properties_align = 4;
            (*f).function_flags = 2 | SINGULAR;
            (*f).num_parms = 1;
            (*f).parms_size = 4;
            (*f).return_value_offset = u16::MAX;
            if i == 0 {
                (*suite).children = f.cast();
            } else {
                (*scripts.0[0].0.cast::<UField>()).next = f.cast();
            }
            let mut code = vec![generated::EX_Let as u8, generated::EX_LocalVariable as u8];
            code.extend((*value.cast::<UObject>()).index.to_le_bytes());
            code.push(generated::EX_IntConst as u8);
            code.extend(42_i32.to_le_bytes());
            code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
            hashes[i] = hash(&code);
            fs::write(root.join(format!("{name}-source-bytecode.bin")), &code).unwrap();
            scripts.0.push((f, code));
        }
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/RemoteProbeFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}
unsafe fn body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    call.set_int(CallValue::Argument(0), 0, 42)
}
unsafe fn pre(
    _: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    params: *const u8,
    len: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    assert_eq!(len, 4);
    assert_eq!(unsafe { params.cast::<i32>().read_unaligned() }, 55);
    assert_ne!(unsafe { (*object).object_flags & SINGULAR }, 0);
    log("pre");
    Ok(ScriptPreCallDecision::Continue)
}
unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    log(match phase {
        ScriptScopePhase::Enter => "scope+",
        ScriptScopePhase::Exit { .. } => "scope-",
    });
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
    log(match phase {
        CompiledCallPhase::FunctionEnter => "function+",
        CompiledCallPhase::FunctionExit => "function-",
        CompiledCallPhase::ScriptCallEnter => "script+",
        CompiledCallPhase::ScriptCallExit => "script-",
    });
    Ok(())
}
#[derive(Clone, Copy)]
struct Scenario {
    remote: Remote,
    disabled_probe: bool,
    singular: bool,
    framed: bool,
    reenter: bool,
}
impl Scenario {
    const fn new(remote: Remote, disabled_probe: bool, singular: bool) -> Self {
        Self { remote, disabled_probe, singular, framed: true, reenter: false }
    }
}
#[derive(Debug, PartialEq)]
struct Outcome {
    parameter: i32,
    destination: i32,
    singular: bool,
    error: Option<Vec<u32>>,
    log: Vec<&'static str>,
}

#[test]
fn remote_probe_and_singular_precedence_matches_vm_events_and_nested_calls() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("remote-probe-call-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    let engine = fs::read(retail.join("System/Engine.u")).unwrap();
    assert_eq!(
        hash(&engine),
        [
            0xe6, 0xe8, 0xf3, 0xc3, 0xe6, 0xe3, 0x46, 0xbd, 0x53, 0x00, 0x8e, 0x89, 0xf1, 0x70, 0x6d, 0x7a,
            0x47, 0x19, 0x31, 0x7a, 0x34, 0xdd, 0xfb, 0x90, 0xd7, 0x30, 0x40, 0xab, 0xcf, 0x5f, 0xc2, 0x9c
        ]
    );
    fs::write(root.join("System/Engine.u"), engine).unwrap();
    for (a, b) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(a), root.join("System").join(b)).unwrap();
    }
    let body_hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/RemoteProbeFixture.u")).unwrap());
    let scenarios = [
        Scenario::new(Remote::Continue, false, false),
        Scenario::new(Remote::Consume, false, false),
        Scenario::new(Remote::Error, false, false),
        Scenario::new(Remote::Continue, true, false),
        Scenario::new(Remote::Consume, true, false),
        Scenario::new(Remote::Error, true, false),
        Scenario::new(Remote::Continue, false, true),
        Scenario::new(Remote::Consume, false, true),
        Scenario::new(Remote::Error, false, true),
        Scenario::new(Remote::Continue, true, true),
        Scenario::new(Remote::Error, true, true),
        Scenario { framed: false, ..Scenario::new(Remote::Continue, true, false) },
        Scenario { reenter: true, ..Scenario::new(Remote::Continue, false, false) },
    ];
    let mut reference = Vec::new();
    for compiled in [false, true] {
        let owner = callback_owner(&root);
        let access = owner.access();
        let load = |identity: &str| unsafe {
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
        let work = load("RemoteProbeFixture.Suite.Work");
        let probe = load("RemoteProbeFixture.Suite.Spawned");
        let work_sig = signature(
            access,
            work,
            "RemoteProbeFixture.Suite.Work",
            ["RemoteProbeFixture.Suite.Work.Value"],
            &WORK_FIELDS,
        );
        let probe_sig = signature(
            access,
            probe,
            "RemoteProbeFixture.Suite.Spawned",
            ["RemoteProbeFixture.Suite.Spawned.Value"],
            &PROBE_FIELDS,
        );
        if compiled {
            let descriptors = [
                ScriptBindingDescriptor {
                    identity: "RemoteProbeFixture.Suite.Work",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[0],
                    signature: work_sig,
                    receiver_fields: &[],
                    body,
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "RemoteProbeFixture.Suite.Spawned",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[1],
                    signature: probe_sig,
                    receiver_fields: &[],
                    body,
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                },
            ];
            access.install_compiled_scripts(CATALOG.get_or_init(|| descriptors)).unwrap();
        }
        let class = access.native_class("Engine.AdmissionReceiver").unwrap();
        let guard =
            unsafe { access.install_script_pre_observer("remote-probe-pre", &[work, probe], pre).unwrap() };
        let scope_guard = unsafe {
            access.install_script_scope_observer("remote-probe-scope", &[work, probe], scope).unwrap()
        };
        access.set_vm_observer(Some(observe));
        let mut case = 0;
        for (is_probe, f, sig) in [(false, work, work_sig), (true, probe, probe_sig)] {
            for nested in [false, true] {
                for scenario in scenarios {
                    // Fresh receivers distinguish a missing frame from a zero probe mask.
                    let object = unsafe {
                        access
                            .construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut())
                            .unwrap()
                    };
                    if scenario.framed {
                        unsafe {
                            access.initialize_execution(object).unwrap();
                            (*(*object).state_frame.cast::<FStateFrame>()).probe_mask =
                                if scenario.disabled_probe { 0 } else { u64::MAX };
                        }
                    }
                    unsafe {
                        (*object).object_flags = ((*object).object_flags & !SINGULAR)
                            | if scenario.singular { SINGULAR } else { 0 };
                    }
                    SIGNATURE.set(Some(sig));
                    ROUTING.set(scenario.remote);
                    REENTER.set(scenario.reenter);
                    NATIVE.set(0);
                    LOG.with(|log| log.borrow_mut().clear());
                    let probe_disabled = is_probe && scenario.framed && scenario.disabled_probe;
                    assert_eq!(
                        unsafe {
                            access
                                .is_probing(object, i32::from_ne_bytes((*f.cast::<UObject>()).name))
                                .unwrap()
                        },
                        !probe_disabled
                    );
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
                                &sig,
                                CallStorage { address: (&raw mut parameter).cast(), len: 4 },
                                None,
                                &[true],
                                &outs,
                            )
                            .unwrap();
                            access.execute_script_function(object, f, &mut call)
                        } else {
                            access.execute_event(object, f, (&raw mut parameter).cast(), ptr::null_mut())
                        }
                    };
                    let remote_reached = nested || !probe_disabled;
                    let failed = remote_reached && scenario.remote == Remote::Error;
                    let executed = remote_reached
                        && scenario.remote == Remote::Continue
                        && !probe_disabled
                        && !scenario.singular;
                    assert_eq!(
                        result.is_err(),
                        failed,
                        "remote failure cannot be hidden by later nested probe/singular rejection"
                    );
                    if failed {
                        assert!(
                            result.as_ref().unwrap_err().to_string().contains("remote admission failure")
                        );
                    }
                    assert_eq!(
                        parameter,
                        if executed {
                            42
                        } else if remote_reached {
                            55
                        } else {
                            7
                        },
                        "body suppression retains only the earlier remote side effect"
                    );
                    assert_eq!(
                        destination,
                        if nested && !failed { parameter } else { 99 },
                        "out copyback is success-only even for remote-consumed calls"
                    );
                    assert_eq!(
                        unsafe { (*object).object_flags & SINGULAR != 0 },
                        scenario.singular,
                        "remote failure occurs before acquiring the singular flag"
                    );
                    let log = LOG.with(|log| log.borrow().clone());
                    assert_eq!(
                        log.iter().filter(|&&x| x == "remote").count(),
                        usize::from(remote_reached) + usize::from(scenario.reenter && remote_reached)
                    );
                    assert_eq!(
                        log.iter().filter(|&&x| x == "pre").count(),
                        usize::from(executed) + usize::from(scenario.reenter && remote_reached)
                    );
                    if compiled {
                        assert_eq!(
                            NATIVE.get(),
                            usize::from(executed) + usize::from(scenario.reenter && remote_reached)
                        );
                    }
                    if !nested && probe_disabled {
                        assert!(log.is_empty(), "event probe gating precedes remote routing and observers");
                    }
                    let outcome = Outcome {
                        parameter,
                        destination,
                        singular: scenario.singular,
                        error: result.err().map(|e| e.diagnostic().to_vec()),
                        log,
                    };
                    fs::write(
                        root.join(format!("compiled-{compiled}-case-{case}.txt")),
                        format!("{outcome:#?}\n"),
                    )
                    .unwrap();
                    if compiled {
                        assert_eq!(outcome, reference[case], "probe={is_probe} nested={nested} case={case}");
                    } else {
                        reference.push(outcome);
                    }
                    case += 1;
                }
            }
        }
        access.set_vm_observer(None);
        drop(scope_guard);
        drop(guard);
        SIGNATURE.set(None);
        REENTER.set(false);
        owner.shutdown().unwrap();
    }
    assert_eq!(reference.len(), 52);
}
