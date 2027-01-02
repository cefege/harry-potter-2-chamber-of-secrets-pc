//! Frozen Engine.LocalMessage VM-reference versus production-catalog differential.
use hp2_abi::engine::generated::{TArrayRaw, UClass, UFunction, UObject};
use hp2_core::{
    core_access::{
        CompiledCallPhase, CoreAccess, CoreOptions, CoreProcessMode, RuntimeError, RuntimeResult,
        VmObservation,
    },
    name_owner::FindName,
    sha256::{self, Sha256Context},
};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::PathBuf,
    ptr,
};

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static CALLBACKS: Cell<[*mut UFunction; 4]> = const { Cell::new([ptr::null_mut(); 4]) };
    static COUNTS: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
    static EVENTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static LOGS: RefCell<Vec<(i32, Vec<u32>)>> = const { RefCell::new(Vec::new()) };
    static FAIL: Cell<usize> = const { Cell::new(usize::MAX) };
    static MUTATE: Cell<bool> = const { Cell::new(false) };
    static DEFAULT: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
}
fn output(_: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
    LOGS.with(|logs| logs.borrow_mut().push((category, text.to_vec())));
    Ok(())
}
fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (function, backend) = match event {
        VmObservation::FunctionEnter { function, .. } => (function, 0),
        VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, function, .. } => {
            (function, 1)
        }
        _ => return Ok(()),
    };
    if function == TARGET.get() {
        let mut counts = COUNTS.get();
        counts[backend] += 1;
        COUNTS.set(counts);
    }
    if let Some(index) =
        CALLBACKS.get().iter().position(|candidate| *candidate == function && !function.is_null())
    {
        EVENTS.with(|events| events.borrow_mut().push(index));
        if index == 0 && MUTATE.get() {
            // A callback can change the class defaults observed by the remaining statements.
            unsafe {
                DEFAULT.get().cast::<u8>().add(888).cast::<u32>().write_unaligned(8 | 32);
            }
        }
        if FAIL.get() == index {
            return Err(RuntimeError::new("LocalMessage callback failure"));
        }
    }
    Ok(())
}
fn wide(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).chain([0]).collect()
}
fn stage(label: &str, compiled: bool) -> PathBuf {
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"))
        .join(format!("local-message-{label}-{compiled}-{}", std::process::id()));
    assert!(!root.exists(), "fixture requires a fresh private root");
    fs::create_dir_all(root.join("System")).unwrap();
    for entry in fs::read_dir(source.join("System")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            let destination = root.join("System").join(entry.file_name());
            if entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
                crate::fixture_assets::stage(fs::canonicalize(entry.path()).unwrap(), destination).unwrap();
            } else {
                fs::copy(entry.path(), destination).unwrap();
            }
        }
    }
    for directory in ["Maps", "Textures", "Sounds", "Music"] {
        let assets = source.join(directory);
        if assets.is_dir() {
            crate::fixture_assets::stage(fs::canonicalize(assets).unwrap(), root.join(directory)).unwrap();
        }
    }
    for (file, expected) in [
        ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
    ] {
        let bytes = fs::read(root.join("System").join(file)).unwrap();
        let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
        let mut digest = [0u8; 32];
        unsafe {
            sha256::init(context.as_mut_ptr());
            sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len() as u32);
            sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
        }
        assert_eq!(digest.iter().map(|b| format!("{b:02x}")).collect::<String>(), expected, "frozen {file}");
    }
    root
}
#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    function: &'static str,
    flags: u32,
    player: bool,
    hud: bool,
    client: bool,
    console: bool,
    beep: bool,
    mutate: bool,
    fail: usize,
}
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    result: Vec<u8>,
    events: Vec<usize>,
    logs: Vec<(i32, Vec<u32>)>,
    failed: bool,
    flags: u32,
    console_fields: [u32; 5],
}
unsafe fn write_object(object: *mut UObject, offset: usize, value: *mut UObject) {
    unsafe {
        object.cast::<u8>().add(offset).cast::<*mut UObject>().write_unaligned(value);
    }
}
unsafe fn run(case: Case, compiled: bool) -> Outcome {
    let root = stage(case.name, compiled);
    let options = CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    };
    let owner = if compiled {
        crate::EngineOwner::new(options)
    } else {
        unsafe { crate::EngineOwner::new_for_script_reference(options) }
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    let load = |name: &str| unsafe {
        access
            .static_load_class(access.native_class("Object").unwrap(), ptr::null_mut(), &wide(name), 1)
            .unwrap()
    };
    let class = load("Engine.LocalMessage");
    assert!(!class.is_null());
    // Use indexed actors owned by a real begun-play fixture level; Actor event
    // admission must not be bypassed or simulated with a class default.
    let world = unsafe {
        access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap()
    };
    let level = unsafe {
        access
            .construct_object(access.native_class("Engine.LevelInfo").unwrap(), world, 0, 0, ptr::null_mut())
            .unwrap()
    }
    .cast::<hp2_abi::engine::generated::ALevelInfo>();
    unsafe {
        (*level).set_b_begun_play(true);
    }
    let actor_class = access.native_class("Engine.Actor").unwrap();
    let make = |class: *mut UClass| unsafe {
        let object = access.construct_object(class, world, 0, 0, ptr::null_mut()).unwrap();
        if hp2_core::object_model::is_child_of(class.cast(), actor_class.cast()) {
            let actor = object.cast::<hp2_abi::engine::generated::AActor>();
            (*actor).level = level.cast();
            (*actor).x_level = world.cast();
        }
        object
    };
    let receiver = make(class);
    let player = make(load("Engine.PlayerPawn"));
    let hud = make(load("HGame.baseHUD"));
    let client = make(load("Engine.Player"));
    let console = make(load("Engine.Console"));
    let default = unsafe { access.default_object(class).unwrap() };
    unsafe {
        default.cast::<u8>().add(888).cast::<u32>().write_unaligned(case.flags);
        default.cast::<u8>().add(908).cast::<u32>().write_unaligned(0x1276abfe);
        default.cast::<u8>().add(916).cast::<u32>().write_unaligned(0x80000000);
        write_object(player, 2000, if case.hud { hud } else { ptr::null_mut() });
        write_object(player, 1912, if case.client { client } else { ptr::null_mut() });
        write_object(client, 96, if case.console { console } else { ptr::null_mut() });
        player.cast::<u8>().add(2164).cast::<u32>().write_unaligned(if case.beep { 16 } else { 0 });
    }
    let find = |object: *mut UObject, name: &str| unsafe {
        access
            .find_object_function_by_name(object, access.intern_str(name, FindName::Find).unwrap(), false)
            .unwrap()
    };
    let function = find(receiver, case.function);
    assert!(!function.is_null());
    TARGET.set(function);
    CALLBACKS.set([
        find(hud, "LocalizedMessage"),
        find(player, "PlayBeepSound"),
        find(receiver, "GetString"),
        find(console, "AddString"),
    ]);
    COUNTS.set([0, 0]);
    EVENTS.with(|v| v.borrow_mut().clear());
    LOGS.with(|v| v.borrow_mut().clear());
    FAIL.set(case.fail);
    MUTATE.set(case.mutate);
    DEFAULT.set(default);
    let mut args = [0u64; 8];
    let p = args.as_mut_ptr().cast::<u8>();
    unsafe {
        match case.function {
            "ClientReceive" => {
                p.cast::<*mut UObject>().write_unaligned(if case.player { player } else { ptr::null_mut() });
                p.add(8).cast::<i32>().write_unaligned(-41);
            }
            "AssembleString" => {
                p.add(8).cast::<i32>().write_unaligned(-41);
                access.assign_fstring(p.add(20).cast(), &wide("input Ω")).unwrap();
                access.assign_fstring(p.add(36).cast(), &wide("previous result")).unwrap();
            }
            "GetString" => {
                p.cast::<i32>().write_unaligned(-41);
                access.assign_fstring(p.add(28).cast(), &wide("previous result")).unwrap();
            }
            "GetOffset" => {
                p.cast::<i32>().write_unaligned(-41);
                p.add(4).cast::<u32>().write_unaligned(0x7fc12345);
                p.add(8).cast::<u32>().write_unaligned(0xbf800000);
            }
            _ => p.cast::<i32>().write_unaligned(-41),
        }
    }
    access.set_vm_observer(Some(observe));
    let failed = unsafe { access.execute_event(receiver, function, p.cast(), ptr::null_mut()) }.is_err();
    access.set_vm_observer(None);
    assert_eq!(COUNTS.get(), if compiled { [0, 1] } else { [1, 0] }, "actual body backend: {}", case.name);
    let result = match case.function {
        "GetColor" => unsafe { std::slice::from_raw_parts(p.add(20), 4) }.to_vec(),
        "GetOffset" => unsafe { std::slice::from_raw_parts(p.add(12), 4) }.to_vec(),
        "GetString" | "AssembleString" => {
            let offset = if case.function == "GetString" { 28 } else { 36 };
            let value = unsafe { p.add(offset).cast::<TArrayRaw>().read_unaligned() };
            let mut out = value.num.to_ne_bytes().to_vec();
            if value.num > 0 {
                out.extend_from_slice(unsafe {
                    std::slice::from_raw_parts(value.data.cast::<u8>(), value.num as usize * 4)
                });
            }
            unsafe {
                access.destroy_owned_fstring(p.add(offset).cast()).unwrap();
            }
            if case.function == "AssembleString" {
                unsafe {
                    access.destroy_owned_fstring(p.add(20).cast()).unwrap();
                }
            }
            out
        }
        _ => Vec::new(),
    };
    let console_fields = [376usize, 380, 384, 388, 392]
        .map(|offset| unsafe { console.cast::<u8>().add(offset).cast::<u32>().read_unaligned() });
    let outcome = Outcome {
        result,
        events: EVENTS.with(|v| v.borrow().clone()),
        logs: LOGS.with(|v| v.borrow().clone()),
        failed,
        flags: unsafe { default.cast::<u8>().add(888).cast::<u32>().read_unaligned() },
        console_fields,
    };
    TARGET.set(ptr::null_mut());
    CALLBACKS.set([ptr::null_mut(); 4]);
    DEFAULT.set(ptr::null_mut());
    FAIL.set(usize::MAX);
    owner.shutdown().unwrap();
    fs::remove_dir_all(root).unwrap();
    outcome
}
#[test]
#[ignore = "requires frozen retail Core.u and Engine.u and private artifacts"]
fn retail_local_message_matches_reference() {
    let base = Case {
        name: "base",
        function: "ClientReceive",
        flags: 0,
        player: true,
        hud: false,
        client: false,
        console: false,
        beep: false,
        mutate: false,
        fail: usize::MAX,
    };
    let cases = [
        Case { name: "string", function: "GetString", ..base },
        Case { name: "assemble", function: "AssembleString", ..base },
        Case { name: "color", function: "GetColor", ..base },
        Case { name: "offset", function: "GetOffset", ..base },
        Case { name: "null-player", player: false, flags: 40, ..base },
        Case { name: "no-hud", ..base },
        Case { name: "hud", hud: true, ..base },
        Case { name: "beep-disabled", flags: 32, ..base },
        Case { name: "beep-enabled", flags: 32, beep: true, ..base },
        Case { name: "no-client", flags: 8, ..base },
        Case { name: "no-console", flags: 8, client: true, ..base },
        Case { name: "console", flags: 8, client: true, console: true, ..base },
        Case { name: "all", flags: 40, hud: true, beep: true, client: true, console: true, ..base },
        Case {
            name: "reentrant-defaults",
            hud: true,
            beep: true,
            client: true,
            console: true,
            mutate: true,
            ..base
        },
        Case {
            name: "hud-error",
            hud: true,
            flags: 40,
            beep: true,
            client: true,
            console: true,
            fail: 0,
            ..base
        },
        Case { name: "beep-error", flags: 40, beep: true, client: true, console: true, fail: 1, ..base },
        Case { name: "get-string-error", flags: 8, client: true, console: true, fail: 2, ..base },
        Case { name: "add-string-error", flags: 8, client: true, console: true, fail: 3, ..base },
    ];
    for case in cases {
        let reference = unsafe { run(case, false) };
        let native = unsafe { run(case, true) };
        assert_eq!(native, reference, "VM versus compiled {}", case.name);
        if case.fail != usize::MAX {
            assert!(reference.failed, "callback failure {}", case.name);
        }
        if case.name == "all" || case.name == "reentrant-defaults" {
            assert_eq!(reference.events, [0, 1, 2, 3]);
        }
        if case.name == "color" {
            assert_eq!(reference.result, 0x1276abfeu32.to_ne_bytes());
        }
        if case.name == "offset" {
            assert_eq!(reference.result, 0x80000000u32.to_ne_bytes());
        }
    }
}
