//! Staged retail System, owner construction by execution mode, and the
//! per-case observation recorder shared by both modes.
use std::{
    cell::{Cell, RefCell},
    fs,
    path::{Path, PathBuf},
    ptr,
};

use hp2_abi::{
    FVector,
    engine::generated::{
        AActor, ALevelInfo, FName, FRotator, TArrayRaw, UClass, UFunction, ULevel, UModel, UObject,
    },
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{
        CompiledCallPhase, CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult, VmObservation,
    },
    script_binding::ScriptBindingDescriptor,
};
use hp2_engine::{ActorAllActorsEvent, ActorLifecycleEvent, EngineOwner, level_spawn_actor_owner};

use crate::reflect::{Digest, Fields, Labels, Reflect, text};

#[derive(Clone, Copy)]
pub enum Mode {
    /// Pure VM: no compiled catalog installed.
    Reference,
    /// The production owner with its installed compiled catalogs.
    Production,
    /// Test-only: the pure-VM owner plus this extra catalog. Used for the negative
    /// control; never a production route.
    Mutant(&'static [ScriptBindingDescriptor]),
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Reference => "reference",
            Mode::Production => "production",
            Mode::Mutant(_) => "mutant",
        }
    }
    /// Expected `[VM frame entries, compiled entries]` for an entered target.
    pub fn expected_backend(self) -> [u32; 2] {
        match self {
            Mode::Reference => [1, 0],
            Mode::Production | Mode::Mutant(_) => [0, 1],
        }
    }
}

/// Process addresses (`0x` followed by at least 8 hex digits) in diagnostic text differ
/// between owners by construction; every other character is compared verbatim.
pub fn scrub_addresses(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'0' && bytes.get(i + 1) == Some(&b'x') {
            let digits = bytes[i + 2..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
            if digits >= 8 {
                out.push_str("0x<address>");
                i += 2 + digits;
                continue;
            }
        }
        let next = text[i..].chars().next().expect("char");
        out.push(next);
        i += next.len_utf8();
    }
    out
}

pub fn wide(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).chain([0]).collect()
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    use hp2_core::sha256::{self, Sha256Context};
    let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
    let mut output = [0; 32];
    // SAFETY: state and output have the required sizes; package lengths fit u32.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(
            context.as_mut_ptr(),
            bytes.as_ptr(),
            bytes.len().try_into().expect("package fits hash API"),
        );
        sha256::final_digest(output.as_mut_ptr(), context.as_mut_ptr());
    }
    output
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn data_root() -> PathBuf {
    PathBuf::from(
        std::env::var_os("HP2_CORE_DATA_ROOT").expect("HP2_CORE_DATA_ROOT: explicit frozen retail root"),
    )
}
pub fn artifact_root() -> PathBuf {
    PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("HP2_ARTIFACT_DIR: private artifact directory"))
}

pub const FROZEN: [(&str, &str); 2] = [
    ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
    ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
];

/// Verifies the frozen Core/Engine identity once; returns every package's SHA-256.
pub fn package_hashes(data: &Path) -> std::collections::BTreeMap<String, [u8; 32]> {
    let mut hashes = std::collections::BTreeMap::new();
    for entry in fs::read_dir(data.join("System")).expect("retail System") {
        let entry = entry.expect("retail entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(package) = name.strip_suffix(".u") {
            hashes.insert(package.to_owned(), sha256(&fs::read(entry.path()).expect("read retail package")));
        }
    }
    for (file, expected) in FROZEN {
        let package = file.trim_end_matches(".u");
        assert_eq!(hex(&hashes[package]), expected, "frozen retail input identity {file}");
    }
    hashes
}

fn stage(data: &Path, root: &Path) {
    fs::create_dir_all(root.join("System")).expect("create isolated System");
    for entry in fs::read_dir(data.join("System")).expect("read prepared retail System") {
        let entry = entry.expect("retail entry");
        if !entry.file_type().expect("file type").is_file() {
            continue;
        }
        let destination = root.join("System").join(entry.file_name());
        if entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
            crate::fixture_assets::stage(fs::canonicalize(entry.path()).expect("resolve asset"), destination)
                .expect("link immutable asset");
        } else {
            fs::copy(entry.path(), destination).expect("copy isolated configuration");
        }
    }
    for dir in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(dir);
        if source.is_dir() {
            crate::fixture_assets::stage(
                fs::canonicalize(source).expect("resolve directory"),
                root.join(dir),
            )
            .expect("link immutable directory");
        }
    }
}

#[derive(Default)]
pub struct Recorder {
    pub logs: Vec<String>,
    pub calls: Fields,
    pub lifecycle: Vec<String>,
    pub visits: Vec<String>,
    pub backend: [u32; 2],
}

thread_local! {
    pub static REC: RefCell<Recorder> = RefCell::new(Recorder::default());
    pub static REFLECT: RefCell<Reflect> = RefCell::new(Reflect::default());
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
}

pub fn set_target(function: *mut UFunction) {
    TARGET.set(function);
}

/// Root statements the target function's VM body finished during one case, and the
/// (statement, next statement) pairs that resolve its branch arms.
#[derive(Default, Clone)]
pub struct Coverage {
    pub statements: std::collections::BTreeSet<u32>,
    pub edges: std::collections::BTreeSet<(u32, u32)>,
}

thread_local! { static COVER: RefCell<Coverage> = RefCell::new(Coverage::default()); }

pub fn coverage_take() -> Coverage {
    COVER.with(|cover| std::mem::take(&mut *cover.borrow_mut()))
}

/// The VM's statement-observation seam (reference mode only): records the executed root
/// statements of the case's target function.
fn statement_hook(function: *mut UFunction, offset: usize, next: Option<usize>) {
    if function.is_null() || function != TARGET.get() {
        return;
    }
    COVER.with(|cover| {
        let mut cover = cover.borrow_mut();
        cover.statements.insert(offset as u32);
        if let Some(next) = next {
            cover.edges.insert((offset as u32, next as u32));
        }
    });
}
pub fn recorder_reset() {
    REC.with(|rec| *rec.borrow_mut() = Recorder::default());
}
pub fn recorder_take() -> Recorder {
    REC.with(|rec| std::mem::take(&mut *rec.borrow_mut()))
}

fn output(_: CoreAccess<'_>, kind: i32, line: &[u32]) -> RuntimeResult<()> {
    REC.with(|rec| rec.borrow_mut().logs.push(format!("kind={kind} {:?}", scrub_addresses(&text(line)))));
    Ok(())
}

fn lifecycle(
    access: CoreAccess<'_>,
    actor: std::ptr::NonNull<AActor>,
    event: ActorLifecycleEvent,
) -> RuntimeResult<()> {
    let label = Labels::new(access).label(actor.as_ptr().cast());
    REC.with(|rec| rec.borrow_mut().lifecycle.push(format!("{event:?} {label}")));
    Ok(())
}

fn visits(access: CoreAccess<'_>, event: ActorAllActorsEvent) -> RuntimeResult<()> {
    let mut labels = Labels::new(access);
    let yielded = event.yielded.map_or("None".to_owned(), |actor| labels.label(actor.as_ptr().cast()));
    let requestor = labels.label(event.requestor.as_ptr().cast());
    let class = labels.label(event.requested_class.as_ptr().cast());
    REC.with(|rec| {
        rec.borrow_mut().visits.push(format!(
            "AllActors requestor={requestor} class={class} tag={} slot={} exhausted={} yielded={yielded}",
            event.tag, event.slot, event.exhausted
        ))
    });
    Ok(())
}

/// Canonical call observation: VM frame events and compiled-call events map to
/// the same (phase, receiver, function) record. Parameter/result storage at exit
/// is rendered by the function's reflected layout.
fn calls(access: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (phase, object, function, params, result, vm) = match event {
        VmObservation::ScriptCallEnter { object, function, frame } => (
            "ScriptCallEnter",
            object,
            function,
            unsafe { (*frame).locals }.cast_const().cast::<u8>(),
            ptr::null_mut(),
            true,
        ),
        VmObservation::FunctionEnter { object, function, frame } => (
            "FunctionEnter",
            object,
            function,
            unsafe { (*frame).locals }.cast_const().cast::<u8>(),
            ptr::null_mut(),
            true,
        ),
        VmObservation::FunctionExit { object, function, frame, result } => (
            "FunctionExit",
            object,
            function,
            unsafe { (*frame).locals }.cast_const().cast::<u8>(),
            result,
            true,
        ),
        VmObservation::ScriptCallExit { object, function, frame, result } => (
            "ScriptCallExit",
            object,
            function,
            unsafe { (*frame).locals }.cast_const().cast::<u8>(),
            result,
            true,
        ),
        VmObservation::CompiledCall { phase, object, function, parameters, result, .. } => (
            match phase {
                CompiledCallPhase::ScriptCallEnter => "ScriptCallEnter",
                CompiledCallPhase::FunctionEnter => "FunctionEnter",
                CompiledCallPhase::FunctionExit => "FunctionExit",
                CompiledCallPhase::ScriptCallExit => "ScriptCallExit",
            },
            object,
            function,
            parameters,
            result,
            false,
        ),
        // `Rand`/`RandRange` are declared but never emitted; state-body steps are
        // a VM-only concept. Neither is comparable across modes.
        _ => return Ok(()),
    };
    let mut labels = Labels::new(access);
    let receiver = labels.label(object);
    let name = labels.label(function.cast());
    let mut fields = Fields::new();
    if phase == "FunctionExit" {
        REFLECT.with(|reflect| {
            let mut digest =
                Digest { reflect: &mut reflect.borrow_mut(), labels: &mut labels, whole_bool_word: true };
            unsafe { digest.call_storage(&mut fields, "exit", function, params, result.cast_const().cast()) };
        });
    }
    REC.with(|rec| {
        let mut rec = rec.borrow_mut();
        if function == TARGET.get() && phase == "FunctionEnter" {
            rec.backend[usize::from(!vm)] += 1;
        }
        let index = rec.calls.iter().filter(|(key, _)| !key.contains('.')).count();
        rec.calls.push((format!("call[{index}]"), format!("{phase} {receiver} {name}")));
        for (key, value) in fields {
            rec.calls.push((format!("call[{index}].{key}"), value));
        }
    });
    Ok(())
}

pub struct World {
    pub owner: EngineOwner,
    pub level: *mut ULevel,
    pub info: *mut ALevelInfo,
    pub mode: Mode,
    root: PathBuf,
    next_x: Cell<f32>,
}

impl World {
    pub fn new(tag: &str, mode: Mode) -> Self {
        let root = artifact_root().join(format!("world-{tag}-{}-{}", mode.name(), std::process::id()));
        assert!(!root.exists(), "fresh fixture root required");
        stage(&data_root(), &root);
        let options = CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        };
        // SAFETY: the reference owners are confined to this private frozen-profile comparison.
        let owner = match mode {
            Mode::Production => EngineOwner::new(options),
            Mode::Reference | Mode::Mutant(_) => unsafe { EngineOwner::new_for_script_reference(options) },
        }
        .expect("start frozen-profile Engine owner");
        let access = owner.access();
        access.set_process_mode(Self::process_mode(false));
        if let Mode::Mutant(catalog) = mode {
            access.install_compiled_scripts(catalog).expect("install negative-control catalog");
        }
        REFLECT.with(|reflect| reflect.borrow_mut().clear());
        // SAFETY: mirrors the verified gameplay-contract fixture: canonical engine,
        // level, level info and model objects owned by this CoreAccess.
        let (level, info) = unsafe {
            let construct = |name: &str, outer: *mut UObject| {
                access
                    .construct_object(
                        access.native_class(name).expect("native class"),
                        outer,
                        0,
                        0,
                        ptr::null_mut(),
                    )
                    .expect("construct canonical object")
            };
            for package in ["Engine.u", "HGame.u"] {
                access
                    .load_package(&root.join("System").join(package), 1)
                    .expect("load frozen retail package");
            }
            let engine = construct("Engine.GameEngine", access.transient_package())
                .cast::<hp2_abi::engine::generated::UGameEngine>();
            hp2_engine::engine_owner::init(access, std::ptr::NonNull::new(engine.cast()).unwrap())
                .expect("initialize genuine engine primitives");
            let level = construct("Engine.Level", access.transient_package()).cast::<ULevel>();
            (*level).base.engine = engine.cast();
            (*engine).g_level = level.cast();
            let info = construct("Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
            let model = construct("Engine.Model", level.cast()).cast::<UModel>();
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
            (level, info)
        };
        owner.publish_actor_all_actors_observer(visits).expect("install iterator observer");
        owner.publish_actor_lifecycle_observer(lifecycle).expect("install lifecycle observer");
        access.set_vm_observer(Some(calls));
        if matches!(mode, Mode::Reference) {
            hp2_core::vm_owner::set_statement_observer(Some(statement_hook));
        }
        Self { owner, level, info, mode, root, next_x: Cell::new(0.0) }
    }

    fn process_mode(editor: bool) -> CoreProcessMode {
        CoreProcessMode {
            is_client: true,
            is_server: true,
            is_editor: editor,
            is_scriptable: true,
            lazy_load: false,
        }
    }

    pub fn access(&self) -> CoreAccess<'_> {
        self.owner.access()
    }

    pub fn set_begun_play(&self, begun: bool) {
        unsafe { (*self.info).set_b_begun_play(begun) }
    }

    /// Spawns through the canonical spawn owner on an isolated grid cell.
    pub unsafe fn spawn(&self, class: *mut UClass) -> Result<*mut AActor, String> {
        self.next_x.set(self.next_x.get() + 2048.0);
        // Map-placed classes (bStatic/bNoDelete) cannot be spawned at runtime; the canonical
        // spawn owner admits them only in editor mode, which is enabled for this one call.
        let access = self.owner.access();
        let static_class = unsafe { access.default_object(class) }.is_ok_and(|default| unsafe {
            (*default.cast::<AActor>()).b_static() || (*default.cast::<AActor>()).b_no_delete()
        });
        if static_class {
            access.set_process_mode(Self::process_mode(true));
        }
        let spawned = unsafe {
            level_spawn_actor_owner::spawn_actor(
                self.owner.access(),
                self.level,
                class,
                FName { index: 0 },
                ptr::null_mut(),
                ptr::null_mut(),
                FVector { x: self.next_x.get(), y: 0.0, z: 0.0 },
                FRotator { pitch: 0, yaw: 0, roll: 0 },
                ptr::null_mut(),
                true,
                false,
            )
        };
        if static_class {
            access.set_process_mode(Self::process_mode(false));
        }
        match spawned {
            Ok(actor) if !actor.is_null() => Ok(actor),
            Ok(_) => Err("spawn returned None".into()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Every live (non-deleted) level actor in canonical slot order.
    pub fn actors(&self) -> Vec<*mut UObject> {
        let array = unsafe { ptr::addr_of!((*self.level).base.actors).cast::<TArrayRaw>().read() };
        (0..array.num.max(0) as usize)
            .map(|i| unsafe { array.data.cast::<*mut UObject>().add(i).read() })
            .filter(|p| !p.is_null())
            .collect()
    }

    pub fn shutdown(self) {
        if matches!(self.mode, Mode::Reference) {
            hp2_core::vm_owner::set_statement_observer(None);
        }
        self.owner.access().set_vm_observer(None);
        self.owner.shutdown().expect("destroy retail fixture world");
        if self.root.starts_with(artifact_root()) {
            // remove_dir_all unlinks the symlinks; it never follows them into retail data.
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
