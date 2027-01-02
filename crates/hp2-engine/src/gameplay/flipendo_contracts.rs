//! Retail reference-versus-production contracts for the authored Flipendo binding.
use super::*;

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    ptr,
};

use crate::gameplay::flipendo::FlipendoTuning;
use hp2_abi::{
    FVector,
    engine::generated::{AActor, ALevelInfo, TArrayRaw, UFunction, ULevel, UObject},
};
use hp2_core::{
    ScriptPreCallDecision,
    array_storage::{self, Hp2ArraySlots},
    core_access::{
        CompiledCallPhase, CoreAccess, CoreOptions, CoreProcessMode, RuntimeError, RuntimeResult,
        VmObservation,
    },
    name_owner::FindName,
    script_call::{CallStorage, NativeCall},
    sha256::{self, Sha256Context},
};

const IDENTITY: &str = "HGame.HChar.HandleSpellFlipendo";
const PACKAGE_HASH: &str = "cd0c8b849c8fab45290849f8ac14469536d468785f45aac74dd0241fba871ce3";
const INITIAL_VELOCITY: FVector = FVector { x: 7.0, y: 8.0, z: 9.0 };

#[derive(Clone, Copy, Debug)]
enum Case {
    Normal,
    Direction3d,
    NotPushable,
    ZeroDirection,
    NullHarry,
    Subclass,
    Reentry,
    NativeReentry,
    CallbackError,
    NativeError,
}

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static PARENT: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static SUBJECT: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static HARRY: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static ACTION: Cell<u8> = const { Cell::new(0) };
    static BACKEND: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
    static ORDER: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static LOGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn output(_: CoreAccess<'_>, _: i32, text: &[u32]) -> RuntimeResult<()> {
    LOGS.with(|logs| logs.borrow_mut().push(text.iter().filter_map(|c| char::from_u32(*c)).collect()));
    Ok(())
}

fn observe(access: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (function, native, parameters) = match event {
        VmObservation::FunctionEnter { function, frame, .. } => {
            (function, false, unsafe { (*frame).locals }.cast::<u8>().cast_const())
        }
        VmObservation::CompiledCall {
            phase: CompiledCallPhase::FunctionEnter, function, parameters, ..
        } => (function, true, parameters),
        VmObservation::NativeScopeEnter { caller, native_index, .. } if caller == TARGET.get().cast() => {
            // The VM marshals bool equality through native 242; compiled code
            // uses the same scalar kernel directly rather than a native call.
            if native_index == Some(242) {
                return Ok(());
            }
            let name = match native_index {
                Some(3970) => "SetPhysics",
                Some(212) => "MultiplyVectorFloat",
                Some(226) => "Normal",
                Some(216) => "SubtractVectorVector",
                _ => "unexpected native",
            };
            ORDER.with(|order| order.borrow_mut().push(name));
            if ACTION.get() == 3 && native_index == Some(216) {
                // SAFETY: this synchronous observer runs while both canonical actors are live.
                unsafe {
                    (*SUBJECT.get().cast::<AActor>()).location = FVector { x: 10.0, y: 40.0, z: 0.0 };
                    (*HARRY.get().cast::<AActor>()).location = FVector { x: 10.0, y: 10.0, z: 0.0 };
                    write_field(access, SUBJECT.get(), "fFlipPushForceXY", "FloatProperty", 300.0_f32);
                    write_field(access, SUBJECT.get(), "fFlipPushForceZ", "FloatProperty", 150.0_f32);
                }
            }
            if ACTION.get() == 4 && native_index == Some(226) {
                return Err(RuntimeError::new("injected vector argument failure"));
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    if function == TARGET.get() {
        let mut count = BACKEND.get();
        count[usize::from(native)] += 1;
        BACKEND.set(count);
        ORDER.with(|order| order.borrow_mut().push("HChar"));
    } else if function == PARENT.get() {
        // SAFETY: the observed live frame has the frozen 24-byte spell layout.
        let hit = unsafe { parameters.add(8).cast::<FVector>().read_unaligned() };
        assert_eq!(hit, FVector { x: 1.0, y: 2.0, z: 3.0 }, "superclass receives the original hit location");
        ORDER.with(|order| order.borrow_mut().push("HPawn"));
    }
    Ok(())
}

unsafe fn base_change(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    if object != SUBJECT.get() {
        return Ok(ScriptPreCallDecision::Continue);
    }
    ORDER.with(|order| order.borrow_mut().push("BaseChange"));
    // SetPhysics must commit falling and detach the previous base before notifying script.
    let actor = object.cast::<AActor>();
    assert_eq!(unsafe { (*actor).physics }, 2);
    assert!(unsafe { (*actor).base }.is_null());
    match ACTION.get() {
        1 => unsafe {
            (*actor).location = FVector { x: 10.0, y: 40.0, z: 0.0 };
            (*HARRY.get().cast::<AActor>()).location = FVector { x: 10.0, y: 10.0, z: 0.0 };
            write_field(access, object, "fFlipPushForceXY", "FloatProperty", 300.0_f32);
            write_field(access, object, "fFlipPushForceZ", "FloatProperty", 150.0_f32);
        },
        2 => return Err(RuntimeError::new("injected BaseChange failure")),
        _ => {}
    }
    Ok(ScriptPreCallDecision::Continue)
}

fn wide(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).chain([0]).collect()
}

fn stage(data: &Path, root: &Path) {
    for (file, expected) in [
        ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
        ("HGame.u", PACKAGE_HASH),
    ] {
        let bytes = fs::read(data.join("System").join(file)).expect("read frozen retail package");
        let mut state = std::mem::MaybeUninit::<Sha256Context>::zeroed();
        let mut digest = [0; 32];
        // SAFETY: the package bytes and SHA-256 state/output stay live for these calls.
        unsafe {
            sha256::init(state.as_mut_ptr());
            sha256::update(
                state.as_mut_ptr(),
                bytes.as_ptr(),
                bytes.len().try_into().expect("package fits hash API"),
            );
            sha256::final_digest(digest.as_mut_ptr(), state.as_mut_ptr());
        }
        assert_eq!(
            digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
            expected,
            "frozen {file}"
        );
    }
    fs::create_dir_all(root.join("System")).expect("create private System");
    for entry in fs::read_dir(data.join("System")).expect("retail System") {
        let entry = entry.expect("retail entry");
        if !entry.file_type().expect("file type").is_file() {
            continue;
        }
        let destination = root.join("System").join(entry.file_name());
        if entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
            crate::fixture_assets::stage(
                fs::canonicalize(entry.path()).expect("retail package path"),
                destination,
            )
            .expect("link package");
        } else {
            fs::copy(entry.path(), destination).expect("copy private config");
        }
    }
    for directory in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(directory);
        if source.is_dir() {
            crate::fixture_assets::stage(
                fs::canonicalize(source).expect("retail directory path"),
                root.join(directory),
            )
            .expect("link assets");
        }
    }
}

unsafe fn write_field<T: Copy>(
    access: CoreAccess<'_>,
    object: *mut UObject,
    name: &str,
    kind: &str,
    value: T,
) {
    let slot = unsafe { access.property_slot((*object).class.cast(), name, kind) }
        .expect("property lookup")
        .expect("retail property");
    assert!(slot.offset >= 0, "negative field offset for {name}");
    unsafe {
        object.cast::<u8>().add(slot.offset as usize).cast::<T>().write_unaligned(value);
    }
}

struct Fixture {
    owner: EngineOwner,
    world: *mut ULevel,
    info: *mut ALevelInfo,
}
impl Fixture {
    fn new(label: &str, production: bool, tuning: FlipendoTuning) -> Self {
        let data =
            PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
            .join(format!("flipendo-{label}-{production}-{}", std::process::id()));
        assert!(!root.exists(), "fresh isolated fixture root required: {}", root.display());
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
        let mode = if production { ScriptMode::Production } else { ScriptMode::Reference };
        let owner =
            EngineOwner::initialize(options, None, mode, tuning).expect("initialize frozen retail owner");
        let access = owner.access();
        access.set_process_mode(CoreProcessMode {
            is_client: true,
            is_scriptable: true,
            ..CoreProcessMode::default()
        });
        // SAFETY: these are canonical objects allocated in this owner and held through the call.
        let (world, info) = unsafe {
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
            (world, info)
        };
        let fixture = Self { owner, world, info };
        unsafe {
            fixture.publish_actor(info.cast());
        }
        fixture
    }
    fn access(&self) -> CoreAccess<'_> {
        self.owner.access()
    }
    unsafe fn publish_actor(&self, actor: *mut AActor) {
        unsafe {
            (*actor).level = self.info.cast();
            (*actor).x_level = self.world.cast();
            (*actor).region.zone = self.info.cast();
            let array = ptr::addr_of_mut!((*self.world).base.actors).cast::<TArrayRaw>();
            let slots = Hp2ArraySlots {
                data: &raw mut (*array).data,
                num: &raw mut (*array).num,
                max: &raw mut (*array).max,
            };
            let index = array_storage::add(
                slots,
                1,
                size_of::<*mut AActor>() as i32,
                ptr::null(),
                array_storage::system_allocator(),
            )
            .expect("add actor slot");
            (*array).data.cast::<*mut AActor>().add(index as usize).write_unaligned(actor);
        }
    }
    unsafe fn actor(&self, path: &str) -> *mut UObject {
        let access = self.access();
        let class = unsafe {
            access.static_load_class(access.native_class("Object").unwrap(), ptr::null_mut(), &wide(path), 1)
        }
        .expect("load actor class");
        assert!(!class.is_null(), "missing {path}");
        let object = unsafe { access.construct_object(class, self.world.cast(), 0, 0, ptr::null_mut()) }
            .expect("construct actor");
        unsafe {
            self.publish_actor(object.cast());
        }
        object
    }
    unsafe fn function(&self, path: &str) -> *mut UFunction {
        let access = self.access();
        let (owner, name) = path.rsplit_once('.').expect("declaring class and function");
        let class = unsafe {
            access.static_load_class(access.native_class("Object").unwrap(), ptr::null_mut(), &wide(owner), 1)
        }
        .expect("load declaring class");
        assert!(!class.is_null(), "missing {owner}");
        let name = access.intern_str(name, FindName::Find).expect("function name");
        let function =
            unsafe { access.find_field(class.cast(), name, access.native_class("Function").unwrap()) }
                .cast::<UFunction>();
        assert!(!function.is_null(), "missing {path}");
        let actual = unsafe { access.object_path_text(function.cast()) }
            .expect("function identity")
            .into_iter()
            .map(|unit| char::from_u32(unit).expect("valid reflected name"))
            .collect::<String>();
        assert_eq!(actual, path, "exact declaration, not an inherited same-name function");
        function
    }
}

#[derive(Debug, PartialEq)]
struct Outcome {
    velocity: FVector,
    physics: u8,
    base_cleared: bool,
    result: bool,
    failed: bool,
    diagnostic: Vec<String>,
    order: Vec<&'static str>,
}

unsafe fn run_case(label: &str, production: bool, tuning: FlipendoTuning, case: Case) -> Outcome {
    let fixture = Fixture::new(label, production, tuning);
    let access = fixture.access();
    // SAFETY: all actors/functions belong to this fixture and remain live until shutdown.
    let (subject, harry, target, parent, entry) = unsafe {
        let subject =
            fixture.actor(if matches!(case, Case::Subclass) { "HGame.firecrabLarge" } else { "HGame.HChar" });
        let harry = fixture.actor("HGame.harry");
        let target = fixture.function(IDENTITY);
        let parent = fixture.function("HGame.HPawn.HandleSpellFlipendo");
        let entry = if matches!(case, Case::Subclass) {
            fixture.function("HGame.firecrabLarge.HandleSpellFlipendo")
        } else {
            target
        };
        if matches!(case, Case::Subclass) {
            access.initialize_execution(subject).expect("initialize subclass state frame");
        }
        (*subject.cast::<AActor>()).location = if matches!(case, Case::Direction3d) {
            FVector { x: 0.0, y: 3.0, z: 4.0 }
        } else {
            FVector { x: 100.0, y: 0.0, z: 0.0 }
        };
        (*harry.cast::<AActor>()).location = if matches!(case, Case::ZeroDirection) {
            (*subject.cast::<AActor>()).location
        } else {
            FVector { x: 0.0, y: 0.0, z: 0.0 }
        };
        (*subject.cast::<AActor>()).velocity = INITIAL_VELOCITY;
        (*subject.cast::<AActor>()).physics = 1;
        (*subject.cast::<AActor>()).base = fixture.info.cast();
        write_field(
            access,
            subject,
            "PlayerHarry",
            "ObjectProperty",
            if matches!(case, Case::NullHarry) { ptr::null_mut::<UObject>() } else { harry },
        );
        write_field(access, subject, "fFlipPushForceXY", "FloatProperty", 200.0_f32);
        write_field(access, subject, "fFlipPushForceZ", "FloatProperty", 100.0_f32);
        let slot =
            access.property_slot((*subject).class.cast(), "bFlipPushable", "BoolProperty").unwrap().unwrap();
        let flag = subject.cast::<u8>().add(slot.offset as usize).cast::<u32>();
        let bits = flag.read_unaligned();
        flag.write_unaligned(if matches!(case, Case::NotPushable) {
            bits & !slot.bit_mask
        } else {
            bits | slot.bit_mask
        });
        (subject, harry, target, parent, entry)
    };
    TARGET.set(target);
    PARENT.set(parent);
    SUBJECT.set(subject);
    HARRY.set(harry);
    ACTION.set(match case {
        Case::Reentry => 1,
        Case::CallbackError => 2,
        Case::NativeReentry => 3,
        Case::NativeError => 4,
        _ => 0,
    });
    BACKEND.set([0; 2]);
    ORDER.with(|order| order.borrow_mut().clear());
    LOGS.with(|logs| logs.borrow_mut().clear());
    let name = access.intern_str("BaseChange", FindName::Find).expect("BaseChange name");
    let callback =
        unsafe { access.find_object_function_by_name(subject, name, false) }.expect("BaseChange lookup");
    assert!(!callback.is_null(), "retail BaseChange function");
    let guard =
        unsafe { access.install_script_pre_observer("flipendo-base-change", &[callback], base_change) }
            .expect("observe real physics callback");
    access.set_vm_observer(Some(observe));
    let descriptor = production_script_bindings()
        .iter()
        .find(|binding| binding.identity == IDENTITY)
        .expect("authored descriptor");
    let mut parameters = [0_u64; 3];
    // SAFETY: offset 8 is the frozen FVector parameter within this 24-byte buffer.
    unsafe {
        parameters.as_mut_ptr().cast::<u8>().add(8).cast::<FVector>().write_unaligned(FVector {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        });
    }
    let mut returned = 0_u32;
    let mut call = unsafe {
        NativeCall::new(
            &descriptor.signature,
            CallStorage { address: parameters.as_mut_ptr().cast(), len: 24 },
            Some(CallStorage { address: (&raw mut returned).cast(), len: 4 }),
            &[true, true],
            &[],
        )
    }
    .expect("validated spell arguments");
    let result = unsafe { access.execute_script_function(subject, entry, &mut call) };
    let failed = result.is_err();
    match case {
        Case::CallbackError => {
            assert!(result.as_ref().unwrap_err().to_string().contains("injected BaseChange failure"))
        }
        Case::NativeError => {
            assert!(result.as_ref().unwrap_err().to_string().contains("injected vector argument failure"))
        }
        _ => assert!(result.is_ok(), "{case:?} execution failed: {result:?}"),
    }
    assert_eq!(BACKEND.get(), if production { [0, 1] } else { [1, 0] }, "target must use requested backend");
    access.set_vm_observer(None);
    let actor = subject.cast::<AActor>();
    let diagnostic = LOGS.with(|logs| {
        logs.borrow()
            .iter()
            .filter_map(|line| {
                line.find("Accessed None:").map(|at| {
                    let prefix = &line[..at];
                    let colon = prefix.rfind(':').expect("script diagnostic includes source offset");
                    format!("{} {}", prefix[colon + 1..].trim_end_matches(") ").trim(), &line[at..])
                })
            })
            .collect()
    });
    let outcome = Outcome {
        velocity: unsafe { (*actor).velocity },
        physics: unsafe { (*actor).physics },
        base_cleared: unsafe { (*actor).base.is_null() },
        result: returned & 1 != 0,
        failed,
        diagnostic,
        order: ORDER.with(|order| order.borrow().clone()),
    };
    drop(guard);
    fixture.owner.shutdown().expect("shutdown isolated retail owner");
    outcome
}

#[test]
fn production_catalog_retains_frozen_coverage_and_authored_provenance() {
    let production = production_script_bindings();
    let generated = hp2_script_aot::SCRIPT_BINDINGS;
    let core = hp2_core::compiled_script::generated_registry::SCRIPT_BINDINGS;
    assert_eq!(production.len(), 5562, "frozen retail function coverage");
    assert_eq!(production.len(), generated.len() + 1, "one generated body migrated, no coverage lost");
    let mut identities = HashSet::new();
    for binding in production {
        assert!(
            identities.insert((binding.identity.to_ascii_lowercase(), binding.package_sha256)),
            "duplicate binding {}",
            binding.identity
        );
    }
    for binding in generated {
        assert!(
            identities.contains(&(binding.identity.to_ascii_lowercase(), binding.package_sha256)),
            "missing generated binding {}",
            binding.identity
        );
    }
    let migrated: Vec<_> =
        production.iter().filter(|binding| binding.identity.eq_ignore_ascii_case(IDENTITY)).collect();
    assert_eq!(migrated.len(), 1, "one authored dispatch entry");
    let binding = migrated[0];
    let provenance = if generated.iter().any(|g| g.identity.eq_ignore_ascii_case(binding.identity)) {
        "AOT"
    } else if core.iter().any(|g| g.identity.eq_ignore_ascii_case(binding.identity)) {
        "Core"
    } else {
        "Handwritten"
    };
    assert_eq!(provenance, "Handwritten", "same classifier as the differential universe");
    assert_eq!(
        binding.package_sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        PACKAGE_HASH
    );
    assert_eq!(
        binding.body_sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        "f0f087f01c7376a52e7728c7018da0acc70c8126eb87ac6f6d0155418cd80845"
    );
    let signature = &binding.signature;
    assert_eq!(
        (
            signature.properties_size,
            signature.properties_align,
            signature.parms_size,
            signature.num_parms,
            signature.return_value_offset,
            signature.function_flags
        ),
        (24, 4, 24, 3, 20, 2)
    );
    let shape = |fields: &[hp2_core::script_binding::ScriptFieldDescriptor]| {
        fields
            .iter()
            .map(|field| {
                assert!(
                    field.inner.is_none() && field.fixed_count.is_none(),
                    "unexpected nested field {}",
                    field.identity
                );
                (
                    field.identity,
                    field.kind,
                    field.offset,
                    field.element_size,
                    field.array_dim,
                    field.property_flags,
                    field.bit_mask,
                    field.type_identity,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shape(signature.fields),
        vec![
            (
                "HGame.HChar.HandleSpellFlipendo.spell",
                "Core.ObjectProperty",
                0,
                8,
                1,
                144,
                0,
                Some("HGame.baseSpell")
            ),
            (
                "HGame.HChar.HandleSpellFlipendo.vHitLocation",
                "Core.StructProperty",
                8,
                12,
                1,
                144,
                0,
                Some("Core.Object.Vector")
            ),
            ("HGame.HChar.HandleSpellFlipendo.ReturnValue", "Core.BoolProperty", 20, 4, 1, 1408, 1, None),
        ]
    );
    assert_eq!(
        shape(binding.receiver_fields),
        vec![
            ("Engine.Actor.Location", "Core.StructProperty", 396, 12, 1, 35, 0, Some("Core.Object.Vector")),
            ("Engine.Actor.Velocity", "Core.StructProperty", 444, 12, 1, 33, 0, Some("Core.Object.Vector")),
            ("HGame.HChar.bFlipPushable", "Core.BoolProperty", 2328, 4, 1, 1, 1, None),
            ("HGame.HChar.fFlipPushForceXY", "Core.FloatProperty", 2332, 4, 1, 1, 0, None),
            ("HGame.HChar.fFlipPushForceZ", "Core.FloatProperty", 2336, 4, 1, 1, 0, None),
            ("HGame.HPawn.PlayerHarry", "Core.ObjectProperty", 1912, 8, 1, 0, 0, Some("HGame.harry")),
        ]
    );
    assert!(
        std::ptr::fn_addr_eq(
            binding.entry,
            hp2_core::script_runtime::local_entry::<24, 4> as hp2_core::script_binding::CompiledEntry
        ),
        "frozen local entry"
    );
    assert!(
        std::ptr::fn_addr_eq(
            binding.body,
            crate::gameplay::retail::flipendo::entry as hp2_core::script_binding::CompiledBody
        ),
        "production executes authored body"
    );
}

#[test]
#[ignore = "requires frozen retail HP2_CORE_DATA_ROOT and private HP2_ARTIFACT_DIR"]
fn retail_flipendo_reference_and_authored_dispatch() {
    for (name, case) in [
        ("normal", Case::Normal),
        ("3d", Case::Direction3d),
        ("nonpushable", Case::NotPushable),
        ("zero", Case::ZeroDirection),
        ("null-harry", Case::NullHarry),
        ("subclass", Case::Subclass),
        ("reentry", Case::Reentry),
        ("native-reentry", Case::NativeReentry),
        ("error", Case::CallbackError),
        ("native-error", Case::NativeError),
    ] {
        let reference = unsafe { run_case(name, false, FlipendoTuning::default(), case) };
        let production = unsafe { run_case(name, true, FlipendoTuning::default(), case) };
        assert_eq!(production, reference, "retail VM vs authored dispatch: {name}");
        assert!(
            reference.order.starts_with(&["HChar", "HPawn"]),
            "parent dispatch before push: {name}: {reference:?}"
        );
        if matches!(case, Case::NotPushable) {
            assert_eq!(reference.velocity, INITIAL_VELOCITY);
            assert_eq!(reference.physics, 1);
            assert!(!reference.base_cleared);
            assert_eq!(reference.order, ["HChar", "HPawn"]);
        } else {
            assert_eq!(reference.physics, 2);
            assert!(reference.base_cleared);
            if matches!(case, Case::CallbackError) {
                assert_eq!(reference.order, ["HChar", "HPawn", "SetPhysics", "BaseChange"]);
            } else if matches!(case, Case::NativeError) {
                assert_eq!(
                    reference.order,
                    ["HChar", "HPawn", "SetPhysics", "BaseChange", "MultiplyVectorFloat", "Normal"]
                );
            } else {
                assert_eq!(
                    reference.order,
                    [
                        "HChar",
                        "HPawn",
                        "SetPhysics",
                        "BaseChange",
                        "MultiplyVectorFloat",
                        "Normal",
                        "SubtractVectorVector"
                    ]
                );
            }
            let expected = match case {
                Case::ZeroDirection => FVector { x: 0.0, y: 0.0, z: 100.0 },
                Case::Reentry | Case::NativeReentry => FVector { x: 0.0, y: 300.0, z: 150.0 },
                Case::CallbackError | Case::NativeError => INITIAL_VELOCITY,
                Case::Direction3d => FVector { x: 0.0, y: 120.0, z: 100.0 },
                _ => FVector { x: 200.0, y: 0.0, z: 100.0 },
            };
            assert!(
                (reference.velocity.x - expected.x).abs() < 0.001
                    && (reference.velocity.y - expected.y).abs() < 0.001
                    && (reference.velocity.z - expected.z).abs() < 0.001,
                "post-callback field reads and partial effects: {name}: {:?} != {expected:?}",
                reference.velocity
            );
        }
        assert_eq!(reference.failed, matches!(case, Case::CallbackError | Case::NativeError));
        assert_eq!(reference.result, !reference.failed);
        if matches!(case, Case::NullHarry) {
            assert!(!reference.diagnostic.is_empty(), "null Harry must report Accessed None");
        } else {
            assert!(reference.diagnostic.is_empty(), "unexpected null diagnostic: {name}");
        }
    }
    let tuned = unsafe {
        run_case("tuned", true, FlipendoTuning { horizontal_scale: 2.0, vertical_scale: 1.5 }, Case::Normal)
    };
    assert_eq!(tuned.velocity, FVector { x: 400.0, y: 0.0, z: 150.0 });
    assert!(tuned.result && !tuned.failed);
}
