//! Actual ProcessState comparisons; no synthetic frames or native-body VM adapters.
use hp2_abi::engine::generated::{
    AActor, ALevelInfo, APawn, EPOLL_Sleep, FStateFrame, TArrayRaw, UFunction, ULevel, UObject, UStruct,
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult, VmObservation},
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
    static TARGET: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static COUNTS: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    static STATES: Cell<[i32; 2]> = const { Cell::new([0; 2]) };
    static SWITCH: Cell<bool> = const { Cell::new(false) };
    static POLL_HITS: Cell<usize> = const { Cell::new(0) };
    static HANDOFF: Cell<Option<(i32, u8)>> = const { Cell::new(None) };
    static OUTER_TICK: Cell<bool> = const { Cell::new(false) };
    static OUTER_EVENTS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static FAIL_TICK: Cell<bool> = const { Cell::new(false) };
}
fn observe(access: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    if let VmObservation::StateBodyStep { object, native, .. } = event
        && object == TARGET.get()
    {
        let mut counts = COUNTS.get();
        counts[usize::from(native)] += 1;
        COUNTS.set(counts);
        if OUTER_TICK.get() {
            unsafe {
                assert_untouched_after_tick(object.cast(), "state processing");
            }
            OUTER_EVENTS.with_borrow_mut(|events| events.push("state"));
        }
        if let Some((pending, stage)) = HANDOFF.get() {
            if stage < 2 {
                let current = unsafe { access.get_state_name(object)? };
                let next = if stage == 0 { pending } else { STATES.get()[1] };
                HANDOFF.set(Some((pending, stage + 1)));
                unsafe {
                    access.goto_state_and_label(object, next, 0, current)?;
                }
            }
        } else if SWITCH.get() {
            if counts[0] + counts[1] > 5 {
                return Err(hp2_core::core_access::RuntimeError::new(
                    "ProcessState exceeded its fifth observed transition",
                ));
            }
            let [first, second] = STATES.get();
            let current = unsafe { access.get_state_name(object)? };
            let next = if current == first { second } else { first };
            unsafe {
                access.goto_state_and_label(object, next, 0, current)?;
            }
        }
    }
    Ok(())
}
unsafe fn landing_reentry(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut hp2_abi::engine::generated::UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    assert_eq!(object, TARGET.get());
    let before = unsafe { access.get_state_name(object)? };
    unsafe {
        access.goto_state_and_label(object, STATES.get()[1], 0, before)?;
    }
    POLL_HITS.set(POLL_HITS.get() + 1);
    Ok(hp2_core::ScriptPreCallDecision::Consume)
}
/// Timer, lifespan and physics have not yet run in the current `tick_core`.
unsafe fn assert_untouched_after_tick(actor: *mut AActor, phase: &str) {
    unsafe {
        assert_eq!(((*actor).timer_rate, (*actor).timer_counter), (1.0, 0.875), "{phase} precedes the timer");
        assert_eq!((*actor).life_span, 1.0, "{phase} precedes the lifespan decrement");
        assert_eq!((*actor.cast::<APawn>()).move_timer, 2.0, "{phase} precedes physics");
    }
}
unsafe fn outer_tick_event(
    _: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    parameters: *const u8,
    len: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    assert_eq!(object, TARGET.get());
    OUTER_EVENTS.with_borrow_mut(|events| events.push("tick"));
    unsafe {
        assert_eq!(len, size_of::<f32>());
        assert_eq!(parameters.cast::<f32>().read_unaligned(), 0.25);
        assert_eq!(snapshot(object.cast()).latent, 0, "Tick precedes the state Sleep");
        assert_untouched_after_tick(object.cast(), "Tick");
    }
    if FAIL_TICK.get() {
        return Err(hp2_core::core_access::RuntimeError::new("G6 injected Tick failure"));
    }
    Ok(hp2_core::ScriptPreCallDecision::Consume)
}
pub(super) fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
pub(super) fn wide(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).chain([0]).collect()
}
pub(super) fn stage(mode: &str) -> PathBuf {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("frozen retail data"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("native-state-{mode}-{}", std::process::id()));
    assert!(!root.exists(), "fresh private fixture");
    fs::create_dir_all(root.join("System")).unwrap();
    for entry in fs::read_dir(data.join("System")).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let destination = root.join("System").join(entry.file_name());
        if entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
            crate::fixture_assets::stage(fs::canonicalize(entry.path()).unwrap(), destination).unwrap();
        } else {
            fs::copy(entry.path(), destination).unwrap();
        }
    }
    for directory in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(directory);
        if source.is_dir() {
            crate::fixture_assets::stage(fs::canonicalize(source).unwrap(), root.join(directory)).unwrap();
        }
    }
    for (file, expected) in [
        ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
        ("HGame.u", "cd0c8b849c8fab45290849f8ac14469536d468785f45aac74dd0241fba871ce3"),
    ] {
        let bytes = fs::read(root.join("System").join(file)).unwrap();
        let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
        let mut digest = [0; 32];
        unsafe {
            sha256::init(context.as_mut_ptr());
            sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
            sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
        }
        assert_eq!(
            digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
            expected,
            "frozen {file}"
        );
    }
    root
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Snapshot {
    pub(super) sleep_bits: u32,
    pub(super) latent: i32,
    pub(super) offset: Option<usize>,
    pub(super) node_row: i32,
    pub(super) state_row: i32,
    pub(super) probes: u64,
}
pub(super) unsafe fn snapshot(actor: *mut AActor) -> Snapshot {
    unsafe {
        let frame = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
        let script = (*(*frame).node.cast::<UStruct>()).script;
        Snapshot {
            sleep_bits: (*actor).latent_float.to_bits(),
            latent: (*frame).latent_action,
            offset: (!(*frame).code.is_null()).then(|| (*frame).code as usize - script.data as usize),
            node_row: (*(*frame).node.cast::<UObject>())._linker_index,
            state_row: (*(*frame).state_node.cast::<UObject>())._linker_index,
            probes: (*frame).probe_mask,
        }
    }
}
pub(super) unsafe fn publish(world: *mut ULevel, info: *mut ALevelInfo, actor: *mut AActor) {
    unsafe {
        (*actor).level = info.cast();
        (*actor).x_level = world.cast();
        (*actor).region.zone = info.cast();
        let array = ptr::addr_of_mut!((*world).base.actors).cast::<TArrayRaw>();
        let index = array_storage::add(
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
        (*array).data.cast::<*mut AActor>().add(index as usize).write_unaligned(actor);
    }
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_state_sleep_stop_and_same_state_label_loop() {
    let mut reference = None;
    for native in [false, true] {
        let mode = if native { "native" } else { "reference" };
        let root = stage(mode);
        let options = CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        };
        let owner = if native {
            crate::EngineOwner::new(options)
        } else {
            unsafe { crate::EngineOwner::new_for_script_reference(options) }
        }
        .unwrap();
        let access = owner.access();
        access.set_process_mode(CoreProcessMode {
            is_client: true,
            is_server: true,
            is_scriptable: true,
            ..CoreProcessMode::default()
        });
        let mut traces = Vec::new();
        unsafe {
            let world = access
                .construct_object(
                    access.native_class("Engine.Level").unwrap(),
                    access.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<ULevel>();
            let info = access
                .construct_object(
                    access.native_class("Engine.LevelInfo").unwrap(),
                    world.cast(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<ALevelInfo>();
            (*info).set_b_begun_play(true);
            publish(world, info, info.cast());
            let class = access
                .static_load_class(
                    access.native_class("Engine.Actor").unwrap(),
                    ptr::null_mut(),
                    &wide("HGame.Basilisk"),
                    1,
                )
                .unwrap();
            assert!(!class.is_null(), "real concrete retail receiver");
            for (name, export, seconds, quarter_polls, expected_steps) in
                [("stateIdle", 13070, 2.0f32, 6, 2), ("stateBeingThrown", 5121, 5.0f32, 18, 3)]
            {
                let actor = access
                    .construct_object(class, world.cast(), 0, 0, ptr::null_mut())
                    .unwrap()
                    .cast::<AActor>();
                publish(world, info, actor);
                (*actor).role = 4;
                access.initialize_execution(actor.cast()).unwrap();
                let before = access.get_state_name(actor.cast()).unwrap();
                let requested = access.intern_str(name, FindName::Find).unwrap();
                access.goto_state_and_label(actor.cast(), requested, 0, before).unwrap();
                let frame = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
                assert_eq!(
                    (*(*frame).state_node.cast::<UObject>())._linker_index,
                    export,
                    "original zero-based linker export"
                );
                assert_eq!(snapshot(actor).offset, Some(0), "real Begin label admission");
                TARGET.set(actor.cast());
                COUNTS.set([0; 2]);
                access.set_vm_observer(Some(observe));
                let mut trace = Vec::new();
                super::process_state(access, actor, 0.25).unwrap();
                trace.push(snapshot(actor));
                assert_eq!((*actor).latent_float, seconds);
                assert_eq!((*frame).latent_action, EPOLL_Sleep);
                assert_eq!(trace.last().unwrap().offset, Some(8));
                let sleeping = snapshot(actor);
                (*actor).role = 3;
                super::process_state(access, actor, 0.25).unwrap();
                assert_eq!(snapshot(actor), sleeping, "non-simulated role gate precedes latent polling");
                (*actor).role = 4;
                (*actor).set_b_delete_me(true);
                super::process_state(access, actor, 0.25).unwrap();
                assert_eq!(snapshot(actor), sleeping, "pending deletion gate precedes latent polling");
                (*actor).set_b_delete_me(false);
                for delta in std::iter::repeat_n(0.25, quarter_polls).chain([0.125, 0.25]) {
                    super::process_state(access, actor, delta).unwrap();
                    trace.push(snapshot(actor));
                }
                assert_eq!((*actor).latent_float, 0.125);
                assert_eq!((*frame).latent_action, EPOLL_Sleep, "equality at half-delta must stay asleep");
                assert_eq!(COUNTS.get()[usize::from(native)], 1, "polling alone executes no statements");
                super::process_state(access, actor, 0.125).unwrap();
                trace.push(snapshot(actor));
                if name == "stateIdle" {
                    assert_eq!((*frame).latent_action, 0);
                    assert!((*frame).code.is_null(), "original Stop clears code");
                } else {
                    assert_eq!((*actor).latent_float, 5.0, "GotoLabel and next Sleep run in the same tick");
                    assert_eq!((*frame).latent_action, EPOLL_Sleep);
                    assert_eq!(trace.last().unwrap().offset, Some(8));
                }
                let expected = if native { [0, expected_steps] } else { [expected_steps, 0] };
                assert_eq!(COUNTS.get(), expected, "actual state body backend, no native-to-VM fallback");
                access.set_vm_observer(None);
                TARGET.set(ptr::null_mut());
                traces.push(trace);
            }
            let actor =
                access.construct_object(class, world.cast(), 0, 0, ptr::null_mut()).unwrap().cast::<AActor>();
            publish(world, info, actor);
            (*actor).role = 4;
            access.initialize_execution(actor.cast()).unwrap();
            let states = [
                access.intern_str("stateIdle", FindName::Find).unwrap(),
                access.intern_str("stateBeingThrown", FindName::Find).unwrap(),
            ];
            STATES.set(states);
            TARGET.set(actor.cast());
            access.set_vm_observer(Some(observe));
            let mut budgets = Vec::new();
            for from_poll in [false, true] {
                SWITCH.set(false);
                let before = access.get_state_name(actor.cast()).unwrap();
                access.goto_state_and_label(actor.cast(), states[0], 0, before).unwrap();
                COUNTS.set([0; 2]);
                POLL_HITS.set(0);
                let frame = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
                let landing_hook = if from_poll {
                    (*actor).physics = 2; // EPhysics::PHYS_Falling, from the actual landing owner.
                    (*actor).latent_float = 0.0;
                    (*frame).latent_action = 528; // AI_PollWaitForLanding.
                    let name = access.intern_str("LongFall", FindName::Find).unwrap();
                    let function = access.find_object_function_by_name(actor.cast(), name, false).unwrap();
                    assert!(!function.is_null(), "real reflected landing event");
                    Some(
                        access
                            .install_script_pre_observer(
                                "g6-postpoll-state-reentry",
                                &[function],
                                landing_reentry,
                            )
                            .unwrap(),
                    )
                } else {
                    None
                };
                SWITCH.set(true);
                super::process_state(access, actor, 0.25).unwrap();
                SWITCH.set(false);
                drop(landing_hook);
                assert_eq!(
                    POLL_HITS.get(),
                    usize::from(from_poll),
                    "the actual landing poll reenters before the statement loop"
                );
                assert_eq!(
                    COUNTS.get(),
                    if native { [0, 5] } else { [5, 0] },
                    "stop on the fifth observed StateNode change"
                );
                let expected_state = states[usize::from(!from_poll)];
                assert_eq!(
                    access.get_state_name(actor.cast()).unwrap(),
                    expected_state,
                    "transition baseline is sampled after polling"
                );
                assert_eq!(
                    snapshot(actor).offset,
                    Some(0),
                    "the next state was not executed after the budget"
                );
                assert_eq!((*frame).latent_action, 0);
                budgets.push(snapshot(actor));
            }
            traces.push(budgets);
            let before = access.get_state_name(actor.cast()).unwrap();
            access.goto_state_and_label(actor.cast(), states[0], 0, before).unwrap();
            let pending = access.intern_str("stateDestroy", FindName::Find).unwrap();
            HANDOFF.set(Some((pending, 0)));
            COUNTS.set([0; 2]);
            super::process_state(access, actor, 0.25).unwrap();
            assert_eq!(HANDOFF.get(), Some((pending, 2)), "both handoffs ran in the original tick");
            HANDOFF.set(None);
            assert_eq!(access.get_state_name(actor.cast()).unwrap(), states[1]);
            assert_eq!((*actor).latent_float, 5.0);
            assert_eq!(snapshot(actor).offset, Some(8));
            traces.push(vec![snapshot(actor)]);

            super::execute_event(access, actor.cast(), "StopWaiting", None).unwrap();
            assert_eq!(
                (*actor).latent_float,
                -1.0,
                "real Pawn StopWaiting cancels Sleep through its native binding"
            );
            assert_eq!(
                (snapshot(actor).latent, snapshot(actor).offset),
                (384, Some(8)),
                "cancellation leaves completion to the next poll"
            );
            COUNTS.set([0; 2]);
            super::process_state(access, actor, 0.25).unwrap();
            assert_eq!(
                COUNTS.get(),
                if native { [0, 2] } else { [2, 0] },
                "cancelled Sleep resumes Goto Begin and rearms Sleep in the same tick"
            );
            assert_eq!((*actor).latent_float, 5.0);
            assert_eq!((snapshot(actor).latent, snapshot(actor).offset), (384, Some(8)));
            traces.push(vec![snapshot(actor)]);

            let frame = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
            let before = access.get_state_name(actor.cast()).unwrap();
            access.goto_state_and_label(actor.cast(), states[1], 0, before).unwrap();
            assert_eq!((*frame).latent_action, 0, "same-state Begin cancels the old Sleep");
            assert_eq!(snapshot(actor).offset, Some(0));
            COUNTS.set([0; 2]);
            super::process_state(access, actor, 0.25).unwrap();
            assert_eq!(COUNTS.get(), if native { [0, 1] } else { [1, 0] });
            let mut policy = vec![snapshot(actor)];
            let before_missing = snapshot(actor);
            let missing = access.intern_str("G6MissingLabel", FindName::Add).unwrap();
            access.goto_state_and_label(actor.cast(), states[1], missing, states[1]).unwrap();
            let stopped = snapshot(actor);
            assert_eq!(stopped.offset, None);
            assert_eq!(stopped.latent, 0);
            assert_eq!(
                (stopped.node_row, stopped.state_row, stopped.probes),
                (before_missing.node_row, before_missing.state_row, before_missing.probes)
            );
            let before_counts = COUNTS.get();
            super::process_state(access, actor, 0.25).unwrap();
            assert_eq!(COUNTS.get(), before_counts, "missing-label stop never falls back or executes");
            policy.push(stopped);

            access.goto_state_and_label(actor.cast(), 0, 0, states[1]).unwrap();
            assert_eq!(
                access.get_state_name(actor.cast()).unwrap(),
                access.intern_str("Basilisk", FindName::Find).unwrap(),
                "class fallback retains the class's state name"
            );
            assert_eq!((*frame).node, class.cast());
            assert_eq!((*frame).state_node, class.cast());
            assert!((*frame).code.is_null());
            policy.push(snapshot(actor));
            let auto = access.intern_str("Auto", FindName::Find).unwrap();
            let before = access.get_state_name(actor.cast()).unwrap();
            access.goto_state_and_label(actor.cast(), auto, 0, before).unwrap();
            assert_eq!(
                snapshot(actor).state_row,
                13078,
                "leaf Basilisk StateStartup wins Auto over inherited auto states"
            );
            assert_eq!(snapshot(actor).offset, Some(0));
            policy.push(snapshot(actor));

            // Actual `tick_core` on the frozen receiver: only the defined Basilisk Tick body
            // is scoped; state statements and the Pawn physics owner stay real. Actor.Timer
            // and Actor.Expired are undefined retail events, so their effects are observed
            // through state rather than through a body.
            for fail_tick in [false, true] {
                let before = access.get_state_name(actor.cast()).unwrap();
                access.goto_state_and_label(actor.cast(), states[0], 0, before).unwrap();
                let pawn = actor.cast::<APawn>();
                (*actor).mesh = ptr::null_mut();
                (*actor).set_b_stasis(false);
                (*actor).remote_role = 0;
                (*actor).physics = crate::lev_tic_actor::PHYS_ROTATING;
                (*actor).set_b_rotate_to_desired(false);
                (*actor).set_b_fixed_rotation_dir(false);
                (*actor).pending_touch = ptr::null_mut();
                (*actor).timer_rate = 1.0;
                (*actor).timer_counter = 0.875;
                (*actor).set_b_timer_loop(false);
                (*actor).life_span = 1.0;
                (*pawn).move_timer = 2.0;
                (*pawn).sight_counter = 1.0;
                (*pawn).pain_time = 0.0;
                (*pawn).speech_time = 0.0;
                (*pawn).weapon = ptr::null_mut();
                (*pawn).set_b_is_player(false);
                (*pawn).set_b_advanced_tactics(false);
                (*world).ticked = i32::from(!(*actor).b_ticked());
                let tick = access.intern_str("Tick", FindName::Find).unwrap();
                let function = access.find_object_function_by_name(actor.cast(), tick, false).unwrap();
                assert!(
                    !function.is_null() && access.is_probing(actor.cast(), tick).unwrap(),
                    "stateIdle probes Basilisk.Tick"
                );
                let hook = access
                    .install_script_pre_observer("g6-actual-outer-tick", &[function], outer_tick_event)
                    .unwrap();
                COUNTS.set([0; 2]);
                OUTER_EVENTS.with_borrow_mut(Vec::clear);
                FAIL_TICK.set(fail_tick);
                OUTER_TICK.set(true);
                let result = super::tick_core(
                    access,
                    actor,
                    0.25,
                    crate::lev_tic_actor::LEVELTICK_ALL,
                    c"g6-state-contract".as_ptr(),
                    c"direct".as_ptr(),
                );
                OUTER_TICK.set(false);
                FAIL_TICK.set(false);
                drop(hook);
                if fail_tick {
                    assert_eq!(
                        result.unwrap_err().diagnostic(),
                        "G6 injected Tick failure".chars().map(u32::from).collect::<Vec<_>>().as_slice()
                    );
                    OUTER_EVENTS.with_borrow(|events| assert_eq!(events.as_slice(), ["tick"]));
                    assert_eq!(COUNTS.get(), [0, 0], "Tick error stops before ProcessState");
                    assert_untouched_after_tick(actor, "a failed Tick");
                } else {
                    assert_eq!(result.unwrap(), 1);
                    OUTER_EVENTS.with_borrow(|events| assert_eq!(events.as_slice(), ["tick", "state"]));
                    assert_eq!(COUNTS.get(), if native { [0, 1] } else { [1, 0] });
                    assert_eq!(
                        ((*actor).timer_rate, (*actor).timer_counter),
                        (0.0, 0.125),
                        "one-shot timer expired and normalized"
                    );
                    assert_eq!((*actor).life_span, 0.75);
                    assert_eq!((*pawn).move_timer, 1.75, "the real Pawn physics owner ran last");
                }
                policy.push(snapshot(actor));
            }

            let patrol = access.intern_str("patrol", FindName::Find).unwrap();
            let before = access.get_state_name(actor.cast()).unwrap();
            access.goto_state_and_label(actor.cast(), patrol, 0, before).unwrap();
            let inherited = snapshot(actor);
            assert_eq!(
                (inherited.state_row, inherited.node_row, inherited.offset),
                (3389, 3648, Some(0)),
                "HChar patrol executes the HPawn parent label"
            );
            policy.push(inherited);
            let idle = access.intern_str("idleloop", FindName::Find).unwrap();
            access.goto_state_and_label(actor.cast(), patrol, idle, patrol).unwrap();
            let relabeled = snapshot(actor);
            assert_eq!((relabeled.state_row, relabeled.node_row, relabeled.offset), (3389, 3648, Some(610)));
            assert_eq!(
                relabeled.probes,
                policy.last().unwrap().probes,
                "inherited labels preserve the active state's probe mask"
            );
            policy.push(relabeled);
            traces.push(policy);
            access.set_vm_observer(None);
            TARGET.set(ptr::null_mut());
        }
        fs::write(root.join("state-traces.txt"), format!("{mode}\n{traces:#?}\n")).unwrap();
        if native {
            assert_eq!(
                reference.as_ref().unwrap(),
                &traces,
                "all observable state-prefix and Sleep snapshots match reference"
            );
        } else {
            reference = Some(traces);
        }
        owner.shutdown().unwrap();
    }
}
