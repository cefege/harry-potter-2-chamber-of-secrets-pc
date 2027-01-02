//! Frozen state and replication source admission at production boundaries.
use std::{cell::Cell, fs, path::PathBuf, ptr};

use hp2_abi::engine::generated::{
    AActor, ALevelInfo, FStateFrame, TArrayRaw, UClass, UField, UFunction, ULevel, UObject, UProperty,
    UState, UStruct,
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
    name_owner::FindName,
    sha256::{self, Sha256Context},
};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0; 32];
    // SAFETY: the context and digest have the sizes expected by the Core hash owner.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().expect("package size"));
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn stage(label: &str) -> PathBuf {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
        .join(format!("{label}-profile-{}", std::process::id()));
    assert!(!root.exists(), "fixture root must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).expect("create private System");
    for entry in fs::read_dir(data.join("System")).expect("retail System") {
        let entry = entry.expect("retail entry");
        if entry.file_type().expect("retail file type").is_file() {
            fs::copy(entry.path(), root.join("System").join(entry.file_name()))
                .expect("copy private System input");
        }
    }
    for (name, expected) in [
        ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
    ] {
        assert_eq!(
            hex(&hash(&fs::read(root.join("System").join(name)).expect("copied package"))),
            expected,
            "frozen identity {name}"
        );
    }
    root
}

struct FrameRestore {
    frame: *mut FStateFrame,
    node: *mut std::ffi::c_void,
    state: *mut std::ffi::c_void,
    code: *mut u8,
    latent: i32,
}
impl Drop for FrameRestore {
    fn drop(&mut self) {
        // SAFETY: this guard is dropped before the owning EngineOwner and frame.
        unsafe {
            (*self.frame).node = self.node;
            (*self.frame).state_node = self.state;
            (*self.frame).code = self.code;
            (*self.frame).latent_action = self.latent;
        }
    }
}

struct RowRestore {
    object: *mut UObject,
    row: i32,
}
impl Drop for RowRestore {
    fn drop(&mut self) {
        // SAFETY: the export remains owned by EngineOwner until this guard drops.
        unsafe {
            (*self.object)._linker_index = self.row;
        }
    }
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_state_sources_are_admitted_before_latent_poll() {
    let root = stage("actor-tick");
    let owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("default frozen Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: false,
        is_scriptable: true,
        lazy_load: false,
    });
    // SAFETY: all metadata and the actor are canonical objects owned by `owner`;
    // the frame and metadata guards restore their fields before owner teardown.
    unsafe {
        access.load_package(&root.join("System/Engine.u"), 1).expect("load frozen Engine");
        let wide: Vec<u32> = "Engine.cHeadLookAnimChannel".chars().map(u32::from).chain([0]).collect();
        let class = access
            .static_load_class(access.native_class("Engine.Actor").unwrap(), ptr::null_mut(), &wide, 2)
            .expect("load retail actor class");
        assert!(!class.is_null(), "retail actor class exists");
        let state_class = access.native_class("Core.State").expect("state class");
        let find = |name: &str| -> *mut UState {
            let name = access.intern_str(name, FindName::Find).expect("state name");
            access.find_field(class.cast(), name, state_class).cast()
        };
        let code_owner = find("Looking");
        let active_state = find("WatchingPosition");
        assert!(
            !code_owner.is_null() && !active_state.is_null() && code_owner != active_state,
            "retail inherited state pair"
        );
        assert_eq!(
            (*active_state.cast::<UField>()).super_field,
            code_owner.cast(),
            "active state inherits the code owner"
        );
        let script = (*code_owner.cast::<UStruct>()).script;
        assert!(script.num > 0 && !script.data.is_null(), "retail Looking has executable code");
        for state in [code_owner, active_state] {
            assert!(!(*state.cast::<UObject>())._linker.is_null(), "frozen state has an attached linker");
        }
        let level = access
            .construct_object(
                access.native_class("Engine.Level").expect("native Level"),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("construct owning level")
            .cast::<ULevel>();
        let info = access
            .construct_object(
                access.native_class("Engine.LevelInfo").expect("native LevelInfo"),
                level.cast(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("construct level info")
            .cast::<ALevelInfo>();
        let actor = access
            .construct_object(class.cast::<UClass>(), level.cast(), 0, 0, ptr::null_mut())
            .expect("construct retail actor")
            .cast::<AActor>();
        let actors = [info.cast::<AActor>(), actor];
        let array = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*array).data,
                num: &raw mut (*array).num,
                max: &raw mut (*array).max,
            },
            actors.len() as i32,
            size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .expect("publish native level actors");
        ptr::copy_nonoverlapping(actors.as_ptr(), (*array).data.cast(), actors.len());
        for member in actors {
            (*member).x_level = level.cast();
            (*member).level = info.cast();
            (*member).region.zone = info.cast();
        }
        access.initialize_execution(actor.cast()).expect("initialize canonical state frame in its level");
        let frame = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
        assert!(!frame.is_null(), "actor owns a frame");
        let _restore = FrameRestore {
            frame,
            node: (*frame).node,
            state: (*frame).state_node,
            code: (*frame).code,
            latent: (*frame).latent_action,
        };
        (*frame).node = code_owner.cast();
        (*frame).state_node = active_state.cast();
        (*frame).code = script.data.cast();
        (*frame).latent_action = 384; // Engine's genuine Sleep poll.
        (*actor).role = 4;
        (*actor).latent_float = 0.375;

        for (label, state) in [("code owner", code_owner), ("active state", active_state)] {
            let object = state.cast::<UObject>();
            let guard = RowRestore { object, row: (*object)._linker_index };
            (*object)._linker_index = guard.row.checked_add(1).expect("export row fits");
            let error =
                super::process_state(access, actor, 0.25).expect_err("corrupt source must be rejected");
            assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{label}: {error}");
            assert_eq!((*actor).latent_float, 0.375, "{label}: no Sleep poll");
            assert_eq!((*frame).latent_action, 384, "{label}: latent action unchanged");
            assert_eq!((*frame).code, script.data.cast(), "{label}: no statement execution");
            drop(guard);
        }
        super::process_state(access, actor, 0.25).expect("authenticated inherited state polls genuine Sleep");
        assert_eq!((*actor).latent_float, 0.125, "Sleep subtracts delta");
        assert_eq!((*frame).latent_action, 384, "strict half-delta boundary remains asleep");
        assert_eq!((*frame).code, script.data.cast(), "latent poll does not step code");
    }
    owner.shutdown().expect("ordered owner shutdown");
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_replication_class_source_is_admitted_before_evaluation() {
    let root = stage("replication");
    let owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("default frozen Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: false,
        is_scriptable: true,
        lazy_load: false,
    });
    // SAFETY: actual Actor replication metadata and storage are canonical and live.
    // Only the source row is corrupted, with restoration before owner teardown.
    unsafe {
        let wide: Vec<u32> = "Engine.Actor".chars().map(u32::from).chain([0]).collect();
        let class = access
            .static_load_class(access.native_class("Engine.Actor").unwrap(), ptr::null_mut(), &wide, 2)
            .expect("load frozen Actor replication metadata")
            .cast::<UClass>();
        assert!(!class.is_null());
        let property = access
            .find_field(
                class.cast(),
                access.intern_str("bHidden", FindName::Find).unwrap(),
                access.native_class("Property").unwrap(),
            )
            .cast::<UProperty>();
        assert!(!property.is_null(), "real replicated Actor property");
        assert_ne!((*property).property_flags & 0x20, 0, "bHidden is replicated");
        let replicated = (*property).rep_owner.cast::<UProperty>();
        assert!(!replicated.is_null(), "linked replication owner");
        let code_owner = (*replicated.cast::<UObject>()).outer.cast::<UClass>();
        assert_eq!(code_owner, class, "condition belongs to frozen Actor class");
        let mut sibling = (*class.cast::<UStruct>()).property_link.cast::<UProperty>();
        let mut shared_condition = false;
        while !sibling.is_null() {
            if sibling != property
                && (*sibling).property_flags & 0x20 != 0
                && (*sibling.cast::<UObject>()).outer == class.cast()
                && (*sibling).rep_offset == (*property).rep_offset
            {
                assert_eq!(
                    (*sibling).rep_owner,
                    replicated.cast(),
                    "distinct properties sharing one real condition use one replication owner"
                );
                shared_condition = true;
            }
            sibling = (*sibling).property_link_next.cast();
        }
        assert!(shared_condition, "frozen Actor includes a shared replication condition");
        let offset = i32::from((*replicated).rep_offset);
        let script = (*code_owner.cast::<UStruct>()).script;
        assert!(
            !script.data.is_null() && offset >= 0 && offset < script.num,
            "real class replication expression"
        );
        assert!(!(*code_owner.cast::<UObject>())._linker.is_null(), "attached frozen class source");
        let actor = access
            .construct_object(
                access.native_class("Engine.LevelInfo").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("construct concrete Actor subclass")
            .cast::<AActor>();
        (*actor).set_b_net_initial(true);
        (*actor).role = 1;
        assert_eq!(
            access.eval_rep_condition(actor.cast(), code_owner, offset, ptr::null_mut()).unwrap(),
            0,
            "non-authority cannot replicate bHidden"
        );
        (*actor).role = 4;
        assert_ne!(
            access.eval_rep_condition(actor.cast(), code_owner, offset, ptr::null_mut()).unwrap(),
            0,
            "authority can replicate bHidden"
        );
        let object = code_owner.cast::<UObject>();
        let restore = RowRestore { object, row: (*object)._linker_index };
        (*object)._linker_index = restore.row.checked_add(1).unwrap();
        let error = access
            .eval_rep_condition(actor.cast(), code_owner, offset, ptr::null_mut())
            .expect_err("invalid original class source cannot evaluate replication");
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
        assert_eq!((*actor).role, 4);
        drop(restore);
        assert_ne!(
            access.eval_rep_condition(actor.cast(), code_owner, offset, ptr::null_mut()).unwrap(),
            0,
            "restored genuine class condition remains usable"
        );
    }
    owner.shutdown().expect("ordered owner shutdown");
}

thread_local! {
    static EVENT_RECEIVER: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static EVENT_HOOKS: Cell<usize> = const { Cell::new(0) };
}

unsafe fn consume_begin_play(
    _: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    _: *const u8,
    size: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    assert_eq!(EVENT_RECEIVER.with(Cell::get), object, "hook receives the LevelInfo actor");
    assert_eq!(unsafe { (*function).parms_size }, 0, "BeginPlay has no parameters");
    assert_eq!(size, 0, "hook receives the empty reflected parameter prefix");
    EVENT_HOOKS.with(|count| count.set(count.get() + 1));
    Ok(hp2_core::ScriptPreCallDecision::Consume)
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_actor_event_source_precedes_begin_play_gate_and_hook() {
    let root = stage("actor-event");
    let owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("default frozen Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: false,
        is_scriptable: true,
        lazy_load: false,
    });
    // SAFETY: the world, actor and function are canonical and live until after
    // the observer and source-row guards have been dropped.
    unsafe {
        access.load_package(&root.join("System/Engine.u"), 1).expect("load frozen Engine");
        let actor_class = access.native_class("Engine.Actor").expect("Actor class");
        let wide: Vec<u32> = "Engine.LevelInfo".chars().map(u32::from).chain([0]).collect();
        let class = access.static_load_class(actor_class, ptr::null_mut(), &wide, 2).expect("load LevelInfo");
        let function = access
            .find_field(
                class.cast(),
                access.intern_str("BeginPlay", FindName::Find).unwrap(),
                access.native_class("Core.Function").unwrap(),
            )
            .cast::<UFunction>();
        assert!(!function.is_null(), "genuine Actor BeginPlay exists");
        assert!(!(*function.cast::<UObject>())._linker.is_null(), "function has frozen source");
        let level = access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<ULevel>();
        let info =
            access.construct_object(class, level.cast(), 0, 0, ptr::null_mut()).unwrap().cast::<ALevelInfo>();
        let actor = info.cast::<AActor>();
        let array = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*array).data,
                num: &raw mut (*array).num,
                max: &raw mut (*array).max,
            },
            1,
            size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        (*array).data.cast::<*mut AActor>().write(actor);
        (*actor).x_level = level.cast();
        (*actor).level = info.cast();
        (*actor).region.zone = info.cast();
        EVENT_RECEIVER.with(|slot| slot.set(info.cast()));
        EVENT_HOOKS.with(|count| count.set(0));
        let hook = access
            .install_script_pre_observer("frozen-actor-event", &[function], consume_begin_play)
            .unwrap();
        let invoke = || access.execute_event(info.cast(), function, ptr::null_mut(), ptr::null_mut());
        (*info).set_b_begun_play(false);
        invoke().expect("valid source reaches the Actor begin-play gate");
        assert_eq!(EVENT_HOOKS.with(Cell::get), 0, "unbegun world suppresses hook");
        let object = function.cast::<UObject>();
        let restore = RowRestore { object, row: (*object)._linker_index };
        (*object)._linker_index = restore.row.checked_add(1).unwrap();
        for begun in [false, true] {
            (*info).set_b_begun_play(begun);
            let error = invoke().expect_err("invalid function source precedes Actor gate");
            assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
            assert_eq!(EVENT_HOOKS.with(Cell::get), 0, "rejected source cannot invoke hook");
        }
        drop(restore);
        invoke().expect("restored source reaches genuine actor hook");
        assert_eq!(EVENT_HOOKS.with(Cell::get), 1, "begun world reaches hook exactly once");
        drop(hook);
        EVENT_RECEIVER.with(|slot| slot.set(ptr::null_mut()));
    }
    owner.shutdown().expect("ordered owner shutdown");
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_actor_class_source_precedes_construction_and_postload() {
    let root = stage("actor-construction");
    let owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("default frozen Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: false,
        is_scriptable: true,
        lazy_load: false,
    });
    // SAFETY: the source row is restored while all canonical records remain live.
    unsafe {
        access.load_package(&root.join("System/Engine.u"), 1).expect("load frozen Engine");
        let wide: Vec<u32> = "Engine.cHeadLookAnimChannel".chars().map(u32::from).chain([0]).collect();
        let class = access
            .static_load_class(access.native_class("Engine.Actor").unwrap(), ptr::null_mut(), &wide, 2)
            .expect("load frozen concrete Actor class");
        assert!(!class.is_null());
        let object = class.cast::<UObject>();
        assert!(!(*object)._linker.is_null(), "class has frozen export source");
        let outer = access.transient_package();
        let name = access.intern_str("FrozenAdmissionActor", FindName::Add).unwrap();
        assert!(access.find_object(class, outer, name, true).is_null(), "unique actor name");
        let flags = (*object).object_flags;
        let restore = RowRestore { object, row: (*object)._linker_index };
        (*object)._linker_index = restore.row.checked_add(1).unwrap();
        let error = access
            .construct_object(class, outer, name, 0, ptr::null_mut())
            .expect_err("invalid class source cannot construct actor");
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
        assert!(access.find_object(class, outer, name, true).is_null(), "rejection publishes no named actor");
        let error =
            access.conditional_post_load(object).expect_err("invalid class source cannot enter postload");
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
        assert_eq!((*object).object_flags, flags, "rejected postload leaves class flags unchanged");
        drop(restore);
        access.conditional_post_load(object).expect("restored class accepted by postload");
        let actor = access
            .construct_object(class, outer, name, 0, ptr::null_mut())
            .expect("restored class constructs canonical actor");
        assert_eq!(access.find_object(class, outer, name, true), actor, "valid actor is published");

        let brush = access
            .construct_object(
                access.native_class("Engine.Model").unwrap(),
                outer,
                access.intern_str("FrozenAdmissionBrush", FindName::Add).unwrap(),
                0,
                ptr::null_mut(),
            )
            .expect("construct canonical brush for actual Actor PostLoad");
        (*actor.cast::<AActor>()).brush = brush.cast();
        (*brush).object_flags &= !1; // RF_Transactional is applied by Actor PostLoad.
        let need_post_load = hp2_abi::engine::generated::CORE_LINKER_CONSTANTS.need_post_load;
        (*actor).object_flags |= need_post_load;
        let actor_flags = (*actor).object_flags;
        let brush_flags = (*brush).object_flags;
        let restore = RowRestore { object, row: (*object)._linker_index };
        (*object)._linker_index = restore.row.checked_add(1).unwrap();
        let error = access
            .conditional_post_load(actor)
            .expect_err("invalid actor class source precedes native PostLoad");
        assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
        assert_eq!((*actor).object_flags, actor_flags, "rejection preserves pending PostLoad");
        assert_eq!((*brush).object_flags, brush_flags, "rejection precedes Actor brush side effect");
        drop(restore);
        access.conditional_post_load(actor).expect("restored source invokes actual Actor PostLoad");
        assert_eq!((*brush).object_flags & 1, 1, "native Actor PostLoad marks its brush transactional");
        assert_eq!((*actor).object_flags & need_post_load, 0, "successful PostLoad clears pending flag");
    }
    owner.shutdown().expect("ordered owner shutdown");
}
