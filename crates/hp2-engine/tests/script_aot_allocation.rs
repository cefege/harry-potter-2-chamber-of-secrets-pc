//! Per-call allocation measurement for compiled script bodies (AOT allocation witness).
//!
//! Runs `HGame.DestroyTrigger.Trigger` (live `AllActors` iteration, nested native calls and
//! `Destroy`) with `activated by trigger` set under the pure-VM Reference owner and under the
//! Production owner, counting every heap allocation made inside `execute_event`.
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
use hp2_engine::{EngineOwner, level_spawn_actor_owner};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::{
    fs,
    path::{Path, PathBuf},
    ptr,
};

struct Counting;
static SITES: AtomicBool = AtomicBool::new(false);
static SITE_LOG: std::sync::Mutex<Vec<(usize, String)>> = std::sync::Mutex::new(Vec::new());
thread_local! { static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// Records the hp2 frames of the allocating call stack (guarded against re-entry from the capture itself).
fn record_site(size: usize) {
    if !SITES.load(Relaxed) || INSIDE.replace(true) {
        return;
    }
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    let frames: Vec<&str> = trace
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.contains("hp2_") && !line.starts_with("at ") && !line.contains("script_aot_allocation")
        })
        .take(5)
        .collect();
    if let Ok(mut log) = SITE_LOG.lock() {
        log.push((size, frames.join(" <- ")));
    }
    INSIDE.set(false);
}
static ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
// SAFETY: forwards every request unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ENABLED.load(Relaxed) && !INSIDE.get() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
            record_site(layout.size());
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if ENABLED.load(Relaxed) && !INSIDE.get() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
            record_site(layout.size());
        }
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ENABLED.load(Relaxed) && !INSIDE.get() {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size, Relaxed);
            record_site(size);
        }
        unsafe { System.realloc(pointer, layout, size) }
    }
}
#[global_allocator]
static GLOBAL: Counting = Counting;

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
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn observe(_: CoreAccess<'_>, _: hp2_engine::ActorAllActorsEvent) -> RuntimeResult<()> {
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

/// Per round `(allocations, bytes)` made inside one `Trigger` event destroying three fresh matching actors.
/// Round 0 includes lazily built tables; later rounds are steady state.
unsafe fn measure(name: &str, compiled: bool) -> (Vec<(usize, usize)>, bool) {
    let world = World::new(name, compiled);
    let access = world.owner.access();
    let trigger = unsafe { world.spawn(world.trigger_class, 100.0) };
    let tag0 = access.intern_str("SliceTargetZero", FindName::Add).expect("tag");
    // Actors cannot spawn once the level has begun play: create every round's targets first.
    let all_targets: Vec<[*mut AActor; 3]> = (0..4)
        .map(|round| {
            [200.0, 300.0, 400.0]
                .map(|x| unsafe { world.spawn(world.target_class, x + round as f32 * 1000.0) })
        })
        .collect();
    unsafe {
        trigger.cast::<u8>().add(960).cast::<i32>().write_unaligned(tag0);
        trigger.cast::<u8>().add(992).cast::<u32>().write_unaligned(1);
        let slots = ptr::addr_of!((*world.level).base.actors).cast::<TArrayRaw>();
        let info = (*slots).data.cast::<*mut ALevelInfo>().read_unaligned();
        (*info).set_b_begun_play(true);
        access.initialize_execution(trigger.cast()).expect("initialize canonical actor execution");
    }
    let function = unsafe { world.function("Trigger") };
    let mut rounds = Vec::new();
    let mut all_destroyed = true;
    for targets in all_targets {
        for target in targets {
            unsafe {
                (*target).tag = tag0.to_ne_bytes();
            }
        }
        let mut parameters = [targets[0].cast::<UObject>(), ptr::null_mut()];
        ALLOCS.store(0, Relaxed);
        BYTES.store(0, Relaxed);
        SITE_LOG.lock().unwrap().clear();
        SITES.store(std::env::var_os("HP2_ALLOC_SITES").is_some() && rounds.len() == 3, Relaxed);
        ENABLED.store(true, Relaxed);
        let result = unsafe {
            access.execute_event(trigger.cast(), function, parameters.as_mut_ptr().cast(), ptr::null_mut())
        };
        ENABLED.store(false, Relaxed);
        SITES.store(false, Relaxed);
        result.expect("Trigger event");
        rounds.push((ALLOCS.load(Relaxed), BYTES.load(Relaxed)));
        all_destroyed &= targets.iter().all(|target| unsafe { (**target).b_delete_me() });
    }
    world.owner.shutdown().expect("destroy retail fixture world");
    (rounds, all_destroyed)
}

#[test]
fn compiled_event_allocation_count() {
    let report_sites = |label: &str| {
        let mut sites: std::collections::BTreeMap<String, (usize, usize)> = std::collections::BTreeMap::new();
        for (size, site) in SITE_LOG.lock().unwrap().iter() {
            let e = sites.entry(site.clone()).or_default();
            e.0 += 1;
            e.1 += size;
        }
        for (site, (count, bytes)) in &sites {
            eprintln!("SITE {label} count={count} bytes={bytes} {site}");
        }
    };
    let reference = unsafe { measure("alloc-vm", false) };
    report_sites("vm");
    let native = unsafe { measure("alloc-aot", true) };
    report_sites("aot");
    eprintln!("ALLOC vm  rounds(allocations,bytes)={:?} all_destroyed={}", reference.0, reference.1);
    eprintln!("ALLOC aot rounds(allocations,bytes)={:?} all_destroyed={}", native.0, native.1);
    assert!(reference.1 && native.1, "every matching actor is destroyed each round");
}
