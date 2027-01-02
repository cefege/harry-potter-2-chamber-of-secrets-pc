//! One (binding, seed) case: staged inputs, one call, a full observable record.
use std::{
    collections::{HashMap, HashSet},
    ptr,
    rc::Rc,
    time::Instant,
};

use hp2_abi::engine::generated::{AActor, UClass, UFunction, UObject};
use hp2_core::{
    script_binding::ScriptBindingDescriptor,
    script_call::{CallStorage, NativeCall, OutDestination},
};

use crate::{
    reflect::{self, CPF_OUT_PARM, Digest, Fields, FuncLayout, Labels, Prop},
    synth::{self, ObjectSource, Rng, Style, Synth},
    world::{self, Coverage, REFLECT, World, wide},
};

const CPF_OPTIONAL_PARM: u32 = 0x10;

/// Concrete frozen descendants for abstract declaring classes: the audited table
/// retained with the authored-empty qualification, so the receiver is the same one
/// that qualification used. Classes absent here fall back to a generic scan.
fn preferred_receiver(class: &str) -> Option<&'static str> {
    match class {
        "Engine.Actor" => Some("Engine.AnimChannel"),
        "Engine.Decoration" => Some("Engine.Carcass"),
        "Engine.HUD" => Some("HGame.baseHUD"),
        "Engine.Inventory" | "Engine.Weapon" => Some("HGame.HWeapon"),
        "Engine.Pawn" => Some("Engine.PlayerPawn"),
        "Engine.Projectile" => Some("Engine.Fragment"),
        "HGame.StatusGroup" => Some("HGame.StatusGroupHealth"),
        "HGame.WizardCardIcon" => Some("HGame.WCAgrippa"),
        _ => None,
    }
}

pub unsafe fn load_class(world: &World, name: &str) -> Result<*mut UClass, String> {
    let access = world.access();
    let class = unsafe {
        access.static_load_class(
            access.native_class("Object").map_err(|e| e.to_string())?,
            ptr::null_mut(),
            &wide(name),
            1,
        )
    }
    .map_err(|error| format!("load class {name}: {error}"))?;
    if class.is_null() { Err(format!("class {name} not found")) } else { Ok(class) }
}

fn is_child(class: *mut UClass, of: *mut UClass) -> bool {
    of.is_null() || unsafe { hp2_core::object_model::is_child_of(class.cast(), of.cast()) }
}
fn is_abstract(class: *mut UClass) -> bool {
    unsafe { (*class).class_flags & 1 != 0 }
}

fn depth(class: *mut UClass) -> usize {
    let mut depth = 0;
    let mut at = class;
    while !at.is_null() {
        depth += 1;
        at = unsafe { (*at).super_field }.cast();
    }
    depth
}

/// Shallowest loaded non-abstract descendant of `class` (ties by canonical path).
pub unsafe fn concrete_descendant(world: &World, class: *mut UClass) -> Option<*mut UClass> {
    let access = world.access();
    let class_class = access.native_class("Core.Class").ok()?;
    let mut best: Option<(usize, String, *mut UClass)> = None;
    for index in 0..access.object_count() {
        let object = access.object_at(index);
        if object.is_null() || unsafe { (*object).class }.cast::<UClass>() != class_class {
            continue;
        }
        let candidate = object.cast::<UClass>();
        if is_abstract(candidate) || !is_child(candidate, class) {
            continue;
        }
        let path = reflect::text(&unsafe { access.object_path_text(object) }.ok()?);
        let key = (depth(candidate), path, candidate);
        if best.as_ref().is_none_or(|current| (key.0, &key.1) < (current.0, &current.1)) {
            best = Some(key);
        }
    }
    best.map(|(_, _, class)| class)
}

pub struct Prepared {
    pub binding: &'static ScriptBindingDescriptor,
    pub class: *mut UClass,
    pub function: *mut UFunction,
    pub receiver_class: *mut UClass,
    pub is_actor: bool,
    pub layout: Rc<FuncLayout>,
    /// Reflected properties named by the descriptor's `receiver_fields`.
    pub receiver_props: Vec<Prop>,
    /// Receiver fields named by the binding's branch conditions (coverage map), which the
    /// mutation seeds overwrite; non-descriptor fields only when scalar.
    pub focus_receiver: Vec<Prop>,
    /// Indices of parameters named by the branch conditions.
    pub focus_params: Vec<usize>,
    pub notes: Vec<String>,
}

fn scalar_only(prop: &Prop) -> bool {
    match &prop.kind {
        reflect::Kind::Byte
        | reflect::Kind::Int
        | reflect::Kind::Float
        | reflect::Kind::Bool(_)
        | reflect::Kind::Name => true,
        reflect::Kind::Fixed(inner, _) => scalar_only(inner),
        reflect::Kind::Struct(members) => members.iter().all(scalar_only),
        _ => false,
    }
}

fn without_dynamic(prop: &Prop) -> bool {
    match &prop.kind {
        reflect::Kind::Dyn(_) | reflect::Kind::Opaque(_) => false,
        reflect::Kind::Fixed(inner, _) => without_dynamic(inner),
        reflect::Kind::Struct(members) => members.iter().all(without_dynamic),
        _ => true,
    }
}

/// The declaring class of `Pkg.Class[.State].Function`.
pub fn declaring_class(identity: &str) -> String {
    let mut parts = identity.split('.');
    format!("{}.{}", parts.next().unwrap_or(""), parts.next().unwrap_or(""))
}

/// Resolve a declaration through its actual class and optional state outer.
unsafe fn exact_function(
    world: &World,
    class: *mut UClass,
    identity: &str,
) -> Result<*mut UFunction, String> {
    let access = world.access();
    let parts: Vec<&str> = identity.split('.').collect();
    if parts.len() != 3 && parts.len() != 4 {
        return Err(format!("invalid function identity {identity}"));
    }
    let class_path =
        reflect::text(&unsafe { access.object_path_text(class.cast()) }.map_err(|e| e.to_string())?);
    if !class_path.eq_ignore_ascii_case(&format!("{}.{}", parts[0], parts[1])) {
        return Err(format!("declaring class {class_path} does not match {identity}"));
    }
    let mut outer = class.cast::<UObject>();
    if parts.len() == 4 {
        let state_class = access.native_class("State").map_err(|e| e.to_string())?;
        let name =
            access.intern_str(parts[2], hp2_core::name_owner::FindName::Find).map_err(|e| e.to_string())?;
        outer = unsafe { access.find_object(state_class, outer, name, false) };
        if outer.is_null() {
            return Err(format!("state owner not found for {identity}"));
        }
    }
    let function_class = access.native_class("Function").map_err(|e| e.to_string())?;
    let name = access
        .intern_str(parts[parts.len() - 1], hp2_core::name_owner::FindName::Find)
        .map_err(|e| e.to_string())?;
    let function = unsafe { access.find_object(function_class, outer, name, false) }.cast::<UFunction>();
    if function.is_null() {
        return Err(format!("function declaration not found for {identity}"));
    }
    let actual = unsafe { hp2_core::script_binding::function_identity(access, function) }
        .map_err(|e| e.to_string())?;
    if !actual.eq_ignore_ascii_case(identity) {
        return Err(format!("resolved function {actual} does not match {identity}"));
    }
    Ok(function)
}

/// Resolves the canonical class/function/receiver for a binding, or says why not.
pub unsafe fn prepare(world: &World, binding: &'static ScriptBindingDescriptor) -> Result<Prepared, String> {
    let access = world.access();
    let class_name = declaring_class(binding.identity);
    let class = unsafe { load_class(world, &class_name)? };
    let function = unsafe { exact_function(world, class, binding.identity) }
        .unwrap_or_else(|error| panic!("exact binding resolution failed: {error}"));
    let actor_class = access.native_class("Engine.Actor").map_err(|e| e.to_string())?;
    let is_actor = is_child(class, actor_class);
    let mut notes = Vec::new();
    let mut receiver_class = class;
    if is_actor && is_abstract(class) {
        let preferred = preferred_receiver(&class_name);
        let concrete = match preferred {
            Some(name) => {
                Some(unsafe { load_class(world, name)? }).filter(|c| !is_abstract(*c) && is_child(*c, class))
            }
            None => unsafe { concrete_descendant(world, class) },
        };
        receiver_class = concrete.ok_or_else(|| {
            format!("no non-abstract frozen Actor descendant of abstract {class_name} exists")
        })?;
        notes.push(format!(
            "abstract receiver replaced by concrete descendant {}",
            Labels::new(access).label(receiver_class.cast())
        ));
    }
    assert!(is_child(receiver_class, class), "receiver class is not a descendant of {}", binding.identity);
    let layout = REFLECT.with(|reflect| unsafe { reflect.borrow_mut().function_layout(access, function) });
    let props =
        REFLECT.with(|reflect| unsafe { reflect.borrow_mut().struct_props(access, receiver_class.cast()) });
    let mut receiver_props = Vec::new();
    for field in binding.receiver_fields {
        // Offsets below the UObject header size belong to the header, never reflected fields.
        let name = field.identity.rsplit('.').next().unwrap_or("");
        if field.offset < 72 {
            continue;
        }
        match props.iter().find(|prop| prop.name == name && prop.offset == field.offset) {
            Some(prop) => receiver_props.push(prop.clone()),
            None => {
                return Err(format!(
                    "receiver field {} is not at offset {} on {}",
                    field.identity,
                    field.offset,
                    Labels::new(access).label(receiver_class.cast())
                ));
            }
        }
    }
    let mut kinds = std::collections::BTreeMap::new();
    for prop in layout.params.iter().chain(layout.ret.iter()).chain(receiver_props.iter()) {
        synth::census(prop, &mut kinds);
    }
    notes.push(format!(
        "kinds: {}",
        kinds.iter().map(|(k, n)| format!("{k}={n}")).collect::<Vec<_>>().join(" ")
    ));
    let (mut focus_receiver, mut focus_params) = (Vec::new(), Vec::new());
    if let Some(unit) = crate::coverage::map().and_then(|map| map.units.get(binding.identity)) {
        let wanted: std::collections::BTreeSet<&str> =
            unit.arms.iter().flat_map(|arm| arm.focus.iter().map(String::as_str)).collect();
        for prop in props.iter() {
            let named = wanted
                .iter()
                .any(|w| w.strip_prefix("f:").is_some_and(|n| n.eq_ignore_ascii_case(&prop.name)));
            let declared = receiver_props.iter().any(|r| r.name == prop.name && r.offset == prop.offset);
            if named
                && prop.offset >= 72
                && (if declared { without_dynamic(prop) } else { scalar_only(prop) })
                && !focus_receiver.iter().any(|p: &Prop| p.offset == prop.offset && p.name == prop.name)
            {
                focus_receiver.push(prop.clone());
            }
        }
        for (index, param) in layout.params.iter().enumerate() {
            if without_dynamic(param)
                && wanted
                    .iter()
                    .any(|w| w.strip_prefix("l:").is_some_and(|n| n.eq_ignore_ascii_case(&param.name)))
            {
                focus_params.push(index);
            }
        }
    }
    Ok(Prepared {
        binding,
        class,
        function,
        receiver_class,
        is_actor,
        layout,
        receiver_props,
        focus_receiver,
        focus_params,
        notes,
    })
}

struct Buffer(Vec<u128>);
impl Buffer {
    fn new(size: usize) -> Self {
        Self(vec![0; size / 16 + 2])
    }
    fn address(&mut self) -> *mut u8 {
        self.0.as_mut_ptr().cast()
    }
}

struct CaseObjects<'w> {
    world: &'w World,
    receiver: *mut UObject,
    natural: bool,
    cache: HashMap<usize, *mut UObject>,
    spawn_notes: Vec<String>,
}

impl CaseObjects<'_> {
    fn assignable(&self, object: *mut UObject, class: *mut UClass) -> bool {
        !object.is_null() && is_child(unsafe { (*object).class }.cast(), class)
    }
    fn instance_of(&mut self, class: *mut UClass) -> *mut UObject {
        if let Some(found) = self.cache.get(&(class as usize)) {
            return *found;
        }
        let access = self.world.access();
        let mut spawned = ptr::null_mut();
        let actor_class = access.native_class("Engine.Actor").expect("Actor class");
        if is_child(class, actor_class) && !class.is_null() {
            let concrete = if is_abstract(class) {
                unsafe { concrete_descendant(self.world, class) }
            } else {
                Some(class)
            };
            match concrete {
                Some(concrete) => match unsafe { self.world.spawn(concrete) } {
                    Ok(actor) => spawned = actor.cast(),
                    Err(error) => self.spawn_notes.push(format!("argument actor spawn failed: {error}")),
                },
                None => self.spawn_notes.push("no concrete descendant for an object argument".into()),
            }
        }
        self.cache.insert(class as usize, spawned);
        spawned
    }
}

impl ObjectSource for CaseObjects<'_> {
    fn object_for(&mut self, class: *mut UClass, rng: &mut Rng) -> *mut UObject {
        let roll = if self.natural { 3 } else { rng.below(5) };
        let receiver = self.receiver;
        let info = self.world.info.cast::<UObject>();
        match roll {
            0 => ptr::null_mut(),
            1 => {
                if self.assignable(receiver, class) {
                    receiver
                } else {
                    ptr::null_mut()
                }
            }
            2 if self.assignable(info, class) => info,
            _ => {
                let instance = self.instance_of(class);
                if !instance.is_null() {
                    instance
                } else if self.assignable(receiver, class) {
                    receiver
                } else {
                    ptr::null_mut()
                }
            }
        }
    }
    fn class_for(&mut self, meta: *mut UClass, rng: &mut Rng) -> *mut UObject {
        let roll = if self.natural { 1 } else { rng.below(3) };
        let own = unsafe { (*self.receiver).class }.cast::<UClass>();
        match roll {
            0 => ptr::null_mut(),
            2 if is_child(own, meta) => own.cast(),
            _ => meta.cast(),
        }
    }
}

pub struct CaseOutcome {
    /// The target body was entered (by whichever backend the mode selects).
    pub entered: bool,
    pub backend: [u32; 2],
    pub fields: Fields,
    pub micros: u128,
    pub seed: u32,
    /// Root statements/branch edges of the target's VM body (reference mode only; else empty).
    pub coverage: Coverage,
}

/// Which seeds route through `execute_script_function` instead of `execute_event`. A mutation
/// seed takes its base seed's route.
pub fn script_route(seed: u32) -> bool {
    let base = synth::base_seed(seed);
    base >= 3 && base % 2 == 1
}

unsafe fn snapshot(
    world: &World,
    digest: &mut Digest<'_, '_, '_>,
    receiver: *mut UObject,
    receiver_is_actor: bool,
    out: &mut Fields,
    section: &str,
) {
    if !receiver_is_actor {
        unsafe { digest.object(out, &format!("{section}.receiver"), receiver) };
    }
    for actor in world.actors() {
        let label = digest.labels.label(actor);
        if reflect::actor_deleted(actor) {
            out.push((format!("{section}.actor {label}"), "deleted".into()));
            continue;
        }
        unsafe { digest.object(out, &format!("{section}.actor {label}"), actor) };
    }
}

pub unsafe fn run_case(world: &World, prepared: &Prepared, seed: u32) -> CaseOutcome {
    let started = Instant::now();
    let mut outcome = unsafe { run_case_inner(world, prepared, seed) };
    outcome.micros = started.elapsed().as_micros();
    outcome.seed = seed;
    outcome
}

fn harness_failure(message: String) -> CaseOutcome {
    CaseOutcome {
        entered: false,
        backend: [0; 2],
        fields: vec![("harness".into(), message)],
        micros: 0,
        seed: 0,
        coverage: Coverage::default(),
    }
}

unsafe fn run_case_inner(world: &World, prepared: &Prepared, seed: u32) -> CaseOutcome {
    let access = world.access();
    let binding = prepared.binding;
    let bseed = synth::base_seed(seed);
    let style = Style::for_seed(bseed);
    let initial: HashSet<usize> = world.actors().into_iter().map(|a| a as usize).collect();

    // Receiver, constructed with begin-play off (as the gameplay fixture does) and
    // initialized to a live state frame with it on.
    world.set_begun_play(false);
    let mut setup = Vec::new();
    world::recorder_reset();
    let receiver: *mut UObject = if prepared.is_actor {
        match unsafe { world.spawn(prepared.receiver_class) } {
            Ok(actor) => actor.cast(),
            Err(error) => {
                return harness_failure(format!(
                    "receiver spawn failed: {error}; engine log: {:?}",
                    world::recorder_take().logs
                ));
            }
        }
    } else {
        let constructed = unsafe {
            access.construct_object(
                prepared.receiver_class,
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
        };
        match constructed {
            Ok(object) if !object.is_null() => object,
            other => {
                setup.push(format!(
                    "receiver is the class default object ({}); receiver fields are not mutated",
                    world::scrub_addresses(&other.err().map_or("null".into(), |e| e.to_string()))
                ));
                match unsafe { access.default_object(prepared.receiver_class) } {
                    Ok(object) => object,
                    Err(error) => return harness_failure(format!("no receiver: {error}")),
                }
            }
        }
    };
    let receiver_is_default = !prepared.is_actor
        && unsafe { access.default_object(prepared.receiver_class) }.is_ok_and(|d| d == receiver);
    if prepared.is_actor {
        world.set_begun_play(true);
        match unsafe { access.initialize_execution(receiver) } {
            Ok(_) => {}
            Err(error) => setup.push(format!("initialize_execution: {error}")),
        }
        match unsafe { access.execute_named_event(receiver, "SetInitialState") } {
            Ok(_) => {}
            Err(error) => setup.push(format!("SetInitialState: {error}")),
        }
        // State-scoped functions (`Pkg.Class.State.Function`) are only admitted while the receiver
        // is in that state. Default: the real `GotoState` path (EndState/BeginState run, identically
        // in both modes). `HP2_DIFF_STATE_ENTRY=publish` instead publishes the declaring state as
        // the active node with no state events (the pre-fix workaround for the TraceActors abort).
        if binding.identity.split('.').count() == 4 {
            let state = unsafe { (*prepared.function.cast::<UObject>()).outer }.cast::<UObject>();
            let frame = unsafe { (*receiver).state_frame }.cast::<hp2_abi::engine::generated::FStateFrame>();
            if frame.is_null() || state.is_null() {
                setup.push("state-scoped function: receiver has no state frame".to_string());
            } else if std::env::var("HP2_DIFF_STATE_ENTRY").is_ok_and(|v| v == "publish") {
                unsafe {
                    (*frame).node = state.cast();
                    (*frame).state_node = state.cast();
                }
            } else {
                let requested = i32::from_ne_bytes(unsafe { (*state).name });
                let current = unsafe { (*frame).state_node }.cast::<UObject>();
                let current_name =
                    if current.is_null() { 0 } else { i32::from_ne_bytes(unsafe { (*current).name }) };
                if let Err(error) =
                    unsafe { access.goto_state_and_label(receiver, requested, 0, current_name) }
                {
                    setup.push(format!("GotoState: {}", world::scrub_addresses(&error.to_string())));
                }
            }
        }
        world.set_begun_play(false);
    }

    // Deterministic inputs.
    let rng_seed = synth::case_seed(binding.identity, bseed);
    let mut names = Vec::new();
    for name in ["Actor", "None", "Begin", "Idle", "Touch", "Trigger", "SliceTargetZero"] {
        names.push(access.intern_str(name, hp2_core::name_owner::FindName::Add).expect("pool name"));
    }
    names.push(i32::from_ne_bytes(unsafe { (*receiver).name }));
    let separate_result = bseed & 1 == 1 && prepared.layout.ret.is_some();
    let seed_return = bseed & 2 != 0;
    let parms_size = usize::from(binding.signature.parms_size);
    let mut params = Buffer::new(parms_size);
    let base = params.address();
    let mut separate = Buffer::new(prepared.layout.ret.as_ref().map_or(0, |r| r.size * r.dim));
    let separate_base = separate.address();
    let args: Vec<&Prop> = prepared.layout.params.iter().collect();
    let mut presence = vec![true; args.len()];
    let mut out_buffers: Vec<(usize, Buffer, Prop)> = Vec::new();
    let mut spawn_notes = Vec::new();
    {
        let mut objects = CaseObjects {
            world,
            receiver,
            natural: style == Style::Natural,
            cache: HashMap::new(),
            spawn_notes: Vec::new(),
        };
        let mut synth = Synth { access, rng: Rng(rng_seed), style, names, objects: &mut objects };
        if !receiver_is_default {
            for prop in &prepared.receiver_props {
                unsafe { synth.fill(receiver.cast(), prop) };
            }
        }
        for (index, arg) in args.iter().enumerate() {
            if script_route(seed)
                && style == Style::Random
                && arg.flags & CPF_OPTIONAL_PARM != 0
                && synth.rng.below(2) == 0
            {
                presence[index] = false;
                continue;
            }
            unsafe { synth.fill(base, arg) };
        }
        // Mutation seeds: the base seed's complete input, then the condition-feeding receiver
        // fields and arguments redrawn from a stream keyed by the whole seed.
        if synth::is_mutation(seed) {
            synth.rng = Rng(synth::case_seed(binding.identity, seed));
            synth.style = Style::Random;
            if !receiver_is_default {
                for prop in &prepared.focus_receiver {
                    unsafe { synth.fill(receiver.cast(), prop) };
                }
            }
            for &index in &prepared.focus_params {
                if presence[index] {
                    unsafe { synth.fill(base, args[index]) };
                }
            }
            synth.style = style;
        }
        if let Some(ret) = &prepared.layout.ret
            && seed_return
        {
            if separate_result {
                let mut at_zero = ret.clone();
                at_zero.offset = 0;
                unsafe { synth.fill(separate_base, &at_zero) };
            } else {
                unsafe { synth.fill(base, ret) };
            }
        }
        if script_route(seed) {
            for (index, arg) in args.iter().enumerate() {
                if arg.flags & CPF_OUT_PARM == 0 {
                    continue;
                }
                let mut at_zero = (*arg).clone();
                at_zero.offset = 0;
                let mut buffer = Buffer::new(arg.size * arg.dim);
                unsafe { synth.fill(buffer.address(), &at_zero) };
                out_buffers.push((index, buffer, at_zero));
            }
        }
        spawn_notes.append(&mut objects.spawn_notes);
    }

    // Odd seeds open the receiver's probe mask so probe-gated events (AnimEnd,
    // Touch, BaseChange, ...) are admitted in both modes; even seeds keep the
    // state's natural gating.
    if bseed % 2 == 1 && prepared.is_actor {
        let frame = unsafe { (*receiver).state_frame }.cast::<hp2_abi::engine::generated::FStateFrame>();
        if !frame.is_null() {
            unsafe { (*frame).probe_mask = u64::MAX };
        }
    }
    // Gameplay admission on; record the pre-call world.
    world.set_begun_play(true);
    let baseline = access.object_count();
    let mut fields = Fields::new();
    for note in &setup {
        fields.push(("setup".into(), note.clone()));
    }
    for note in &spawn_notes {
        fields.push(("setup.args".into(), note.clone()));
    }
    let mut labels = Labels::new(access);
    REFLECT.with(|reflect| {
        let mut reflect = reflect.borrow_mut();
        let mut digest = Digest { reflect: &mut reflect, labels: &mut labels, whole_bool_word: false };
        unsafe { snapshot(world, &mut digest, receiver, prepared.is_actor, &mut fields, "pre") };
        digest.whole_bool_word = true;
        unsafe {
            digest.call_storage(
                &mut fields,
                "pre.input",
                prepared.function,
                base,
                if separate_result { separate_base } else { ptr::null() },
            )
        };
    });
    // The seed-dependent process RNG start state is identical in both modes.
    hp2_core::rng_private::srand(rng_seed as u32);
    world::recorder_reset();
    let _ = world::coverage_take();
    world::set_target(prepared.function);

    assert!(
        is_child(unsafe { (*receiver).class }.cast(), prepared.class),
        "actual receiver class is not a descendant of {}",
        binding.identity
    );
    let actual = unsafe { hp2_core::script_binding::function_identity(access, prepared.function) }
        .expect("function identity remains live before invocation");
    assert!(
        actual.eq_ignore_ascii_case(binding.identity),
        "actual function {actual} does not match {}",
        binding.identity
    );
    let result_ptr = if separate_result { separate_base.cast() } else { ptr::null_mut() };
    let outcome = if script_route(seed) {
        let destinations: Vec<OutDestination> = out_buffers
            .iter_mut()
            .map(|(index, buffer, prop)| OutDestination {
                argument: *index,
                storage: CallStorage { address: buffer.address(), len: prop.size * prop.dim },
                bit_mask: if let reflect::Kind::Bool(mask) = prop.kind { mask } else { 0 },
            })
            .collect();
        let result = (separate_result).then(|| {
            let ret = prepared.layout.ret.as_ref().expect("return property");
            CallStorage { address: separate_base, len: ret.size * ret.dim }
        });
        match unsafe {
            NativeCall::new(
                &binding.signature,
                CallStorage { address: base, len: parms_size },
                result,
                &presence,
                &destinations,
            )
        } {
            Ok(mut call) => unsafe { access.execute_script_function(receiver, prepared.function, &mut call) },
            Err(error) => return harness_failure(format!("marshalled call rejected: {error}")),
        }
    } else {
        unsafe { access.execute_event(receiver, prepared.function, base.cast(), result_ptr) }
    };
    let rng_probe =
        [hp2_core::rng_private::rand(), hp2_core::rng_private::rand(), hp2_core::rng_private::rand()];
    let recorded = world::recorder_take();
    world::set_target(ptr::null_mut());
    let coverage = world::coverage_take();
    fields.push(("call.route".into(), if script_route(seed) { "script".into() } else { "event".into() }));
    fields.push((
        "call.error".into(),
        match &outcome {
            Ok(()) => "Ok".into(),
            Err(error) => format!("Err({})", world::scrub_addresses(&error.to_string())),
        },
    ));
    let mut labels = Labels::new(access);
    REFLECT.with(|reflect| {
        let mut reflect = reflect.borrow_mut();
        let mut digest = Digest { reflect: &mut reflect, labels: &mut labels, whole_bool_word: true };
        unsafe {
            digest.call_storage(
                &mut fields,
                "post.params",
                prepared.function,
                base,
                if separate_result { separate_base } else { ptr::null() },
            )
        };
        for (index, buffer, prop) in &mut out_buffers {
            let mut at = prop.clone();
            at.name = format!("out[{index}].{}", prop.name);
            unsafe { digest.property(&mut fields, "post.", buffer.address(), &at) };
        }
        fields.push(("presence".into(), format!("{presence:?}")));
        for (key, value) in &recorded.calls {
            fields.push((key.clone(), value.clone()));
        }
        for (i, line) in recorded.logs.iter().enumerate() {
            fields.push((format!("log[{i}]"), line.clone()));
        }
        for (i, line) in recorded.lifecycle.iter().enumerate() {
            fields.push((format!("lifecycle[{i}]"), line.clone()));
        }
        for (i, line) in recorded.visits.iter().enumerate() {
            fields.push((format!("visit[{i}]"), line.clone()));
        }
        fields.push(("rng.next3".into(), format!("{rng_probe:?}")));
        digest.whole_bool_word = false;
        unsafe { snapshot(world, &mut digest, receiver, prepared.is_actor, &mut fields, "post") };
        // Objects created during the call: identity, class and (for non-actor,
        // non-metadata instances) full contents.
        let field_class = access.native_class("Core.Field").ok();
        let package_class = access.native_class("Core.Package").ok();
        let actor_class = access.native_class("Engine.Actor").ok();
        for index in baseline..access.object_count() {
            let object = access.object_at(index);
            if object.is_null() {
                continue;
            }
            let label = digest.labels.label(object);
            let class = unsafe { (*object).class }.cast::<UClass>();
            fields.push((
                format!("created[{}]", index - baseline),
                format!("{label} class={}", digest.labels.label(class.cast())),
            ));
            let skip = [field_class, package_class, actor_class]
                .into_iter()
                .flatten()
                .any(|kind| is_child(class, kind));
            if !skip {
                unsafe { digest.object(&mut fields, &format!("created {label}"), object) };
            }
        }
    });

    // Return the fixture to its start state. Managed inputs first, then every
    // actor this case brought into the level.
    world.set_begun_play(false);
    for arg in &args {
        unsafe { synth::destroy(access, base, arg) };
    }
    if let Some(ret) = &prepared.layout.ret {
        if separate_result {
            let mut at_zero = ret.clone();
            at_zero.offset = 0;
            unsafe { synth::destroy(access, separate_base, &at_zero) };
        } else {
            unsafe { synth::destroy(access, base, ret) };
        }
    }
    for (_, buffer, prop) in &mut out_buffers {
        unsafe { synth::destroy(access, buffer.address(), prop) };
    }
    let level = world.level;
    for actor in world.actors() {
        if initial.contains(&(actor as usize)) || reflect::actor_deleted(actor) {
            continue;
        }
        if let Err(error) = unsafe {
            hp2_engine::level_lifecycle_owner::destroy_actor(access, level, actor.cast::<AActor>(), false)
        } {
            fields.push((
                "cleanup".into(),
                format!("destroy failed: {}", world::scrub_addresses(&error.to_string())),
            ));
        }
    }
    CaseOutcome {
        entered: recorded.backend != [0, 0],
        backend: recorded.backend,
        fields,
        micros: 0,
        seed,
        coverage,
    }
}

// ---- input-synthesis self-test --------------------------------------------------------------

struct NullObjects;
impl ObjectSource for NullObjects {
    fn object_for(&mut self, _: *mut UClass, _: &mut Rng) -> *mut UObject {
        ptr::null_mut()
    }
    fn class_for(&mut self, _: *mut UClass, _: &mut Rng) -> *mut UObject {
        ptr::null_mut()
    }
}

fn holds(prop: &Prop, pred: &dyn Fn(&reflect::Kind) -> bool) -> bool {
    pred(&prop.kind)
        || match &prop.kind {
            reflect::Kind::Struct(members) => members.iter().any(|m| holds(m, pred)),
            reflect::Kind::Fixed(inner, _) | reflect::Kind::Dyn(inner) => holds(inner, pred),
            _ => false,
        }
}

/// Synthesizes every class property that holds a dynamic array (Natural and several Random
/// seeds) into standalone storage of the retail layout, digests it, and destroys it again.
/// Returns the coverage text, or the failures. Opaque kinds are only enumerated: they have no
/// typed value domain and stay at their constructed value.
pub unsafe fn synthesis_self_test(world: &World, classes: &[String]) -> Result<String, String> {
    use std::collections::BTreeMap;
    let access = world.access();
    let none = access.intern_str("None", hp2_core::name_owner::FindName::Add).map_err(|e| e.to_string())?;
    let mut dynamic: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut opaque: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut tested, mut nonempty_natural, mut cases) = (0usize, 0usize, 0usize);
    let mut failures = Vec::new();
    for name in classes {
        let class = unsafe { load_class(world, name)? };
        let props =
            REFLECT.with(|reflect| unsafe { reflect.borrow_mut().struct_props(access, class.cast()) });
        for prop in props.iter() {
            let mut census = std::collections::BTreeMap::new();
            synth::census(prop, &mut census);
            for (kind, count) in &census {
                let table = if kind.starts_with("Opaque:") {
                    &mut opaque
                } else if kind.starts_with("Dyn<") {
                    &mut dynamic
                } else {
                    continue;
                };
                let entry = table.entry(kind.clone()).or_insert((0, format!("{name}.{}", prop.name)));
                entry.0 += count;
            }
            if !holds(prop, &|kind| matches!(kind, reflect::Kind::Dyn(_))) {
                continue;
            }
            tested += 1;
            let mut at_zero = prop.clone();
            at_zero.offset = 0;
            for (style, seed) in
                [(Style::Natural, 1u64), (Style::Random, 11), (Style::Random, 12), (Style::Random, 13)]
            {
                cases += 1;
                let mut buffer = Buffer::new(at_zero.size * at_zero.dim);
                let base = buffer.address();
                let mut objects = NullObjects;
                let mut synth =
                    Synth { access, rng: Rng(seed), style, names: vec![none], objects: &mut objects };
                unsafe { synth.fill(base, &at_zero) };
                let mut fields = Fields::new();
                REFLECT.with(|reflect| {
                    let mut reflect = reflect.borrow_mut();
                    let mut labels = Labels::new(access);
                    let mut digest =
                        Digest { reflect: &mut reflect, labels: &mut labels, whole_bool_word: false };
                    unsafe { digest.property(&mut fields, "", base, &at_zero) };
                });
                let nums = |fields: &Fields| {
                    fields
                        .iter()
                        .filter(|(key, _)| key.ends_with(".Num"))
                        .map(|(_, value)| value.parse::<i64>().unwrap_or(-1))
                        .collect::<Vec<_>>()
                };
                let filled = nums(&fields);
                if fields.iter().any(|(_, value)| value.starts_with("<corrupt")) {
                    failures.push(format!("{name}.{} {style:?}/{seed}: corrupt array in digest", prop.name));
                }
                if style == Style::Natural {
                    if filled.iter().any(|n| *n > 0) {
                        nonempty_natural += 1;
                    } else {
                        failures.push(format!(
                            "{name}.{}: Natural synthesis left every dynamic array empty",
                            prop.name
                        ));
                    }
                }
                unsafe { synth::destroy(access, base, &at_zero) };
                let mut after = Fields::new();
                REFLECT.with(|reflect| {
                    let mut reflect = reflect.borrow_mut();
                    let mut labels = Labels::new(access);
                    let mut digest =
                        Digest { reflect: &mut reflect, labels: &mut labels, whole_bool_word: false };
                    unsafe { digest.property(&mut after, "", base, &at_zero) };
                });
                if nums(&after).iter().any(|n| *n != 0) {
                    failures.push(format!(
                        "{name}.{} {style:?}/{seed}: array not released by destroy",
                        prop.name
                    ));
                }
            }
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    let mut text = format!(
        "classes={} properties-holding-dynamic-arrays={tested} synthesized-cases={cases} natural-nonempty={nonempty_natural}\n",
        classes.len()
    );
    for (kind, (count, example)) in &dynamic {
        text += &format!("dynamic {kind}: {count} properties, e.g. {example}\n");
    }
    for (kind, (count, example)) in &opaque {
        text += &format!("opaque {kind}: {count} properties left at constructed value, e.g. {example}\n");
    }
    if opaque.is_empty() {
        text += "opaque: no opaque property kind occurs in the receiver classes of the universe\n";
    }
    Ok(text)
}

#[test]
fn exact_owner_state_collision_executes_distinct_bodies() {
    use hp2_abi::engine::generated::UProperty;
    let world = World::new("exact-owner-regression", world::Mode::Reference);
    let access = world.access();
    let class = unsafe { load_class(&world, "Engine.TriggerLight") }.expect("load trigger light class");
    let property_class = access.native_class("Property").expect("property class");
    let direction_name =
        access.intern_str("Direction", hp2_core::name_owner::FindName::Find).expect("Direction name");
    let direction =
        unsafe { access.find_field(class.cast(), direction_name, property_class) }.cast::<UProperty>();
    assert!(!direction.is_null(), "TriggerLight Direction property");
    let offset = usize::try_from(unsafe { (*direction).offset }).expect("nonnegative property offset");
    for (identity, expected) in [
        ("Engine.TriggerLight.TriggerTurnsOff.Trigger", -1.0_f32),
        ("Engine.TriggerLight.TriggerPound.Trigger", 1.0_f32),
    ] {
        let function =
            unsafe { exact_function(&world, class, identity) }.expect("resolve exact state declaration");
        assert_eq!(
            unsafe { hp2_core::script_binding::function_identity(access, function) }.unwrap(),
            identity
        );
        world.set_begun_play(false);
        let receiver = unsafe { world.spawn(class) }.expect("spawn trigger light").cast::<UObject>();
        world.set_begun_play(true);
        let mut parameters = [receiver, ptr::null_mut()];
        unsafe { access.execute_event(receiver, function, parameters.as_mut_ptr().cast(), ptr::null_mut()) }
            .expect("execute resolved body");
        let actual = unsafe { receiver.cast::<u8>().add(offset).cast::<f32>().read_unaligned() };
        assert_eq!(actual, expected, "{identity} must execute its own state body");
    }
    world.shutdown();
}
