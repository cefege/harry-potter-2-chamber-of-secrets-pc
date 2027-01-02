//! Retail VM-first differential witnesses for HGame.DestroyTrigger.
#[path = "support/fixture_assets.rs"]
mod fixture_assets;

use hp2_abi::{
    FVector,
    engine::generated::{
        AActor, ALevelInfo, FName, FRotator, TArrayRaw, UClass, UFunction, ULevel, UModel, UObject,
    },
};
use hp2_core::array_storage::{self, Hp2ArraySlots};
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_engine::compiled_script::generated_registry::SCRIPT_BINDINGS;
use hp2_engine::{EngineOwner, level_spawn_actor_owner};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    ptr,
};

const fn digest(value: &[u8; 64]) -> [u8; 32] {
    const fn nibble(c: u8) -> u8 {
        if c <= b'9' { c - b'0' } else { c - b'a' + 10 }
    }
    let mut result = [0; 32];
    let mut i = 0;
    while i < 32 {
        result[i] = (nibble(value[2 * i]) << 4) | nibble(value[2 * i + 1]);
        i += 1;
    }
    result
}
const PACKAGE: [u8; 32] = digest(b"cd0c8b849c8fab45290849f8ac14469536d468785f45aac74dd0241fba871ce3");
fn signature(identity: &str) -> &'static hp2_core::script_binding::ScriptSignature {
    &SCRIPT_BINDINGS
        .iter()
        .find(|binding| binding.identity == identity)
        .expect("generated frozen gameplay binding")
        .signature
}

/// Recorded messages: (recipient object, text units, kind, beep).
type MessageLog = Vec<(usize, Vec<u32>, i32, u32)>;

thread_local! {
    static VISITS: RefCell<Vec<(i32, i32, bool)>> = const { RefCell::new(Vec::new()) };
    static LOGS: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
    static MESSAGES: RefCell<MessageLog> = const { RefCell::new(Vec::new()) };
    static ACTORS: RefCell<[usize; 5]> = const { RefCell::new([0; 5]) };
    static ORDER: RefCell<Vec<(u8, usize)>> = const { RefCell::new(Vec::new()) };
    static MESSAGE_MODE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static TEST_FUNCTION: std::cell::Cell<*mut UFunction> = const { std::cell::Cell::new(ptr::null_mut()) };
    static BODY_COUNTS: std::cell::Cell<[u32; 2]> = const { std::cell::Cell::new([0; 2]) };
    static RETAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn output(_: CoreAccess<'_>, _: i32, text: &[u32]) -> RuntimeResult<()> {
    LOGS.with(|logs| logs.borrow_mut().push(text.to_vec()));
    Ok(())
}
fn observe(_: CoreAccess<'_>, event: hp2_engine::ActorAllActorsEvent) -> RuntimeResult<()> {
    VISITS.with(|visits| visits.borrow_mut().push((event.tag, event.slot, event.exhausted)));
    if let Some(actor) = event.yielded {
        ACTORS.with(|actors| {
            if let Some(index) = actors.borrow().iter().position(|item| *item == actor.as_ptr() as usize) {
                ORDER.with(|order| order.borrow_mut().push((b'v', index)));
                if index == 1 && RETAG.replace(false) {
                    let second = actors.borrow()[2] as *mut AActor;
                    unsafe {
                        (*second).tag = 0i32.to_ne_bytes();
                    }
                }
            }
        });
    }
    Ok(())
}
fn lifecycle(
    _: CoreAccess<'_>,
    actor: std::ptr::NonNull<AActor>,
    event: hp2_engine::ActorLifecycleEvent,
) -> RuntimeResult<()> {
    if event == hp2_engine::ActorLifecycleEvent::Destroying {
        ACTORS.with(|actors| {
            if let Some(index) = actors.borrow().iter().position(|item| *item == actor.as_ptr() as usize) {
                ORDER.with(|order| order.borrow_mut().push((b'd', index)));
            }
        });
    }
    Ok(())
}
fn call_observer(_: CoreAccess<'_>, event: hp2_core::core_access::VmObservation) -> RuntimeResult<()> {
    use hp2_core::core_access::{CompiledCallPhase, VmObservation};
    let kind = match event {
        VmObservation::FunctionEnter { function, .. } if function == TEST_FUNCTION.get() => Some(0),
        VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, function, .. }
            if function == TEST_FUNCTION.get() =>
        {
            Some(1)
        }
        _ => None,
    };
    if let Some(kind) = kind {
        let mut counts = BODY_COUNTS.get();
        counts[kind] += 1;
        BODY_COUNTS.set(counts);
    }
    Ok(())
}
fn wide(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).chain([0]).collect()
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    use hp2_core::sha256::{self, Sha256Context};
    let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
    let mut output = [0; 32];
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(
            context.as_mut_ptr(),
            bytes.as_ptr(),
            bytes.len().try_into().expect("retail package fits hash API"),
        );
        sha256::final_digest(output.as_mut_ptr(), context.as_mut_ptr());
    }
    output
}
fn stage(data: &Path, root: &Path) {
    for (file, expected) in [
        ("Core.u", digest(b"c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b")),
        ("Engine.u", digest(b"e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c")),
        ("HGame.u", PACKAGE),
    ] {
        assert_eq!(
            hash(&fs::read(data.join("System").join(file)).expect("read frozen package")),
            expected,
            "retail input identity {file}"
        );
    }
    fs::create_dir_all(root.join("System")).expect("create isolated System");
    for entry in fs::read_dir(data.join("System")).expect("read prepared retail System") {
        let entry = entry.expect("read retail entry");
        if !entry.file_type().expect("retail file type").is_file() {
            continue;
        }
        let destination = root.join("System").join(entry.file_name());
        if !entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
            fs::copy(entry.path(), destination).expect("copy isolated configuration");
        } else {
            crate::fixture_assets::stage(
                fs::canonicalize(entry.path()).expect("resolve retail asset"),
                destination,
            )
            .expect("link immutable retail asset");
        }
    }
    for dir in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(dir);
        if source.is_dir() {
            crate::fixture_assets::stage(
                fs::canonicalize(source).expect("resolve retail directory"),
                root.join(dir),
            )
            .expect("link immutable directory");
        }
    }
}
unsafe fn construct(access: CoreAccess<'_>, name: &str, outer: *mut UObject) -> *mut UObject {
    unsafe {
        access
            .construct_object(access.native_class(name).expect("native class"), outer, 0, 0, ptr::null_mut())
            .expect("construct canonical object")
    }
}
unsafe fn load_class(access: CoreAccess<'_>, name: &str) -> *mut UClass {
    let actor = access.native_class("Engine.Actor").expect("Actor class");
    let class = unsafe {
        access.static_load_class(actor, ptr::null_mut(), &wide(name), 2).expect("load retail class")
    };
    assert!(!class.is_null(), "missing retail class {name}");
    class
}
struct World {
    owner: EngineOwner,
    level: *mut ULevel,
    trigger_class: *mut UClass,
    target_class: *mut UClass,
}
impl World {
    fn new(case: &str, compiled: bool) -> Self {
        let data =
            PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit prepared retail root"));
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifact directory"))
            .join(format!("destroy-trigger-{case}-{compiled}-{}", std::process::id()));
        assert!(!root.exists(), "fresh fixture root required");
        stage(&data, &root);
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
            EngineOwner::new(options)
        } else {
            unsafe { EngineOwner::new_for_script_reference(options) }
        }
        .expect("start frozen-profile Engine owner");
        let access = owner.access();
        access.set_process_mode(CoreProcessMode {
            is_client: true,
            is_server: true,
            is_editor: false,
            is_scriptable: true,
            lazy_load: false,
        });
        unsafe {
            for package in ["Engine.u", "HGame.u"] {
                access
                    .load_package(&root.join("System").join(package), 1)
                    .expect("load frozen retail package");
            }
            let trigger_class = load_class(access, "HGame.DestroyTrigger");
            let target_class = load_class(access, "Engine.AnimChannel");
            let engine = construct(access, "Engine.GameEngine", access.transient_package())
                .cast::<hp2_abi::engine::generated::UGameEngine>();
            hp2_engine::engine_owner::init(access, std::ptr::NonNull::new(engine.cast()).unwrap())
                .expect("initialize genuine engine primitives");
            let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
            (*level).base.engine = engine.cast();
            (*engine).g_level = level.cast();
            let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
            let model = construct(access, "Engine.Model", level.cast()).cast::<UModel>();
            (*level).model = model.cast();
            (*model).root_outside = 1;
            (*info.cast::<AActor>()).level = info.cast();
            (*info.cast::<AActor>()).x_level = level.cast();
            let array = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
            let slots = Hp2ArraySlots {
                data: ptr::addr_of_mut!((*array).data),
                num: ptr::addr_of_mut!((*array).num),
                max: ptr::addr_of_mut!((*array).max),
            };
            array_storage::add_zeroed(
                slots,
                1,
                std::mem::size_of::<*mut AActor>() as i32,
                ptr::null(),
                array_storage::system_allocator(),
            )
            .expect("allocate level slots");
            (*array).data.cast::<*mut AActor>().write(info.cast());
            hp2_engine::level_owner::set_actor_collision(access, level, true)
                .expect("initialize genuine level collision hash");
            owner.publish_actor_all_actors_observer(observe).expect("install genuine iterator observer");
            Self { owner, level, trigger_class, target_class }
        }
    }
    unsafe fn spawn(&self, class: *mut UClass, x: f32) -> *mut AActor {
        let actor = unsafe {
            level_spawn_actor_owner::spawn_actor(
                self.owner.access(),
                self.level,
                class,
                FName { index: 0 },
                ptr::null_mut(),
                ptr::null_mut(),
                FVector { x, y: 0.0, z: 0.0 },
                FRotator { pitch: 0, yaw: 0, roll: 0 },
                ptr::null_mut(),
                true,
                false,
            )
            .expect("canonical spawn")
        };
        assert!(!actor.is_null(), "retail actor must spawn");
        actor
    }
    unsafe fn function(&self, name: &str) -> *mut UFunction {
        let access = self.owner.access();
        let name = access.intern_str(name, FindName::Find).expect("function name");
        let function = unsafe {
            access.find_field(
                self.trigger_class.cast(),
                name,
                access.native_class("Core.Function").expect("Function class"),
            )
        }
        .cast::<UFunction>();
        assert!(!function.is_null(), "retail declared function");
        function
    }
}

unsafe fn message_observer(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    parameters: *const u8,
    size: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    assert_eq!(size, 24, "retail ClientMessage parameter prefix");
    let string = unsafe { parameters.cast::<TArrayRaw>().read_unaligned() };
    let units = if string.num == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(string.data.cast::<u32>(), string.num as usize) }.to_vec()
    };
    let kind = unsafe { parameters.add(16).cast::<i32>().read_unaligned() };
    let beep = unsafe { parameters.add(20).cast::<u32>().read_unaligned() };
    MESSAGES.with(|messages| messages.borrow_mut().push((object as usize, units, kind, beep)));
    let trigger = ACTORS.with(|actors| actors.borrow()[0] as *mut AActor);
    assert!(!trigger.is_null() && !unsafe { (*trigger).b_delete_me() }, "message precedes self-destruction");
    ORDER.with(|order| order.borrow_mut().push((b'm', 0)));
    match MESSAGE_MODE.get() {
        1 => {
            let mut replacement = wide("replacement after call entry");
            let source = TArrayRaw {
                data: replacement.as_mut_ptr().cast(),
                num: replacement.len() as i32,
                max: replacement.len() as i32,
            };
            unsafe {
                access.copy_owned_fstring(trigger.cast::<u8>().add(892).cast(), &source)?;
            }
            let after = unsafe { parameters.cast::<TArrayRaw>().read_unaligned() };
            let units = unsafe { std::slice::from_raw_parts(after.data.cast::<u32>(), after.num as usize) };
            assert_eq!(
                units,
                wide("retail message"),
                "reentrant field reassignment must not alias the call argument"
            );
        }
        2 => return Err(hp2_core::core_access::RuntimeError::new("injected ClientMessage observer error")),
        _ => {}
    }
    Ok(hp2_core::ScriptPreCallDecision::Continue)
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    deleted: [bool; 5],
    visits: Vec<(i32, i32, bool)>,
    messages: Vec<(bool, Vec<u32>, i32, u32)>,
    order: Vec<(u8, usize)>,
    diagnostics: Vec<String>,
    failed: bool,
}

#[derive(Clone, Copy)]
enum Case {
    Disabled,
    Enabled,
    Retag,
    Irrelevant,
    Relevant,
    Empty,
    Message,
    MessageReentry,
    MessageError,
    NullOther,
    NullInstigator,
}

unsafe fn scenario(name: &str, compiled: bool, case: Case) -> Outcome {
    use hp2_core::script_call::{CallStorage, NativeCall};
    let world = World::new(name, compiled);
    let access = world.owner.access();
    let trigger = unsafe { world.spawn(world.trigger_class, 100.0) };
    let first = unsafe { world.spawn(world.target_class, 200.0) };
    let second = unsafe { world.spawn(world.target_class, 300.0) };
    let last = unsafe { world.spawn(world.target_class, 400.0) };
    let other = unsafe { world.spawn(world.target_class, 500.0) };
    ACTORS.with(|actors| {
        *actors.borrow_mut() =
            [trigger as usize, first as usize, second as usize, last as usize, other as usize]
    });
    world.owner.publish_actor_lifecycle_observer(lifecycle).expect("observe canonical destruction");
    let tag0 = access.intern_str("SliceTargetZero", FindName::Add).expect("first tag");
    let tag7 = access.intern_str("SliceTargetSeven", FindName::Add).expect("last tag");
    unsafe {
        (*first).tag = tag0.to_ne_bytes();
        (*second).tag = tag0.to_ne_bytes();
        (*last).tag = tag7.to_ne_bytes();
        trigger.cast::<u8>().add(960).cast::<i32>().write_unaligned(tag0);
        trigger.cast::<u8>().add(988).cast::<i32>().write_unaligned(tag7);
        if matches!(case, Case::Enabled | Case::Retag) {
            trigger.cast::<u8>().add(992).cast::<u32>().write_unaligned(1);
        }
        if matches!(case, Case::Relevant) {
            trigger.cast::<u8>().add(888).write(3);
        }
    }
    let mut recipient = ptr::null_mut();
    let mut hook = None;
    if matches!(case, Case::Message | Case::MessageReentry | Case::MessageError) {
        let class = unsafe { load_class(access, "Engine.PlayerPawn") };
        recipient = unsafe { world.spawn(class, 600.0) };
        unsafe {
            (*other).instigator = recipient.cast();
        }
        let function = unsafe {
            access
                .find_object_function_by_name(
                    recipient.cast(),
                    access.intern_str("ClientMessage", FindName::Find).unwrap(),
                    false,
                )
                .unwrap()
        };
        assert!(!function.is_null(), "retail ClientMessage override exists");
        hook = Some(unsafe {
            access
                .install_script_pre_observer("destroy-trigger-message", &[function], message_observer)
                .expect("observe genuine message call")
        });
    }
    if matches!(
        case,
        Case::Message | Case::MessageReentry | Case::MessageError | Case::NullOther | Case::NullInstigator
    ) {
        let mut units = wide("retail message");
        let source =
            TArrayRaw { data: units.as_mut_ptr().cast(), num: units.len() as i32, max: units.len() as i32 };
        unsafe {
            access
                .copy_owned_fstring(trigger.cast::<u8>().add(892).cast(), &source)
                .expect("set canonical Message");
        }
    }
    // Actor ProcessEvent admits gameplay only after the level's BeginPlay gate.
    // Construct every actor first so fixture spawn does not need a GameInfo owner.
    unsafe {
        let slots = ptr::addr_of!((*world.level).base.actors).cast::<TArrayRaw>();
        let info = (*slots).data.cast::<*mut ALevelInfo>().read_unaligned();
        (*info).set_b_begun_play(true);
    }
    // Select the inherited state explicitly; class defaults remain unchanged.
    let initial_state = unsafe {
        access.find_field(
            world.trigger_class.cast(),
            access.intern_str("InitialState", FindName::Find).unwrap(),
            access.native_class("Core.NameProperty").unwrap(),
        )
    }
    .cast::<hp2_abi::engine::generated::UProperty>();
    assert!(!initial_state.is_null(), "canonical InitialState property");
    let normal = access.intern_str("NormalTrigger", FindName::Find).unwrap();
    unsafe {
        trigger.cast::<u8>().add((*initial_state).offset as usize).cast::<i32>().write_unaligned(normal);
    }
    unsafe {
        access.initialize_execution(trigger.cast()).expect("initialize canonical actor execution");
    }
    assert!(
        unsafe { access.execute_named_event(trigger.cast(), "SetInitialState") }
            .expect("initialize the inherited state")
    );
    VISITS.with(|v| v.borrow_mut().clear());
    LOGS.with(|v| v.borrow_mut().clear());
    MESSAGES.with(|v| v.borrow_mut().clear());
    ORDER.with(|v| v.borrow_mut().clear());
    MESSAGE_MODE.set(match case {
        Case::MessageReentry => 1,
        Case::MessageError => 2,
        _ => 0,
    });
    RETAG.set(matches!(case, Case::Retag));
    let function = unsafe {
        world.function(match case {
            Case::Disabled | Case::Enabled | Case::Retag => "Trigger",
            Case::Irrelevant | Case::Relevant => "Touch",
            _ => "PassThru",
        })
    };
    if matches!(case, Case::Disabled | Case::Enabled | Case::Retag) {
        let name = access.intern_str("Trigger", FindName::Find).expect("Trigger name");
        let virtual_target = unsafe {
            access
                .find_object_function_by_name(trigger.cast(), name, false)
                .expect("state-first Trigger lookup")
        };
        assert!(!virtual_target.is_null());
        assert_ne!(
            virtual_target, function,
            "NormalTrigger's state-local Trigger shadows the exact DestroyTrigger declaration"
        );
    }
    TEST_FUNCTION.set(function);
    BODY_COUNTS.set([0; 2]);
    access.set_vm_observer(Some(call_observer));
    let argument = if matches!(case, Case::NullOther) { ptr::null_mut() } else { other.cast::<UObject>() };
    let result =
        if matches!(case, Case::Disabled | Case::Enabled | Case::Retag | Case::Irrelevant | Case::Relevant) {
            let mut parameters = [argument, ptr::null_mut()];
            unsafe {
                access.execute_event(
                    trigger.cast(),
                    function,
                    parameters.as_mut_ptr().cast(),
                    ptr::null_mut(),
                )
            }
        } else {
            let mut parameter = argument;
            let mut call = unsafe {
                NativeCall::new(
                    signature("HGame.DestroyTrigger.PassThru"),
                    CallStorage { address: (&raw mut parameter).cast(), len: 8 },
                    None,
                    &[true],
                    &[],
                )
                .expect("validated PassThru caller")
            };
            unsafe { access.execute_script_function(trigger.cast(), function, &mut call) }
        };
    let failed = result.is_err();
    assert_eq!(
        failed,
        matches!(case, Case::MessageError),
        "only the deliberately injected observer error should fail"
    );
    if let Err(error) = &result {
        assert!(
            error.to_string().contains("injected ClientMessage observer error"),
            "unexpected partial-effect failure: {error}"
        );
    }
    assert_eq!(
        BODY_COUNTS.get(),
        if compiled { [0, 1] } else { [1, 0] },
        "body must run once without fallback"
    );
    access.set_vm_observer(None);
    let deleted = unsafe {
        [
            (*trigger).b_delete_me(),
            (*first).b_delete_me(),
            (*second).b_delete_me(),
            (*last).b_delete_me(),
            (*other).b_delete_me(),
        ]
    };
    let visits = VISITS.with(|v| v.borrow().clone());
    let order = ORDER.with(|v| v.borrow().clone());
    let messages = MESSAGES.with(|v| {
        v.borrow()
            .iter()
            .map(|(object, text, kind, beep)| (*object == recipient as usize, text.clone(), *kind, *beep))
            .collect()
    });
    let diagnostics = LOGS.with(|v| {
        v.borrow()
            .iter()
            .filter_map(|text| {
                let string: String = text.iter().filter_map(|unit| char::from_u32(*unit)).collect();
                string.find("Accessed None:").map(|position| {
                    let prefix = &string[..position];
                    let colon = prefix.rfind(':').expect("script diagnostic code offset");
                    format!("{} {}", prefix[colon + 1..].trim_end_matches(") ").trim(), &string[position..])
                })
            })
            .collect()
    });
    drop(hook);
    world.owner.shutdown().expect("destroy retail fixture world");
    Outcome { deleted, visits, messages, diagnostics, order, failed }
}

#[test]
fn retail_destroy_trigger_vm_first_matches_compiled() {
    for (name, case) in [
        ("retag", Case::Retag),
        ("disabled", Case::Disabled),
        ("enabled", Case::Enabled),
        ("irrelevant", Case::Irrelevant),
        ("relevant", Case::Relevant),
        ("message-reentry", Case::MessageReentry),
        ("message-error", Case::MessageError),
        ("empty", Case::Empty),
        ("message", Case::Message),
        ("null-other", Case::NullOther),
        ("null-instigator", Case::NullInstigator),
    ] {
        let reference = unsafe { scenario(name, false, case) };
        let native = unsafe { scenario(name, true, case) };
        assert_eq!(native, reference, "retail VM versus compiled {name}");
        match case {
            Case::Disabled | Case::Irrelevant => assert_eq!(reference.deleted, [false; 5], "{name}"),
            Case::Enabled => assert_eq!(reference.deleted, [false, true, true, true, false], "{name}"),
            Case::Retag => assert_eq!(reference.deleted, [false, true, false, true, false], "{name}"),
            Case::MessageError => assert_eq!(reference.deleted, [false, true, true, true, false], "{name}"),
            _ => assert_eq!(reference.deleted, [true, true, true, true, false], "{name}"),
        }
        if matches!(
            case,
            Case::Enabled
                | Case::Relevant
                | Case::Empty
                | Case::Message
                | Case::MessageReentry
                | Case::MessageError
        ) {
            assert_eq!(
                reference.visits.iter().filter(|event| !event.2).count(),
                3,
                "live iteration must visit both first-tag actors and the slot-seven actor"
            );
            assert_eq!(
                &reference.order[..6],
                &[(b'v', 1), (b'd', 1), (b'v', 2), (b'd', 2), (b'v', 3), (b'd', 3)],
                "live traversal and destruction are interleaved"
            );
        }
        if matches!(case, Case::Retag) {
            assert_eq!(
                reference.order,
                [(b'v', 1), (b'd', 1), (b'v', 3), (b'd', 3)],
                "live scan observes reentrant retagging"
            );
        }
        if matches!(case, Case::Message | Case::MessageReentry) {
            assert!(
                reference.order.ends_with(&[(b'm', 0), (b'd', 0)]),
                "message must precede self-destruction"
            );
        }
        if matches!(case, Case::MessageError) {
            assert_eq!(
                reference.order.last(),
                Some(&(b'm', 0)),
                "failed message must not proceed to self-destruction"
            );
        }
        if matches!(case, Case::Message | Case::MessageReentry | Case::MessageError) {
            assert_eq!(
                reference.messages,
                vec![(true, wide("retail message"), 0, 0)],
                "real recipient receives the original message and omitted defaults"
            );
        } else {
            assert!(reference.messages.is_empty(), "{name} must not deliver a message");
        }
        if matches!(case, Case::NullOther) {
            assert_eq!(reference.diagnostics, ["006E Accessed None: Other", "0076 Accessed None: Unknown"]);
        }
        if matches!(case, Case::NullInstigator) {
            assert_eq!(reference.diagnostics, ["0076 Accessed None: Instigator"]);
        }
    }
}
