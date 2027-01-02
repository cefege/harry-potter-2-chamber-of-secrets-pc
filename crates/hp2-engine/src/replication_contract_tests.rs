//! Frozen retail replication conditions: original inventory, compiled predicates versus the
//! bytecode reference, and explicit rejection of unregistered or altered conditions.
use hp2_abi::engine::generated::TArrayRaw;
use hp2_abi::engine::generated::{UClass, UField, UFunction, UObject, UProperty, UStruct};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
    name_owner::FindName,
    sha256::{self, Sha256Context},
};
use std::{collections::BTreeMap, fmt::Write as _, fs, path::PathBuf, ptr};

const CPF_NET: u32 = 0x20;
const FUNC_NET: u32 = 0x40;

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub(crate) fn text(units: Vec<u32>) -> String {
    units.into_iter().take_while(|unit| *unit != 0).filter_map(char::from_u32).collect()
}

/// Every `(declaring class, serialized rep offset)` reachable from a CPF_Net property or a
/// FUNC_Net function of every class export of every frozen retail package, with the audited
/// fingerprint of its linked expression and the names it governs.
fn inventory(
    access: CoreAccess<'_>,
    class: *mut UClass,
    found: &mut BTreeMap<(String, i32), Region>,
) -> RuntimeResult<()> {
    // SAFETY: the visitor roots this canonical class; fields are read without callbacks.
    unsafe {
        let property_class = access.native_class("Core.Property")?;
        let function_class = access.native_class("Core.Function")?;
        let mut field = (*class.cast::<UStruct>()).children.cast::<UField>();
        while !field.is_null() {
            let object = field.cast::<UObject>();
            let name = text(access.name_text(i32::from_ne_bytes((*object).name))?);
            if hp2_core::object_model::is_a(object.cast(), property_class.cast()) {
                let property = field.cast::<UProperty>();
                if (*property).property_flags & CPF_NET != 0 {
                    // Declared region: the code lives in the property's own class at its own
                    // offset. RepOwner may later alias any of these equal-condition regions.
                    let owner = (*object).outer.cast::<UClass>();
                    record(access, found, owner, i32::from((*property).rep_offset), format!("P:{name}"))?;
                }
            } else if hp2_core::object_model::is_a(object.cast(), function_class.cast()) {
                let function = field.cast::<UFunction>();
                if (*function).function_flags & FUNC_NET != 0 {
                    record(access, found, class, i32::from((*function).rep_offset), format!("F:{name}"))?;
                }
            }
            field = (*field).next.cast();
        }
    }
    Ok(())
}

struct Region {
    identity: String,
    fingerprint: Option<hp2_core::replication_binding::ConditionFingerprint>,
    users: Vec<String>,
}

unsafe fn record(
    access: CoreAccess<'_>,
    found: &mut BTreeMap<(String, i32), Region>,
    owner: *mut UClass,
    offset: i32,
    user: String,
) -> RuntimeResult<()> {
    // SAFETY: the owner is a live canonical class rooted by the visitor.
    let identity = text(unsafe { access.object_path_text(owner.cast())? });
    let key = (identity.clone(), offset);
    if let Some(region) = found.get_mut(&key) {
        region.users.push(user);
        return Ok(());
    }
    // SAFETY: as above; metadata is stable for the fingerprint.
    // A serialized offset of 0xFFFF names no expression; both evaluators reject it identically.
    let fingerprint = if offset == i32::from(u16::MAX) {
        None
    } else {
        Some(
            unsafe { hp2_core::replication_binding::condition_fingerprint(access, owner, offset) }
                .inspect_err(|_| eprintln!("fingerprint failed: {identity} offset {offset} user {user}"))?,
        )
    };
    found.insert(key, Region { identity, fingerprint, users: vec![user] });
    Ok(())
}

fn output(access: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
    access.write_log_record(&access.name_text(category)?, text)
}

/// Private staged copy of the frozen retail `System` directory with asset directories linked.
pub(crate) fn stage(label: &str) -> PathBuf {
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"))
        .join(format!("replication-{label}-{}", std::process::id()));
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
    root
}

fn open(root: &std::path::Path, reference: bool) -> crate::EngineOwner {
    let options = CoreOptions {
        content_profile: None,
        data_root: root.to_path_buf(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    };
    let owner = if reference {
        unsafe { crate::EngineOwner::new_for_script_reference(options) }
    } else {
        crate::EngineOwner::new(options)
    }
    .expect("frozen retail owner");
    owner.access().set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    owner
}

/// Generator for the audited catalog: not registered as an acceptance test.
#[test]
#[ignore = "generator: requires explicit frozen retail data and a private artifact directory"]
fn dump_retail_replication_inventory() {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let artifacts = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"));
    let classes = crate::script_layout::discover_classes(&data).expect("frozen class inventory");
    let root = stage("inventory");
    let owner = open(&root, false);
    let access = owner.access();
    let mut found = BTreeMap::new();
    for item in &classes {
        // SAFETY: the production owner is live; loaded classes stay canonical until shutdown.
        unsafe {
            let class = access
                .static_load_class(
                    access.native_class("Core.Object").unwrap(),
                    ptr::null_mut(),
                    &item.identity,
                    1,
                )
                .expect("class export loads");
            assert!(!class.is_null());
            inventory(access, class, &mut found).expect("complete retail replication inventory");
        }
    }
    let mut report = String::new();
    for ((identity, offset), region) in &found {
        let Some(f) = &region.fingerprint else {
            let _ = writeln!(report, "{identity}\t-\t-\t{offset}\t-\t-\t-\t{}", region.users.join(","));
            continue;
        };
        let _ = writeln!(
            report,
            "{identity}\t{}\t{}\t{offset}\t{}\t{}\t{}\t{}",
            hex(&f.package_sha256),
            f.class_export_index,
            f.class_script_size,
            f.expression_len,
            hex(&f.expression_sha256),
            region.users.join(",")
        );
        assert_eq!(region.identity, *identity);
    }
    fs::write(artifacts.join("replication-inventory.tsv"), report).unwrap();
    owner.shutdown().expect("ordered owner shutdown");
}

// ---------------------------------------------------------------------------------------------
// Acceptance: compiled predicates versus the bytecode reference on genuine frozen actors.
// ---------------------------------------------------------------------------------------------
use crate::compiled_script::engine::replication_catalog::REPLICATION_BINDINGS;
use hp2_abi::engine::generated::{AActor, ALevelInfo, APawn, ULevel};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
};

thread_local! {
    pub(crate) static LOGS: RefCell<Vec<(i32, String)>> = const { RefCell::new(Vec::new()) };
}

fn record_log(_: CoreAccess<'_>, category: i32, message: &[u32]) -> RuntimeResult<()> {
    LOGS.with(|logs| logs.borrow_mut().push((category, text(message.to_vec()))));
    Ok(())
}

pub(crate) fn open_logged(root: &std::path::Path, reference: bool) -> crate::EngineOwner {
    let options = CoreOptions {
        content_profile: None,
        data_root: root.to_path_buf(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output: record_log,
        log_file: None,
    };
    let owner = if reference {
        unsafe { crate::EngineOwner::new_for_script_reference(options) }
    } else {
        crate::EngineOwner::new(options)
    }
    .expect("frozen retail owner");
    owner.access().set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    owner
}

fn wide(name: &str) -> Vec<u32> {
    name.chars().map(u32::from).chain([0]).collect()
}

pub(crate) unsafe fn load(access: CoreAccess<'_>, name: &str) -> *mut UClass {
    // SAFETY: the owner is live and the class stays canonical until shutdown.
    let class = unsafe {
        access.static_load_class(access.native_class("Core.Object").unwrap(), ptr::null_mut(), &wide(name), 1)
    }
    .unwrap_or_else(|error| panic!("load {name}: {error}"));
    assert!(!class.is_null(), "{name} resolves");
    class
}

/// One deterministic receiver/world state.
#[derive(Clone, Copy)]
pub(crate) struct State {
    pub(crate) role: u8,
    pub(crate) remote: u8,
    pub(crate) draw: u8,
    pub(crate) physics: u8,
    pub(crate) light: u8,
    pub(crate) ambient: bool,
    pub(crate) bits: u32,
    pub(crate) level: u8,
}

const BIT_COUNT: u32 = 16;

pub(crate) fn states() -> Vec<State> {
    let base = State { role: 4, remote: 2, draw: 2, physics: 5, light: 1, ambient: true, bits: 0, level: 1 };
    let all = (1u32 << BIT_COUNT) - 1;
    let mut list = Vec::new();
    for role in 0..6 {
        for remote in 0..6 {
            list.push(State { role, remote, bits: 0, ..base });
            list.push(State { role, remote, bits: all, ..base });
            list.push(State { role, remote, bits: all & !(1 << 2), ..base });
        }
    }
    for bit in 0..BIT_COUNT {
        for (role, remote) in [(4, 2), (3, 3), (2, 2), (1, 0)] {
            list.push(State { role, remote, bits: 1 << bit, ..base });
            list.push(State { role, remote, bits: all & !(1 << bit), ..base });
        }
    }
    for draw in 0..5 {
        for light in 0..3 {
            for physics in [0, 1, 5, 8] {
                for ambient in [false, true] {
                    list.push(State { draw, light, physics, ambient, bits: 0, ..base });
                    list.push(State { draw, light, physics, ambient, bits: all & !(1 << 2), ..base });
                }
            }
        }
    }
    for level in 0..5 {
        for demo in 0..8u32 {
            for role in [3, 4] {
                list.push(State { level, role, bits: demo << 2, ..base });
                list.push(State { level, role, bits: (demo << 2) | (1 << 15), ..base });
            }
        }
    }
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..700 {
        let word = next();
        list.push(State {
            role: (next() % 6) as u8,
            remote: (next() % 6) as u8,
            draw: (next() % 5) as u8,
            physics: (next() % 9) as u8,
            light: (next() % 4) as u8,
            ambient: word & 1 != 0,
            bits: (word >> 8) as u32 & all,
            level: (next() % 5) as u8,
        });
    }
    list
}

pub(crate) unsafe fn apply(
    state: State,
    actor: *mut AActor,
    level: *mut ALevelInfo,
    is_pawn: bool,
    marker: *mut UObject,
) {
    let bit = |index: u32| state.bits & (1 << index) != 0;
    // SAFETY: the actor is a live canonical instance; setters touch only reflected bitfields.
    unsafe {
        (*actor).role = state.role;
        (*actor).remote_role = state.remote;
        (*actor).draw_type = state.draw;
        (*actor).physics = state.physics;
        (*actor).light_type = state.light;
        (*actor).ambient_sound = if state.ambient { marker.cast() } else { ptr::null_mut() };
        (*actor).set_b_net_owner(bit(0));
        (*actor).set_b_net_initial(bit(1));
        (*actor).set_b_demo_recording(bit(2));
        (*actor).set_b_client_demo_recording(bit(3));
        (*actor).set_b_client_demo_net_func(bit(4));
        (*actor).set_b_simulated_pawn(bit(5));
        (*actor).set_b_is_mover(bit(6));
        (*actor).set_b_sim_fall(bit(7));
        (*actor).set_b_carried_item(bit(8));
        (*actor).set_b_replicate_instigator(bit(9));
        (*actor).set_b_client_anim(bit(10));
        (*actor).set_b_collide_actors(bit(11));
        (*actor).set_b_collide_world(bit(12));
        (*actor).set_b_hidden(bit(13));
        (*actor).set_b_only_owner_see(bit(14));
        if is_pawn {
            (*actor.cast::<APawn>()).set_b_is_player(bit(15));
        }
        if state.level == 0 {
            (*actor).level = ptr::null_mut();
        } else {
            (*level).net_mode = state.level - 1;
            (*actor).level = level.cast();
        }
    }
}

fn instance_classes(identity: &str) -> Vec<&str> {
    match identity {
        "Engine.Actor" => vec!["Engine.LevelInfo", "Engine.PlayerPawn", "Engine.Mover"],
        "Engine.Pawn" => vec!["Engine.PlayerPawn", "Engine.Spectator"],
        other => vec![other],
    }
}

struct Fixture {
    level: *mut ALevelInfo,
    instances: HashMap<String, (*mut UObject, bool)>,
    marker: *mut UObject,
}

unsafe fn fixture(access: CoreAccess<'_>, names: &BTreeSet<String>) -> Fixture {
    // SAFETY: all objects are canonical allocations retained by the owner.
    unsafe {
        let world = access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap();
        let level = access
            .construct_object(access.native_class("Engine.LevelInfo").unwrap(), world, 0, 0, ptr::null_mut())
            .unwrap()
            .cast::<ALevelInfo>();
        let pawn_class = access.native_class("Engine.Pawn").unwrap();
        let mut instances = HashMap::new();
        for name in names {
            let declared = load(access, name);
            // Abstract declaring classes with no concrete frozen descendant are constructed as
            // themselves, with the abstract flag cleared only for the construction.
            let abstract_flag = (*declared).class_flags & hp2_core::object_construction::CLASS_ABSTRACT;
            (*declared).class_flags &= !abstract_flag;
            let constructed = access.construct_object(declared, world, 0, 0, ptr::null_mut());
            (*declared).class_flags |= abstract_flag;
            let class = declared;
            let object = constructed.unwrap_or_else(|error| panic!("construct {name}: {error}"));
            let actor = object.cast::<AActor>();
            (*actor).level = level.cast();
            (*actor).x_level = world.cast();
            let is_pawn = hp2_core::object_model::is_child_of(class.cast(), pawn_class.cast());
            instances.insert(name.clone(), (object, is_pawn));
        }
        Fixture { level, instances, marker: world }
    }
}

/// Results of evaluating every catalog region over every deterministic state.
fn sweep(access: CoreAccess<'_>, regions: &[(String, i32, Vec<String>)]) -> Vec<String> {
    let names: BTreeSet<String> = regions
        .iter()
        .flat_map(|(_, _, classes)| classes.iter().cloned())
        .chain(["Engine.LevelInfo".to_owned()])
        .collect();
    let mut observed = Vec::new();
    // SAFETY: fixture objects and loaded classes live until owner shutdown.
    unsafe {
        let fixture = fixture(access, &names);
        let list = states();
        for (identity, offset, classes) in regions {
            let owner_class = load(access, identity);
            for class_name in classes {
                let (object, is_pawn) = fixture.instances[class_name];
                for (index, state) in list.iter().enumerate() {
                    apply(*state, object.cast(), fixture.level, is_pawn, fixture.marker);
                    LOGS.with(|logs| logs.borrow_mut().clear());
                    let result = access.eval_rep_condition(object, owner_class, *offset, ptr::null_mut());
                    let logs = LOGS.with(|logs| logs.borrow().clone());
                    observed.push(format!(
                        "{identity}@{offset}|{class_name}|{index}|{}|{logs:?}",
                        result.map_or_else(|error| format!("error:{error}"), |value| value.to_string())
                    ));
                }
            }
        }
    }
    observed
}

fn regions(
    access: CoreAccess<'_>,
    found: &BTreeMap<(String, i32), Region>,
) -> Vec<(String, i32, Vec<String>)> {
    let _ = access;
    found
        .iter()
        .map(|((identity, offset), _)| {
            let classes = if *offset == i32::from(u16::MAX) {
                vec!["Engine.LevelInfo".to_owned()]
            } else {
                instance_classes(identity).into_iter().map(str::to_owned).collect()
            };
            (identity.clone(), *offset, classes)
        })
        .collect()
}

fn discover(
    access: CoreAccess<'_>,
    classes: &[crate::script_layout::ClassExport],
) -> BTreeMap<(String, i32), Region> {
    let mut found = BTreeMap::new();
    for item in classes {
        // SAFETY: the owner is live; loaded classes stay canonical until shutdown.
        unsafe {
            let class = access
                .static_load_class(
                    access.native_class("Core.Object").unwrap(),
                    ptr::null_mut(),
                    &item.identity,
                    1,
                )
                .expect("class export loads");
            assert!(!class.is_null());
            inventory(access, class, &mut found).expect("complete retail replication inventory");
        }
    }
    found
}

/// Frozen Engine.u identity the catalog was audited against.
const ENGINE_U_SHA256: &str = "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c";

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_replication_contracts() {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let artifacts = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"));
    let classes = crate::script_layout::discover_classes(&data).expect("frozen class inventory");

    // 0. Tamper rejection and role restoration on their own fresh production owner, so no key
    //    was evaluated before and the sweep owners construct identical object sequences.
    {
        let root = stage("tamper");
        let owner = open_logged(&root, false);
        tamper_and_roles(owner.access());
        owner.shutdown().expect("ordered tamper-owner shutdown");
    }

    // 1. Original-metadata reconciliation and the production sweep on a fresh owner.
    let (compiled_found, region_list);
    {
        let root = stage("production");
        let owner = open_logged(&root, false);
        let access = owner.access();
        assert!(access.has_compiled_replication(), "production owner carries the audited catalog");
        compiled_found = discover(access, &classes);
        region_list = regions(access, &compiled_found);
        // The catalog is exactly the declared original regions with an expression: same
        // package, row, offset and canonical fingerprint; nothing extra and nothing missing.
        let mut expected = BTreeSet::new();
        for ((identity, offset), region) in &compiled_found {
            let Some(f) = &region.fingerprint else { continue };
            expected.insert((
                identity.clone(),
                f.class_export_index,
                *offset,
                f.class_script_size,
                f.expression_len,
                f.package_sha256,
                f.expression_sha256,
            ));
        }
        let catalog: BTreeSet<_> = REPLICATION_BINDINGS
            .iter()
            .map(|d| {
                (
                    d.identity.to_owned(),
                    d.class_export_index,
                    d.rep_offset,
                    d.class_script_size,
                    d.expression_len,
                    d.package_sha256,
                    d.expression_sha256,
                )
            })
            .collect();
        assert_eq!(catalog.len(), REPLICATION_BINDINGS.len(), "no duplicate catalog descriptors");
        assert_eq!(expected, catalog, "catalog equals the declared original replication regions");
        assert!(REPLICATION_BINDINGS.iter().all(|d| hex(&d.package_sha256).len() == 64));
        let engine = fs::read(root.join("System/Engine.u")).unwrap();
        let digest = sha256_of(&engine);
        assert_eq!(hex(&digest), ENGINE_U_SHA256, "frozen Engine.u identity");
        assert!(
            REPLICATION_BINDINGS.iter().all(|d| d.package_sha256 == digest),
            "every region belongs to frozen Engine.u"
        );
        // Every replicated property's RepOwner resolves to a registered declaring region.
        let registered: BTreeSet<_> =
            REPLICATION_BINDINGS.iter().map(|d| (d.identity, d.rep_offset)).collect();
        // SAFETY: loaded canonical classes and properties.
        unsafe {
            let property_class = access.native_class("Core.Property").unwrap();
            let class_class = access.native_class("Core.Class").unwrap();
            let mut checked = 0;
            for item in &classes {
                let class = load(access, &text(item.identity.clone()));
                let mut field = (*class.cast::<UStruct>()).children.cast::<UField>();
                while !field.is_null() {
                    let object = field.cast::<UObject>();
                    if hp2_core::object_model::is_a(object.cast(), property_class.cast())
                        && (*field.cast::<UProperty>()).property_flags & CPF_NET != 0
                    {
                        let rep_owner = (*field.cast::<UProperty>()).rep_owner.cast::<UProperty>();
                        let mut outer = (*rep_owner.cast::<UObject>()).outer.cast::<UObject>();
                        while !hp2_core::object_model::is_a(outer.cast(), class_class.cast()) {
                            outer = (*outer).outer.cast();
                        }
                        let identity = text(access.object_path_text(outer).unwrap());
                        assert!(
                            registered.contains(&(identity.as_str(), i32::from((*rep_owner).rep_offset))),
                            "RepOwner region {identity}@{} is registered",
                            (*rep_owner).rep_offset
                        );
                        checked += 1;
                    }
                    field = (*field).next.cast();
                }
            }
            assert_eq!(checked, 186, "declared CPF_Net properties in the frozen Engine package");
        }
        let compiled = sweep(access, &region_list);
        fs::write(artifacts.join("compiled-observations.txt"), compiled.join("\n")).unwrap();
        owner.shutdown().expect("ordered production shutdown");
        COMPILED.with(|slot| *slot.borrow_mut() = compiled);
    }

    // 2. The retained bytecode reference owner evaluates the same declared regions and states.
    let reference = {
        let root = stage("reference");
        let owner = open_logged(&root, true);
        let access = owner.access();
        assert!(!access.has_compiled_replication(), "reference owner keeps only the bytecode oracle");
        let _ = discover(access, &classes);
        let observed = sweep(access, &region_list);
        fs::write(artifacts.join("reference-observations.txt"), observed.join("\n")).unwrap();
        owner.shutdown().expect("ordered reference shutdown");
        observed
    };
    let compiled = COMPILED.with(|slot| slot.take());
    assert_eq!(compiled.len(), reference.len(), "same evaluations");
    if let Some(index) = (0..compiled.len()).find(|index| compiled[*index] != reference[*index]) {
        panic!(
            "first difference at {index}:\n compiled  {}\n reference {}",
            compiled[index], reference[index]
        );
    }
    // Coverage: every expression region produced both outcomes in the reference, with no error.
    let mut outcomes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in &reference {
        let parts: Vec<&str> = line.splitn(5, '|').collect();
        outcomes.entry(parts[0].to_owned()).or_default().insert(parts[3].to_owned());
    }
    for descriptor in REPLICATION_BINDINGS {
        let key = format!("{}@{}", descriptor.identity, descriptor.rep_offset);
        let seen = &outcomes[&key];
        assert!(
            seen.contains("0") && seen.iter().any(|value| value != "0" && !value.starts_with("error")),
            "{key} outcomes {seen:?}"
        );
        assert!(!seen.iter().any(|value| value.starts_with("error")), "{key} errored: {seen:?}");
    }
    let warned = reference.iter().filter(|line| line.contains("Accessed None")).count();
    assert!(warned > 0, "null Level context warnings were exercised");
    for (key, seen) in &outcomes {
        if key.ends_with("@65535") {
            assert!(seen.iter().all(|value| value.starts_with("error:")), "{key} {seen:?}");
        }
    }
    let mut summary = format!(
        "regions {}\nevaluations {}\nnull-level warnings {}\n",
        REPLICATION_BINDINGS.len(),
        compiled.len(),
        warned
    );

    // 3. Byte-level differential through real actor channels: emitted packet bytes, the
    //    condition cache and every received property byte, reference owner versus catalog owner.
    use crate::demo_owner::replication_channel_contract_tests as channel;
    let channel_rows = |reference: bool, label: &str| {
        let root = stage(label);
        let owner = open_logged(&root, reference);
        assert_eq!(owner.access().has_compiled_replication(), !reference);
        let rows = channel::differential(owner.access(), &root);
        owner.shutdown().expect("ordered channel-owner shutdown");
        rows
    };
    let production_rows = channel_rows(false, "channel-production");
    let reference_rows = channel_rows(true, "channel-reference");
    // Baseline: the reference path must reproduce itself before it can arbitrate the catalog.
    let reference_again = channel_rows(true, "channel-reference-repeat");
    if let Some(index) =
        (0..reference_rows.len()).find(|index| reference_rows[*index].line != reference_again[*index].line)
    {
        fs::write(
            artifacts.join("channel-reference-repeat-observations.txt"),
            reference_again.iter().map(|row| row.line.clone()).collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        fs::write(
            artifacts.join("channel-reference-observations.txt"),
            reference_rows.iter().map(|row| row.line.clone()).collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        panic!(
            "reference channel path is not self-deterministic at {index}:\n first  {}\n repeat {}",
            reference_rows[index].line, reference_again[index].line
        );
    }
    let lines =
        |rows: &[channel::Row]| rows.iter().map(|row| row.line.clone()).collect::<Vec<_>>().join("\n");
    fs::write(artifacts.join("channel-compiled-observations.txt"), lines(&production_rows)).unwrap();
    fs::write(artifacts.join("channel-reference-observations.txt"), lines(&reference_rows)).unwrap();
    assert_eq!(production_rows.len(), reference_rows.len(), "same channel scenarios");
    if let Some(index) =
        (0..production_rows.len()).find(|index| production_rows[*index].line != reference_rows[*index].line)
    {
        panic!(
            "first channel difference at {index}:\n compiled  {}\n reference {}",
            production_rows[index].line, reference_rows[index].line
        );
    }
    let count = |rows: &[channel::Row], keep: &dyn Fn(&channel::Row) -> bool| {
        rows.iter().filter(|row| keep(row)).count()
    };
    let (
        property_sent,
        property_accepted_owned,
        property_accepted_unowned,
        rpc_sent,
        rpc_accepted_owned,
        rpc_accepted_unowned,
    ) = (
        count(&reference_rows, &|row| !row.rpc && row.sent),
        count(&reference_rows, &|row| !row.rpc && row.accepted && row.owned),
        count(&reference_rows, &|row| !row.rpc && row.accepted && !row.owned),
        count(&reference_rows, &|row| row.rpc && row.sent),
        count(&reference_rows, &|row| row.rpc && row.accepted && row.owned),
        count(&reference_rows, &|row| row.rpc && row.accepted && !row.owned),
    );
    let initial_only = count(&reference_rows, &|row| !row.rpc && row.sent && !row.delivered);
    // Floors from the first observed fixture sizes (sent 177, accepted 42 owned / 43 unowned, 92 initial send-only):
    // Teleporter is the only concrete frozen class with script-declared replicated variables.
    assert!(
        property_sent >= 100
            && property_accepted_owned >= 25
            && property_accepted_unowned >= 25
            && initial_only >= 10,
        "property channel coverage sent={property_sent} owned={property_accepted_owned} unowned={property_accepted_unowned} initial={initial_only}"
    );
    let evaluated = |digit: char| {
        reference_rows
            .iter()
            .filter(|row| !row.rpc)
            .filter(|row| {
                row.line
                    .split("eval=")
                    .nth(1)
                    .and_then(|rest| rest.split(' ').next())
                    .is_some_and(|cache| cache.ends_with(digit))
            })
            .count()
    };
    let (evaluated_false, evaluated_true) = (evaluated('2'), evaluated('3'));
    assert!(
        evaluated_false >= 10 && evaluated_true >= 5,
        "script conditions evaluated false={evaluated_false} true={evaluated_true}"
    );
    assert!(
        rpc_sent >= 50 && rpc_accepted_owned >= 20 && rpc_accepted_unowned >= 20,
        "rpc channel coverage sent={rpc_sent} owned={rpc_accepted_owned} unowned={rpc_accepted_unowned}"
    );
    let _ = write!(
        summary,
        "channel scenarios {}\nproperty packets {property_sent} (accepted owned {property_accepted_owned}, unowned {property_accepted_unowned}, initial send-only {initial_only}, conditions evaluated false {evaluated_false} true {evaluated_true})\nrpc packets {rpc_sent} (accepted owned {rpc_accepted_owned}, unowned {rpc_accepted_unowned})\n",
        reference_rows.len()
    );

    // 4. Forced condition failure on both real channel paths, then the identical wire again.
    use channel::{Leg, Tamper};
    let error_runs = |reference: bool, mode: Tamper, leg: Leg, packet: Option<Vec<u8>>, label: &str| {
        let root = stage(label);
        let owner = open_logged(&root, reference);
        assert_eq!(owner.access().has_compiled_replication(), !reference);
        let run = channel::error_run(owner.access(), &root, mode, leg, packet);
        owner.shutdown().expect("ordered error-owner shutdown");
        run
    };
    let mut error_report = String::new();
    for (leg, tag) in [(Leg::Property, "property"), (Leg::Rpc, "rpc")] {
        let reference_error =
            error_runs(true, Tamper::LinkerRow, leg, None, &format!("channel-error-reference-{tag}"));
        let production_linker =
            error_runs(false, Tamper::LinkerRow, leg, None, &format!("channel-error-linker-{tag}"));
        let production_expression = error_runs(
            false,
            Tamper::Expression,
            leg,
            Some(reference_error.packet.clone()),
            &format!("channel-error-expression-{tag}"),
        );
        assert_eq!(
            production_linker.packet, reference_error.packet,
            "{tag}: genuine untampered wire is owner independent"
        );
        assert_eq!(
            production_linker.rows, reference_error.rows,
            "{tag}: linker failure leaves identical state in both owners"
        );
        assert_eq!(production_linker.errors, reference_error.errors, "{tag}");
        assert!(
            reference_error.errors[1].contains("Frozen export linker identity mismatch"),
            "{tag}: {:?}",
            reference_error.errors
        );
        assert_eq!(
            production_expression.rows, reference_error.rows,
            "{tag}: a failed compiled predicate leaves exactly the reference failure state"
        );
        assert!(
            production_expression.errors[1]
                .contains("Compiled replication condition differs from its audited original"),
            "{tag}: {:?}",
            production_expression.errors
        );
        let _ = write!(
            error_report,
            "{tag} reference-linker errors {:?}\n{}\n{tag} production-expression errors {:?}\n{}\n",
            reference_error.errors,
            reference_error.rows.join("\n"),
            production_expression.errors,
            production_expression.rows.join("\n"),
        );
    }
    fs::write(artifacts.join("channel-error-observations.txt"), error_report).unwrap();

    // 5. Tight parameter storage with sentinel bytes after the block.
    let tight_root = stage("channel-tight-parameters");
    let tight_owner = open_logged(&tight_root, false);
    let tight_report = channel::tight_parameter_regression(tight_owner.access(), &tight_root);
    tight_owner.shutdown().expect("ordered tight-parameter owner shutdown");
    fs::write(artifacts.join("channel-tight-parameter-observations.txt"), tight_report).unwrap();
    fs::write(artifacts.join("replication-summary.txt"), summary).unwrap();
}

thread_local! { static COMPILED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }

fn sha256_of(bytes: &[u8]) -> [u8; 32] {
    let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0u8; 32];
    // SAFETY: the context is initialized before update and finalization.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len() as u32);
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest
}

/// Tampered, unregistered and non-instance conditions fail before any predicate runs, and a
/// failed real RPC route restores the actor's roles. Runs before any key is first evaluated.
fn tamper_and_roles(access: CoreAccess<'_>) {
    // SAFETY: all records are canonical allocations retained by the owner.
    unsafe {
        let class = load(access, "Engine.Actor");
        let function = access
            .find_field(
                class.cast(),
                access.intern_str("BroadcastMessage", FindName::Find).unwrap(),
                access.native_class("Core.Function").unwrap(),
            )
            .cast::<UFunction>();
        assert!(!function.is_null());
        let offset = i32::from((*function).rep_offset);
        assert_eq!(offset, 756, "Actor.BroadcastMessage replicates under Role < Authority");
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
        let info = access
            .construct_object(
                access.native_class("Engine.LevelInfo").unwrap(),
                level.cast(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<ALevelInfo>();
        let actor = info.cast::<AActor>();
        let actors = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*actors).data,
                num: &raw mut (*actors).num,
                max: &raw mut (*actors).max,
            },
            1,
            size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        (*actors).data.cast::<*mut AActor>().write(actor);
        (*actor).x_level = level.cast();
        (*actor).level = info.cast();
        (*actor).region.zone = info.cast();
        (*actor).role = 2;
        (*actor).remote_role = 4;
        (*info).net_mode = 3;

        let fingerprint =
            hp2_core::replication_binding::condition_fingerprint(access, class, offset).unwrap();
        let script = (*class.cast::<UStruct>()).script;
        let bytes = script.data.cast::<u8>().add(offset as usize);
        let length = fingerprint.expression_len as usize;
        let position =
            (0..length).rev().find(|index| *bytes.add(*index) == 4).expect("Authority byte constant");
        let original = *bytes.add(position);
        *bytes.add(position) = 3;
        let direct = access.eval_rep_condition(actor.cast(), class, offset, ptr::null_mut());
        let routed = crate::actor_rpc_owner::process_remote(access, actor, function, ptr::null_mut());
        *bytes.add(position) = original;
        for (route, outcome) in [("direct", direct.map(|_| false)), ("rpc", routed)] {
            let error = outcome.expect_err("altered original condition must be rejected");
            assert!(
                error
                    .to_string()
                    .contains("Compiled replication condition differs from its audited original"),
                "{route}: {error}"
            );
        }
        assert_eq!(((*actor).role, (*actor).remote_role), (2, 4), "failed RPC route restores roles");
        assert_eq!((*info).net_mode, 3);
        assert!((*level).base.net_driver.is_null() && (*level).base.demo_rec_driver.is_null());
        assert_eq!(
            access.eval_rep_condition(actor.cast(), class, offset, ptr::null_mut()).unwrap(),
            1,
            "restored original: a simulated proxy is below Authority"
        );
        let demo = access
            .find_field(
                class.cast(),
                access.intern_str("DemoPlaySound", FindName::Find).unwrap(),
                access.native_class("Core.Function").unwrap(),
            )
            .cast::<UFunction>();
        assert!(
            !crate::actor_rpc_owner::process_remote(access, actor, demo, ptr::null_mut()).unwrap(),
            "restored route reaches the false bDemoRecording condition"
        );
        assert_eq!(((*actor).role, (*actor).remote_role), (2, 4));

        // An in-bounds expression boundary that no audited region starts at is not executable.
        let inner = access
            .eval_rep_condition(actor.cast(), class, 730, ptr::null_mut())
            .expect_err("unregistered region must be rejected");
        assert!(inner.to_string().contains("Unregistered compiled replication condition"), "{inner}");
        // A receiver that is not an instance of the declaring class never reaches a predicate.
        let pawn = load(access, "Engine.Pawn");
        let foreign = access
            .eval_rep_condition(actor.cast(), pawn, 303, ptr::null_mut())
            .expect_err("non-instance receiver must be rejected");
        assert!(foreign.to_string().contains("not an instance of the declaring class"), "{foreign}");
        // Compiled conditions address no locals.
        let mut local = [0u8; 8];
        let locals = access
            .eval_rep_condition(actor.cast(), class, offset, local.as_mut_ptr())
            .expect_err("compiled conditions take no locals");
        assert!(locals.to_string().contains("address no locals"), "{locals}");
    }
}
