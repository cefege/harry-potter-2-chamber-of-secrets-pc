//! Legacy `FStateFrame` stack saves through the actual object serializer.
//!
//! The frozen Engine VM reference writes and reloads the retail Basilisk/HPawn state
//! stacks, the native catalog does the same, and each owner reloads the other's bytes.
//! Positions are reached through the real production state owner, never by editing code
//! pointers, except in the explicitly labelled marker-guard cases.
use super::script_state_profile_tests::{Snapshot, output, publish, snapshot, stage, wide};
use hp2_abi::engine::generated::{
    AActor, ALevelInfo, FStateFrame, UClass, UFunction, ULevel, UObject, UStruct,
};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeError, RuntimeResult, VmObservation},
    name_owner::FindName,
    object_archive::{ArchiveFlags, ArchiveMapping, ObjectArchive},
    package_archive::ExportArchive,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs, ptr,
};

const FLAGS: ArchiveFlags = ArchiveFlags::new(79, 0, true);
const RF_HAS_STACK: u32 = 0x0200_0000;
const DELTAS: [f32; 10] = [0.25, 0.25, 0.25, 0.5, 1.0, 2.0, 2.5, 2.5, 0.125, 0.25];
const STATES: [(&str, &str, i32); 2] = [("idle", "stateIdle", 13070), ("thrown", "stateBeingThrown", 5121)];
const SCENARIOS: [&str; 13] = [
    "idle_begin",
    "idle_sleep_start",
    "idle_sleep_progress",
    "idle_stopped",
    "thrown_begin",
    "thrown_sleep_start",
    "thrown_sleep_progress",
    "thrown_second_sleep",
    "thrown_missing_label_stopped",
    "class_stopped",
    "inherited_patrol_begin",
    "inherited_patrol_idleloop",
    "idle_sleep_progress_preexisting_frame",
];

thread_local! {
    static TARGET: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static COUNTS: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    static FIXTURE: Cell<[*mut UObject; 3]> = const { Cell::new([ptr::null_mut(); 3]) };
    static SUBJECT: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static NAMES: RefCell<Option<HashMap<String, usize>>> = const { RefCell::new(None) };
    static CAPTURE: Cell<bool> = const { Cell::new(false) };
    static CONSUME: Cell<bool> = const { Cell::new(false) };
    static PRE_HITS: Cell<usize> = const { Cell::new(0) };
    static SAVED: RefCell<Vec<Captured>> = const { RefCell::new(Vec::new()) };
}

fn narrow(text: &[u32]) -> String {
    text.iter().filter_map(|unit| char::from_u32(*unit)).collect()
}
fn failure(error: &RuntimeError) -> String {
    narrow(error.diagnostic())
}

#[derive(Clone, Debug, PartialEq)]
struct Wire {
    bytes: Vec<u8>,
    objects: Vec<String>,
    names: Vec<String>,
}
struct Captured {
    wire: Wire,
    snap: Snapshot,
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    snap: Snapshot,
    steps: usize,
}
type Outcome = Result<Step, String>;
#[derive(Clone, Debug)]
struct Trace {
    outcomes: Vec<Outcome>,
    native_steps: usize,
}
impl Trace {
    fn total(&self) -> usize {
        self.outcomes.iter().filter_map(|outcome| outcome.as_ref().ok()).map(|step| step.steps).sum()
    }
}
struct Entry {
    wire: Wire,
    snap: Snapshot,
    source: Option<Trace>,
}
struct Loaded {
    snap: Snapshot,
    resaved: Wire,
    trace: Trace,
}

#[derive(Default)]
struct Phase {
    entries: BTreeMap<String, Entry>,
    own: BTreeMap<String, Loaded>,
    inbound: BTreeMap<String, Loaded>,
    sweep: BTreeMap<(&'static str, i32), Result<Option<usize>, String>>,
    edge: BTreeMap<(&'static str, i32), Trace>,
    guards: BTreeMap<&'static str, Result<Option<i32>, String>>,
    script_sizes: BTreeMap<&'static str, i32>,
    carcass_operand: Option<(Wire, String)>,
    landed_hits: usize,
}

/// Decoded state-stack header: Node, StateNode, probe mask, latent action, compact offset.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stack {
    node: i32,
    state: i32,
    probes: u64,
    latent: i32,
    offset: i32,
}
fn parse(bytes: &[u8]) -> (Stack, usize) {
    let mut at = 0;
    let mut compact = || {
        hp2_core::compact_index::decode(|| -> Result<u8, ()> {
            let byte = *bytes.get(at).ok_or(())?;
            at += 1;
            Ok(byte)
        })
        .expect("compact index in the state stack header")
    };
    let node = compact();
    let state = compact();
    let take = |width: usize, at: &mut usize| {
        let slice = bytes[*at..*at + width].to_vec();
        *at += width;
        slice
    };
    let mut position = at;
    let probes = u64::from_le_bytes(take(8, &mut position).try_into().unwrap());
    let latent = i32::from_le_bytes(take(4, &mut position).try_into().unwrap());
    let mut compact_at = position;
    let offset = hp2_core::compact_index::decode(|| -> Result<u8, ()> {
        let byte = *bytes.get(compact_at).ok_or(())?;
        compact_at += 1;
        Ok(byte)
    })
    .expect("compact state offset");
    (Stack { node, state, probes, latent, offset }, compact_at)
}
fn encode_stack(stack: Stack, rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let compact = |value: i32, out: &mut Vec<u8>| {
        hp2_core::compact_index::encode(value, |byte| -> Result<u8, ()> {
            out.push(byte);
            Ok(byte)
        })
        .unwrap();
    };
    compact(stack.node, &mut out);
    compact(stack.state, &mut out);
    out.extend(stack.probes.to_le_bytes());
    out.extend(stack.latent.to_le_bytes());
    compact(stack.offset, &mut out);
    out.extend_from_slice(rest);
    out
}
fn restack(wire: &Wire, change: impl FnOnce(&mut Stack)) -> Wire {
    let (mut stack, end) = parse(&wire.bytes);
    assert_eq!(
        encode_stack(stack, &wire.bytes[end..]),
        wire.bytes,
        "stack header re-encodes bit-identically"
    );
    change(&mut stack);
    Wire { bytes: encode_stack(stack, &wire.bytes[end..]), ..wire.clone() }
}

#[derive(Clone, Copy)]
struct Harness<'a> {
    access: CoreAccess<'a>,
}

struct Map<'a> {
    harness: Harness<'a>,
    objects: RefCell<Vec<String>>,
    names: RefCell<Vec<String>>,
}
impl ArchiveMapping for Map<'_> {
    fn load_object(&self, index: i32) -> RuntimeResult<*mut UObject> {
        if index == 0 {
            return Ok(ptr::null_mut());
        }
        let key = usize::try_from(index - 1)
            .ok()
            .and_then(|slot| self.objects.borrow().get(slot).cloned())
            .ok_or_else(|| RuntimeError::new("G7 fixture object index is outside the saved table"))?;
        unsafe { self.harness.resolve(&key) }
    }
    fn save_object(&self, object: *mut UObject) -> RuntimeResult<i32> {
        if object.is_null() {
            return Ok(0);
        }
        let key = unsafe { self.harness.key_of(object)? };
        let mut objects = self.objects.borrow_mut();
        let slot = objects.iter().position(|known| *known == key).unwrap_or_else(|| {
            objects.push(key);
            objects.len() - 1
        });
        Ok(slot as i32 + 1)
    }
    fn load_name(&self, local_index: i32) -> RuntimeResult<i32> {
        let name = usize::try_from(local_index)
            .ok()
            .and_then(|slot| self.names.borrow().get(slot).cloned())
            .ok_or_else(|| RuntimeError::new("G7 fixture name index is outside the saved table"))?;
        self.harness.access.intern_str(&name, FindName::Add)
    }
    fn save_name(&self, global_index: i32) -> RuntimeResult<i32> {
        let name = narrow(&self.harness.access.name_text(global_index)?);
        let mut names = self.names.borrow_mut();
        let slot = names.iter().position(|known| *known == name).unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        });
        Ok(slot as i32)
    }
    fn visit_object(&self, _: *mut *mut UObject) -> RuntimeResult<()> {
        Ok(())
    }
    fn visit_name(&self, _: i32) -> RuntimeResult<()> {
        Ok(())
    }
}

impl<'a> Harness<'a> {
    unsafe fn key_of(self, object: *mut UObject) -> RuntimeResult<String> {
        let [world, info, class] = FIXTURE.get();
        Ok(if object == SUBJECT.get() {
            "actor".into()
        } else if object == world {
            "world".into()
        } else if object == info {
            "info".into()
        } else if object == class {
            "class".into()
        } else {
            narrow(&unsafe { self.access.object_full_name(object)? })
        })
    }
    unsafe fn resolve(self, key: &str) -> RuntimeResult<*mut UObject> {
        let [world, info, class] = FIXTURE.get();
        match key {
            "actor" => return Ok(SUBJECT.get()),
            "world" => return Ok(world),
            "info" => return Ok(info),
            "class" => return Ok(class),
            _ => {}
        }
        if NAMES.with_borrow(Option::is_none) {
            let mut index = HashMap::new();
            for slot in 0..self.access.object_count() {
                let object = self.access.object_at(slot);
                // Unnameable objects cannot be saved keys, so they cannot be resolved by one either.
                if let (false, Ok(name)) = (object.is_null(), unsafe { self.access.object_full_name(object) })
                {
                    index.entry(narrow(&name)).or_insert(object as usize);
                }
            }
            NAMES.set(Some(index));
        }
        NAMES
            .with_borrow(|index| {
                index.as_ref().and_then(|index| index.get(key)).map(|address| *address as *mut UObject)
            })
            .ok_or_else(|| {
                RuntimeError::new("G7 fixture cannot resolve a saved object key").with_context(key)
            })
    }
    unsafe fn save(self, actor: *mut UObject) -> RuntimeResult<Wire> {
        let previous = SUBJECT.replace(actor);
        let map = Map { harness: self, objects: RefCell::new(Vec::new()), names: RefCell::new(Vec::new()) };
        let archive = ObjectArchive::saving(FLAGS, &map);
        let result = unsafe { self.access.serialize_object(actor, &archive) };
        let bytes = result.and_then(|()| archive.into_written_bytes());
        SUBJECT.set(previous);
        Ok(Wire { bytes: bytes?, objects: map.objects.into_inner(), names: map.names.into_inner() })
    }
    unsafe fn load(self, actor: *mut UObject, wire: &Wire) -> RuntimeResult<()> {
        let previous = SUBJECT.replace(actor);
        let map = Map {
            harness: self,
            objects: RefCell::new(wire.objects.clone()),
            names: RefCell::new(wire.names.clone()),
        };
        let archive = ObjectArchive::loading(ExportArchive::from_slice(&wire.bytes), FLAGS, &map);
        let result = unsafe { self.access.serialize_object(actor, &archive) };
        SUBJECT.set(previous);
        result
    }
    unsafe fn fresh(self, with_frame: bool) -> RuntimeResult<*mut AActor> {
        let [world, info, class] = FIXTURE.get();
        let actor =
            unsafe { self.access.construct_object(class.cast::<UClass>(), world, 0, 0, ptr::null_mut())? }
                .cast::<AActor>();
        unsafe {
            publish(world.cast::<ULevel>(), info.cast::<ALevelInfo>(), actor);
            (*actor).role = 4;
            if with_frame {
                self.access.initialize_execution(actor.cast())?;
            } else {
                (*actor.cast::<UObject>()).object_flags |= RF_HAS_STACK;
            }
        }
        Ok(actor)
    }
    unsafe fn go(self, actor: *mut UObject, state: &str, label: &str) -> RuntimeResult<()> {
        let before = unsafe { self.access.get_state_name(actor)? };
        let requested = self.access.intern_str(state, FindName::Find)?;
        let label = if label.is_empty() { 0 } else { self.access.intern_str(label, FindName::Add)? };
        unsafe { self.access.goto_state_and_label(actor, requested, label, before) }
    }
    unsafe fn poll(self, actor: *mut UObject, deltas: &[f32]) -> RuntimeResult<()> {
        TARGET.set(actor);
        for delta in deltas {
            unsafe {
                super::process_state(self.access, actor.cast(), *delta)?;
            }
        }
        Ok(())
    }
    unsafe fn drive(self, actor: *mut UObject, deltas: &[f32]) -> Trace {
        TARGET.set(actor);
        COUNTS.set([0; 2]);
        let mut outcomes = Vec::new();
        let mut previous = 0;
        for delta in deltas {
            match unsafe { super::process_state(self.access, actor.cast(), *delta) } {
                Ok(()) => {
                    let counts = COUNTS.get();
                    outcomes.push(Ok(Step {
                        snap: unsafe { snapshot(actor.cast()) },
                        steps: counts[0] + counts[1] - previous,
                    }));
                    previous = counts[0] + counts[1];
                }
                Err(error) => {
                    outcomes.push(Err(failure(&error)));
                    break;
                }
            }
        }
        Trace { outcomes, native_steps: COUNTS.get()[1] }
    }
    unsafe fn position(self, actor: *mut AActor, name: &str) -> RuntimeResult<()> {
        let a = actor.cast::<UObject>();
        let (idle, thrown) = ("stateIdle", "stateBeingThrown");
        unsafe {
            match name {
                "idle_begin" => self.go(a, idle, "")?,
                "idle_sleep_start" => {
                    self.go(a, idle, "")?;
                    self.poll(a, &[0.25])?;
                }
                "idle_sleep_progress" | "idle_sleep_progress_preexisting_frame" => {
                    self.go(a, idle, "")?;
                    self.poll(a, &[0.25; 4])?;
                }
                "idle_stopped" => {
                    self.go(a, idle, "")?;
                    self.poll(a, &[0.25])?;
                    self.poll(a, &[0.5; 8])?;
                }
                "thrown_begin" => self.go(a, thrown, "")?,
                "thrown_sleep_start" => {
                    self.go(a, thrown, "")?;
                    self.poll(a, &[0.25])?;
                }
                "thrown_sleep_progress" => {
                    self.go(a, thrown, "")?;
                    self.poll(a, &[0.25; 5])?;
                }
                "thrown_second_sleep" => {
                    self.go(a, thrown, "")?;
                    self.poll(a, &[0.25, 5.0, 0.25])?;
                }
                "thrown_missing_label_stopped" => {
                    self.go(a, thrown, "")?;
                    self.go(a, thrown, "G7MissingLabel")?;
                }
                "class_stopped" => {
                    self.go(a, thrown, "")?;
                    let before = self.access.get_state_name(a)?;
                    self.access.goto_state_and_label(a, 0, 0, before)?;
                }
                "inherited_patrol_begin" => self.go(a, "patrol", "")?,
                "inherited_patrol_idleloop" => {
                    self.go(a, "patrol", "")?;
                    self.go(a, "patrol", "idleloop")?;
                }
                other => panic!("unknown G7 scenario {other}"),
            }
        }
        Ok(())
    }
}

fn observe(access: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    if let VmObservation::StateBodyStep { object, native, .. } = event
        && object == TARGET.get()
    {
        let mut counts = COUNTS.get();
        counts[usize::from(native)] += 1;
        COUNTS.set(counts);
        if CAPTURE.get() {
            unsafe {
                record(access, object)?;
            }
        }
    }
    Ok(())
}
unsafe fn record(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<()> {
    let wire = unsafe { Harness { access }.save(object)? };
    let snap = unsafe { snapshot(object.cast()) };
    SAVED.with_borrow_mut(|saved| saved.push(Captured { wire, snap }));
    Ok(())
}
unsafe fn capture_pre(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    PRE_HITS.set(PRE_HITS.get() + 1);
    if CAPTURE.get() && object == TARGET.get() {
        unsafe {
            record(access, object)?;
        }
    }
    Ok(if CONSUME.get() { ScriptPreCallDecision::Consume } else { ScriptPreCallDecision::Continue })
}

fn deltas_for(name: &str) -> &'static [f32] {
    if name.starts_with("inherited_") { &DELTAS[..3] } else { &DELTAS }
}
fn with_frame_for(name: &str) -> bool {
    name.ends_with("preexisting_frame")
}

unsafe fn load_into(h: Harness<'_>, wire: &Wire, with_frame: bool, deltas: &[f32]) -> Result<Loaded, String> {
    let actor = unsafe { h.fresh(with_frame) }.map_err(|e| failure(&e))?;
    unsafe { h.load(actor.cast(), wire) }.map_err(|e| failure(&e))?;
    let snap = unsafe { snapshot(actor) };
    let resaved = unsafe { h.save(actor.cast()) }.map_err(|e| failure(&e))?;
    let trace = unsafe { h.drive(actor.cast(), deltas) };
    Ok(Loaded { snap, resaved, trace })
}

unsafe fn poke_code(actor: *mut AActor, offset: Option<usize>) {
    unsafe {
        let frame = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
        let script = (*(*frame).node.cast::<UStruct>()).script;
        (*frame).code = offset.map_or(ptr::null_mut(), |offset| script.data.cast::<u8>().add(offset)).cast();
    }
}
unsafe fn script_size(actor: *mut AActor) -> i32 {
    unsafe {
        (*(*(*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>()).node.cast::<UStruct>()).script.num
    }
}

unsafe fn run_phase(native: bool, inbound: Option<&BTreeMap<String, Wire>>) -> Phase {
    let tag = match (native, inbound.is_some()) {
        (false, false) => "legacy-save-p1-reference",
        (true, _) => "legacy-save-p2-native",
        (false, true) => "legacy-save-p3-reference-reads-native",
    };
    let root = stage(tag);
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
    .expect("owner constructs");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..Default::default()
    });
    NAMES.set(None);
    let h = Harness { access };
    let mut phase = Phase::default();
    unsafe {
        let world = access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("level")
            .cast::<ULevel>();
        let info = access
            .construct_object(
                access.native_class("Engine.LevelInfo").unwrap(),
                world.cast(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("info")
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
            .expect("Basilisk");
        FIXTURE.set([world.cast(), info.cast(), class.cast()]);
        access.set_vm_observer(Some(observe));

        // Positions reached through the production state owner.
        for name in SCENARIOS {
            let actor = h.fresh(true).expect("actor");
            h.position(actor, name).unwrap_or_else(|e| panic!("{name}: {}", failure(&e)));
            let wire = h.save(actor.cast()).unwrap_or_else(|e| panic!("{name}: save {}", failure(&e)));
            let snap = snapshot(actor);
            let source = h.drive(actor.cast(), deltas_for(name));
            phase.entries.insert(name.to_string(), Entry { wire, snap, source: Some(source) });
        }

        // Synchronous reentrant saves at every state-body step boundary.
        for (key, state, _) in STATES {
            let actor = h.fresh(true).expect("actor");
            h.go(actor.cast(), state, "").unwrap();
            TARGET.set(actor.cast());
            SAVED.with_borrow_mut(Vec::clear);
            CAPTURE.set(true);
            let trace = h.drive(actor.cast(), &DELTAS);
            CAPTURE.set(false);
            assert!(trace.outcomes.iter().all(Result::is_ok), "{key}: reentrant-step drive");
            for (index, captured) in SAVED.take().into_iter().enumerate() {
                phase.entries.insert(
                    format!("reentrant_step_{key}/{index:02}"),
                    Entry { wire: captured.wire, snap: captured.snap, source: None },
                );
            }
        }
        // Reentrant save inside a state-local event (Landed) while a native Sleep is latent.
        {
            let actor = h.fresh(true).expect("actor");
            h.go(actor.cast(), "stateBeingThrown", "").unwrap();
            h.poll(actor.cast(), &[0.25]).unwrap();
            let landed = access.intern_str("Landed", FindName::Find).unwrap();
            let function = access.find_object_function_by_name(actor.cast(), landed, false).unwrap();
            assert!(!function.is_null(), "Landed resolves in stateBeingThrown");
            let hook =
                access.install_script_pre_observer("g7-save-landed", &[function], capture_pre).unwrap();
            TARGET.set(actor.cast());
            SAVED.with_borrow_mut(Vec::clear);
            PRE_HITS.set(0);
            CAPTURE.set(true);
            CONSUME.set(true);
            let mut params = [0u8; 64];
            let result = super::execute_event_params(
                access,
                actor.cast(),
                "Landed",
                params.as_mut_ptr().cast(),
                params.len(),
            );
            CAPTURE.set(false);
            CONSUME.set(false);
            drop(hook);
            result.unwrap_or_else(|e| panic!("Landed event: {}", failure(&e)));
            phase.landed_hits = PRE_HITS.get();
            for (index, captured) in SAVED.take().into_iter().enumerate() {
                phase.entries.insert(
                    format!("reentrant_landed_event/{index:02}"),
                    Entry { wire: captured.wire, snap: captured.snap, source: None },
                );
            }
        }
        // Loading this owner's own bytes.
        for (name, entry) in &phase.entries {
            let loaded = load_into(h, &entry.wire, with_frame_for(name), deltas_for(name))
                .unwrap_or_else(|e| panic!("{name}: own reload failed: {e}"));
            phase.own.insert(name.clone(), loaded);
        }
        // Loading the other owner's bytes.
        if let Some(inbound) = inbound {
            for (name, wire) in inbound {
                let loaded = load_into(h, wire, with_frame_for(name), deltas_for(name))
                    .unwrap_or_else(|e| panic!("{name}: foreign reload failed: {e}"));
                phase.inbound.insert(name.clone(), loaded);
            }
        }

        // Offset sweep over every legacy offset an incoming save could carry.
        for (key, state, _) in STATES {
            let scratch = h.fresh(true).expect("actor");
            h.go(scratch.cast(), state, "").unwrap();
            let size = script_size(scratch);
            phase.script_sizes.insert(key, size);
            let sleeping = phase.entries[&format!("{key}_sleep_start")].wire.clone();
            let begin = phase.entries[&format!("{key}_begin")].wire.clone();
            let mut offsets: Vec<i32> = (0..size).collect();
            offsets.extend([size, size + 1, 255, 1000, -2, -100]);
            for offset in offsets {
                let wire = restack(&sleeping, |stack| stack.offset = offset);
                let result = h.fresh(false).and_then(|actor| {
                    h.load(actor.cast(), &wire)?;
                    Ok(snapshot(actor).offset)
                });
                phase.sweep.insert((key, offset), result.map_err(|e| failure(&e)));
            }
            for offset in [0, 8, 14] {
                if key == "idle" && offset == 14 {
                    continue;
                }
                let wire = if offset == 8 {
                    sleeping.clone()
                } else {
                    restack(&begin, |stack| stack.offset = offset)
                };
                if let Ok(loaded) = load_into(h, &wire, false, &DELTAS) {
                    phase.edge.insert((key, offset), loaded.trace);
                }
            }
        }

        // Explicit restacked marker, not a claim that the scenario below executed
        // the warning: retail Carcass.Dead publishes cursor 66 inside a Context
        // header. Historically a fresh VM interpreted 06 00 04 as Jump 1024.
        {
            let basilisk_class = class;
            let carcass_class = access
                .static_load_class(
                    access.native_class("Engine.Actor").unwrap(),
                    ptr::null_mut(),
                    &wide("Engine.Carcass"),
                    1,
                )
                .expect("Carcass");
            FIXTURE.set([world.cast(), info.cast(), carcass_class.cast()]);
            let source = h.fresh(true).expect("Carcass actor");
            h.go(source.cast(), "Dead", "").expect("Carcass Dead state");
            assert_eq!(script_size(source), 128, "retail Carcass.Dead script size");
            let frame = (*source.cast::<UObject>()).state_frame.cast::<FStateFrame>();
            let script = (*(*frame).node.cast::<UStruct>()).script;
            let bytes = std::slice::from_raw_parts(script.data.cast::<u8>(), script.num as usize);
            assert_eq!(&bytes[66..69], &[0x06, 0x00, 0x04], "retail Context header cursor");
            let original = h.save(source.cast()).expect("Carcass state save");
            let wire = restack(&original, |stack| stack.offset = 66);
            assert_eq!(parse(&wire.bytes).0.offset, 66, "serialized marker retains the raw cursor");
            let restored = h.fresh(false).expect("Carcass reload actor");
            TARGET.set(restored.cast());
            COUNTS.set([0; 2]);
            let error = h.load(restored.cast(), &wire).expect_err("operand cursor must fail during load");
            assert_eq!(COUNTS.get(), [0, 0], "operand cursor rejected before either backend executes");
            phase.carcass_operand = Some((wire, failure(&error)));
            FIXTURE.set([world.cast(), info.cast(), basilisk_class.cast()]);
        }

        // Save-time marker guard on an otherwise-valid frame.
        {
            let actor = h.fresh(true).expect("actor");
            h.position(actor, "idle_begin").unwrap();
            let original = h.save(actor.cast()).unwrap();
            poke_code(actor, Some(3));
            let saved = h.save(actor.cast()).map(|wire| parse(&wire.bytes).0.offset).map_err(|e| failure(&e));
            phase.guards.insert("idle_begin_code_poked_to_3", saved.map(Some));
            poke_code(actor, Some(0));
            assert_eq!(h.save(actor.cast()).unwrap(), original, "restored marker saves the original bytes");
            let actor = h.fresh(true).expect("actor");
            h.position(actor, "idle_stopped").unwrap();
            let original = h.save(actor.cast()).unwrap();
            poke_code(actor, Some(8));
            let saved = h.save(actor.cast()).map(|wire| parse(&wire.bytes).0.offset).map_err(|e| failure(&e));
            phase.guards.insert("idle_stopped_code_poked_to_8", saved.map(Some));
            poke_code(actor, None);
            assert_eq!(
                h.save(actor.cast()).unwrap(),
                original,
                "restored stopped frame saves the original bytes"
            );
        }
        access.set_vm_observer(None);
    }
    owner.shutdown().expect("owner shuts down");
    phase
}

fn descriptor(row: i32) -> &'static hp2_core::script_state_binding::StateBindingDescriptor {
    hp2_script_aot::STATE_BINDINGS
        .iter()
        .find(|d| d.export_index == row)
        .expect("catalog descriptor for the retail state")
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_state_receiver_abi_rejects_before_native_resume() {
    use hp2_core::{script_binding::ScriptFieldDescriptor, script_state_binding::StateBindingDescriptor};
    use std::sync::LazyLock;
    static FIELDS: LazyLock<[[ScriptFieldDescriptor; 1]; 3]> = LazyLock::new(|| {
        let valid = crate::compiled_script::generated_accessors::FIELD_ENGINE_ACTOR_BSTATIC_9E49DC658772;
        let mut bad_offset = valid;
        bad_offset.offset += 4;
        let unrelated =
            crate::compiled_script::generated_accessors::FIELD_EDITOR_EDITORENGINE_C_ACTORWIRE_499437F4069C;
        [[valid], [bad_offset], [unrelated]]
    });
    static BINDINGS: LazyLock<[[StateBindingDescriptor; 1]; 3]> = LazyLock::new(|| {
        std::array::from_fn(|index| {
            let mut binding = *descriptor(13070);
            binding.receiver_fields = &FIELDS[index];
            [binding]
        })
    });
    for (index, mode) in ["inherited", "bad_offset", "unrelated"].into_iter().enumerate() {
        let root = stage(&format!("receiver-abi-{mode}"));
        let options = CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        };
        let owner =
            unsafe { crate::EngineOwner::new_for_script_reference(options) }.expect("reference owner");
        let access = owner.access();
        access.set_process_mode(CoreProcessMode {
            is_client: true,
            is_server: true,
            is_scriptable: true,
            ..Default::default()
        });
        NAMES.set(None);
        let h = Harness { access };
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
            FIXTURE.set([world.cast(), info.cast(), class.cast()]);

            // Capture a genuinely stopped original state before installing the fixture catalog.
            let stopped = h.fresh(true).unwrap();
            h.position(stopped, "idle_stopped").unwrap();
            let wire = h.save(stopped.cast()).unwrap();
            assert_eq!(snapshot(stopped).offset, None);

            access.install_compiled_states(&BINDINGS[index]).unwrap();

            let actor = h.fresh(true).unwrap();
            TARGET.set(actor.cast());
            COUNTS.set([0; 2]);
            access.set_vm_observer(Some(observe));
            let result = h.go(actor.cast(), "stateIdle", "");
            if mode == "inherited" {
                result.expect("inherited Actor field is in the named state's declaring ancestry");
                h.poll(actor.cast(), &[0.25]).expect("validated native state executes");
                assert!(COUNTS.get()[1] > 0, "validated state selected a native body");
                let restored = h.fresh(false).unwrap();
                h.load(restored.cast(), &wire).expect("valid stopped state binds");
            } else {
                let expected = if mode == "bad_offset" {
                    "compiled script field signature mismatch"
                } else {
                    "compiled script receiver field is not in declaring ancestry"
                };
                assert!(
                    failure(&result.expect_err("invalid receiver must reject admission")).contains(expected)
                );
                assert_eq!(COUNTS.get()[1], 0, "rejected state never executes a native body");
                let restored = h.fresh(false).unwrap();
                let error =
                    h.load(restored.cast(), &wire).expect_err("stopped state must validate receiver ABI");
                assert!(failure(&error).contains(expected), "stopped state error: {}", failure(&error));
            }
            access.set_vm_observer(None);
        }
        owner.shutdown().expect("owner shuts down");
    }
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_state_legacy_save_contracts() {
    let (p1, p2, p3);
    let vm_wires: BTreeMap<String, Wire>;
    let native_wires: BTreeMap<String, Wire>;
    unsafe {
        p1 = run_phase(false, None);
        vm_wires = p1.entries.iter().map(|(k, e)| (k.clone(), e.wire.clone())).collect();
        p2 = run_phase(true, Some(&vm_wires));
        native_wires = p2.entries.iter().map(|(k, e)| (k.clone(), e.wire.clone())).collect();
        p3 = run_phase(false, Some(&native_wires));
    }

    // Every reentrant position must be identical for both owners.
    for (name, native_entry) in &p2.entries {
        let vm_entry = p1
            .entries
            .get(name)
            .unwrap_or_else(|| panic!("native phase published an unknown save position {name}"));
        assert_eq!(
            native_entry.wire, vm_entry.wire,
            "{name}: VM-written and native-written stack bytes differ"
        );
        assert_eq!(native_entry.snap, vm_entry.snap, "{name}: published position differs");
    }
    for (name, vm_entry) in &p1.entries {
        assert!(
            p2.entries.contains_key(name),
            "{name}: native owner lacks a VM-observable position {vm_entry:?}",
            vm_entry = vm_entry.snap
        );
    }
    assert_eq!(p1.landed_hits, 1, "Landed hook hit count in the VM");
    assert_eq!(p2.landed_hits, 1, "Landed hook hit count natively");

    // Decoded wire matches the published runtime position.
    for (name, entry) in &p1.entries {
        let (stack, _) = parse(&entry.wire.bytes);
        assert_eq!(
            stack.offset,
            entry.snap.offset.map_or(-1, |offset| offset as i32),
            "{name}: compact offset"
        );
        assert_eq!(stack.latent, entry.snap.latent, "{name}: latent action");
        assert_eq!(stack.probes, entry.snap.probes, "{name}: probe mask");
    }

    // Reload fidelity and no duplicate/restarted effects.
    for (phase, label) in [(&p1, "VM"), (&p2, "native"), (&p3, "VM-read-native")] {
        for (name, loaded) in &phase.own {
            let entry = &phase.entries[name];
            assert_eq!(loaded.snap, entry.snap, "{label} {name}: reloaded position");
            assert_eq!(loaded.resaved, entry.wire, "{label} {name}: reload then save changes the bytes");
            if let Some(source_trace) = &entry.source {
                assert_eq!(
                    loaded.trace.outcomes, source_trace.outcomes,
                    "{label} {name}: reload differs from continuing the source"
                );
            }
        }
    }
    for (phase, label, from) in [(&p2, "native<-VM", &p1), (&p3, "VM<-native", &p2)] {
        for (name, loaded) in &phase.inbound {
            let origin = &from.entries[name];
            assert_eq!(loaded.snap, origin.snap, "{label} {name}: foreign reloaded position");
            assert_eq!(
                loaded.resaved, origin.wire,
                "{label} {name}: foreign reload then save changes the bytes"
            );
            assert_eq!(loaded.trace.outcomes, p1.own[name].trace.outcomes, "{label} {name}: resumed effects");
        }
        assert_eq!(phase.inbound.len(), from.entries.len(), "{label}: every save position was reloaded");
    }
    for (name, loaded) in &p2.own {
        assert_eq!(
            loaded.trace.outcomes, p1.own[name].trace.outcomes,
            "{name}: native own reload resumes like the VM"
        );
    }

    // Both backends reject operand data; valid instruction boundaries are
    // checked against the production native catalog.
    for (key, state, row) in STATES {
        let resumes: Vec<i32> = descriptor(row).resumes.iter().map(|resume| resume.legacy_offset).collect();
        let size = p1.script_sizes[key];
        assert_eq!(size, descriptor(row).script_size, "{state}: loaded script size");
        let mut rejected_operands = 0;
        for ((phase_key, offset), vm) in p1.sweep.iter().filter(|((k, _), _)| *k == key) {
            let _ = phase_key;
            let native = &p2.sweep[&(key, *offset)];
            assert_eq!(vm, &p3.sweep[&(key, *offset)], "{state} {offset}: VM reference is not repeatable");
            if *offset < 0 || *offset >= size {
                let message = vm.as_ref().expect_err("out-of-range offset must fail in the reference");
                assert!(
                    message.contains("State frame script offset mismatch"),
                    "{state} {offset}: {message}"
                );
                assert_eq!(native, vm, "{state} {offset}: native out-of-range failure differs");
            } else {
                match vm {
                    Err(message) => {
                        assert!(
                            message.contains("State frame resume points inside script operand data"),
                            "{state} {offset}: {message}"
                        );
                        assert_eq!(native, vm, "{state} {offset}: operand rejection differs");
                        rejected_operands += 1;
                    }
                    Ok(position) => {
                        assert_eq!(
                            *position,
                            Some(*offset as usize),
                            "{state} {offset}: reference preserves valid offset"
                        );
                        if resumes.contains(offset) {
                            assert_eq!(native, vm, "{state} {offset}: native catalog resume");
                        } else {
                            let message = native
                                .as_ref()
                                .expect_err("unmapped instruction boundary must fail natively");
                            assert!(
                                message.contains("no accepted semantic resume"),
                                "{state} {offset}: {message}"
                            );
                        }
                    }
                }
            }
        }
        assert!(rejected_operands > 0, "{state}: sweep must exercise operand-data rejection");
        for offset in [0, 8, 14].into_iter().filter(|offset| !(key == "idle" && *offset == 14)) {
            let native = p2
                .edge
                .get(&(key, offset))
                .unwrap_or_else(|| panic!("{state} {offset}: native resume did not load"));
            let vm = &p1.edge[&(key, offset)];
            assert_eq!(
                native.outcomes, vm.outcomes,
                "{state} {offset}: native resume differs from VM resume"
            );
            assert_eq!(
                p3.edge[&(key, offset)].outcomes,
                vm.outcomes,
                "{state} {offset}: VM reference not repeatable"
            );
            assert_eq!(native.native_steps, native.total(), "{state} {offset}: native resume ran natively");
        }
        assert_eq!(p2.edge.keys().filter(|(k, _)| *k == key).count(), if key == "idle" { 2 } else { 3 });
    }

    // This explicitly restacked real retail save is byte-identical for both
    // owners and rejected at load.
    let carcass = p1.carcass_operand.as_ref().expect("VM Carcass marker");
    for (label, phase) in [("native", &p2), ("VM repeat", &p3)] {
        let other = phase.carcass_operand.as_ref().expect("Carcass marker");
        assert_eq!(other, carcass, "{label}: same raw wire and operand rejection");
    }
    assert!(
        carcass.1.contains("State frame resume points inside script operand data"),
        "Carcass cursor 66: {}",
        carcass.1
    );
    assert!(
        carcass.1.contains("original offset 66"),
        "Carcass error must report the unrounded marker: {}",
        carcass.1
    );

    // Marker guard.
    for phase in [&p1, &p3] {
        assert_eq!(phase.guards["idle_begin_code_poked_to_3"], Ok(Some(3)));
        assert_eq!(phase.guards["idle_stopped_code_poked_to_8"], Ok(Some(8)));
    }
    let desynced =
        p2.guards["idle_begin_code_poked_to_3"].as_ref().expect_err("native desynced marker must not save");
    assert!(desynced.contains("differs from its published resume marker"), "{desynced}");
    let orphan = p2.guards["idle_stopped_code_poked_to_8"]
        .as_ref()
        .expect_err("native stopped frame with code must not save");
    assert!(orphan.contains("without a published resume marker"), "{orphan}");

    // Machine-readable observed inventory.
    let mut json = String::from("{\n  \"phases\": {\n");
    for (index, (label, phase)) in
        [("vm_reference", &p1), ("native", &p2), ("vm_reference_reads_native", &p3)].into_iter().enumerate()
    {
        let _ = writeln!(json, "    {label:?}: {{\n      \"landed_hook_hits\": {},", phase.landed_hits);
        json.push_str("      \"positions\": {\n");
        let positions: Vec<String> = phase.entries.iter().map(|(name, entry)| {
            let (stack, _) = parse(&entry.wire.bytes);
            format!("        {name:?}: {{\"node_row\": {}, \"state_row\": {}, \"offset\": {}, \"latent\": {}, \"probes\": {}, \"sleep_bits\": {}}}",
                entry.snap.node_row, entry.snap.state_row, stack.offset, stack.latent, stack.probes, entry.snap.sleep_bits)
        }).collect();
        json.push_str(&positions.join(",\n"));
        json.push_str("\n      },\n      \"offset_sweep\": {\n");
        let sweep: Vec<String> = phase
            .sweep
            .iter()
            .map(|((key, offset), result)| match result {
                Ok(accepted) => format!(
                    "        \"{key}/{offset}\": {{\"accepted\": true, \"offset\": {}}}",
                    accepted.map_or(-1, |o| o as i64)
                ),
                Err(message) => {
                    format!("        \"{key}/{offset}\": {{\"accepted\": false, \"error\": {message:?}}}")
                }
            })
            .collect();
        json.push_str(&sweep.join(",\n"));
        json.push_str("\n      },\n      \"marker_guard\": {\n");
        let guards: Vec<String> = phase
            .guards
            .iter()
            .map(|(name, result)| match result {
                Ok(offset) => {
                    format!("        {name:?}: {{\"saved\": true, \"offset\": {}}}", offset.unwrap_or(-1))
                }
                Err(message) => format!("        {name:?}: {{\"saved\": false, \"error\": {message:?}}}"),
            })
            .collect();
        json.push_str(&guards.join(",\n"));
        let _ = writeln!(json, "\n      }}\n    }}{}", if index == 2 { "" } else { "," });
    }
    json.push_str("  },\n  \"catalog\": [\n");
    let catalog: Vec<String> = STATES.iter().map(|(key, state, row)| {
        let d = descriptor(*row);
        let resumes: Vec<String> = d.resumes.iter().map(|r| format!("{{\"name\": {:?}, \"legacy_offset\": {}}}", r.name, r.legacy_offset)).collect();
        format!("    {{\"key\": {key:?}, \"state\": {state:?}, \"identity\": {:?}, \"export_index\": {row}, \"script_size\": {}, \"label_table_offset\": {}, \"probe_mask\": {}, \"resumes\": [{}]}}",
            d.identity, d.script_size, d.label_table_offset, d.probe_mask, resumes.join(", "))
    }).collect();
    json.push_str(&catalog.join(",\n"));
    json.push_str("\n  ]\n}\n");
    let artifacts =
        std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    fs::write(artifacts.join("save-position-inventory-observed.json"), json)
        .expect("write observed inventory");
}
