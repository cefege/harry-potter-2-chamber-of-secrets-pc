//! Frozen authored-empty declarations through the real reference and production owners.
use std::{cell::Cell, fs, path::PathBuf, ptr};

use crate::compiled_script::generated_registry::SCRIPT_BINDINGS;
use hp2_abi::engine::generated::{AActor, ALevelInfo, TArrayRaw, UFunction, UObject};
use hp2_core::{
    core_access::{
        CompiledCallPhase, CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult, VmObservation,
    },
    name_owner::FindName,
    script_binding::{ScriptBindingDescriptor, ScriptFieldDescriptor},
    sha256::{self, Sha256Context},
};

const BODY_SHA: [u8; 32] = [
    0x85, 0x53, 0xb4, 0x2f, 0x63, 0x2b, 0xfb, 0x7f, 0xa1, 0xf4, 0x36, 0xce, 0x6f, 0x69, 0x7b, 0xf2, 0x38,
    0xfc, 0xb5, 0xc1, 0x1e, 0xf9, 0x01, 0x00, 0x13, 0x84, 0x59, 0x63, 0x9a, 0x6e, 0x57, 0xd3,
];
const PARM: u64 = 0x80;
const OUT: u64 = 0x100;
const RETURN: u64 = 0x400;

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static COUNTS: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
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
    Ok(())
}
fn wide(s: &str) -> Vec<u32> {
    s.chars().map(u32::from).chain([0]).collect()
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut state = std::mem::MaybeUninit::<Sha256Context>::uninit();
    let mut out = [0; 32];
    // SAFETY: the state and output have the required sizes and package lengths fit u32.
    unsafe {
        sha256::init(state.as_mut_ptr());
        sha256::update(state.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(out.as_mut_ptr(), state.as_mut_ptr());
    }
    out
}
fn stage(compiled: bool, bindings: &[&ScriptBindingDescriptor]) -> PathBuf {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"))
        .join(format!("authored-empty-{compiled}-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh");
    fs::create_dir_all(root.join("System")).unwrap();
    for entry in fs::read_dir(data.join("System")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            let dest = root.join("System").join(entry.file_name());
            if entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".u") {
                crate::fixture_assets::stage(fs::canonicalize(entry.path()).unwrap(), dest).unwrap();
            } else {
                fs::copy(entry.path(), dest).unwrap();
            }
        }
    }
    for dir in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(dir);
        if source.is_dir() {
            crate::fixture_assets::stage(fs::canonicalize(source).unwrap(), root.join(dir)).unwrap();
        }
    }
    let core = fs::read(root.join("System/Core.u")).expect("frozen Core");
    assert_eq!(
        digest(&core),
        [
            0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d,
            0x86, 0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b
        ]
    );
    let mut checked = std::collections::HashMap::new();
    for binding in bindings {
        let package = binding.identity.split('.').next().unwrap();
        let hash = checked.entry(package).or_insert_with(|| {
            digest(&fs::read(root.join("System").join(format!("{package}.u"))).expect("frozen package"))
        });
        assert_eq!(*hash, binding.package_sha256, "{} package identity", binding.identity);
    }
    root
}

// Aligned, zero-constructed storage for the reflected parameter prefix and result.
struct Buffer(Vec<u128>);
impl Buffer {
    fn new(size: usize) -> Self {
        Self(vec![0; size.div_ceil(16) + 1])
    }
    fn address(&mut self) -> *mut u8 {
        self.0.as_mut_ptr().cast()
    }
}

// The sole managed parameter kind in this frozen slice is FString. Its owner
// remains alive until every call and out copyback has completed.
unsafe fn initialize(access: CoreAccess<'_>, base: *mut u8, field: &ScriptFieldDescriptor, seed: bool) {
    for index in 0..field.array_dim {
        let address = unsafe { base.add(field.offset + index * field.element_size) };
        if field.kind == "Core.StrProperty" {
            if seed {
                unsafe {
                    access.assign_fstring(address.cast(), &[0x3a9, 0x732b, 0]).expect("owned FString input")
                };
            }
        } else if seed {
            match field.kind {
                "Core.FloatProperty" | "Core.IntProperty" => unsafe {
                    address.cast::<u32>().write_unaligned(0x3f40_0000)
                },
                "Core.BoolProperty" => unsafe { address.cast::<u32>().write_unaligned(field.bit_mask) },
                "Core.ByteProperty" => unsafe { address.write(1) },
                "Core.NameProperty" => {
                    let name = access.intern_str("Actor", FindName::Find).expect("canonical name");
                    unsafe { address.cast::<i32>().write_unaligned(name) };
                }
                "Core.StructProperty" => {
                    // All inventoried struct parameters are Vector, Rotator or Region,
                    // each composed solely of four-byte numeric values.
                    assert_eq!(field.element_size % 4, 0);
                    for i in 0..field.element_size / 4 {
                        unsafe { address.add(i * 4).cast::<u32>().write_unaligned(0x3f40_0000 + i as u32) };
                    }
                }
                "Core.ObjectProperty" | "Core.ClassProperty" => {} // null is a valid typed reference
                other => panic!("unexpected frozen parameter kind {other}"),
            }
        }
    }
}
unsafe fn snapshot(base: *mut u8, field: &ScriptFieldDescriptor) -> Vec<u8> {
    let mut result = Vec::new();
    for index in 0..field.array_dim {
        let address = unsafe { base.add(field.offset + index * field.element_size) };
        if field.kind == "Core.StrProperty" {
            let value = unsafe { address.cast::<TArrayRaw>().read_unaligned() };
            assert!(value.num >= 0 && value.max >= value.num);
            for i in 0..value.num as usize {
                let unit = unsafe { value.data.cast::<u32>().add(i).read_unaligned() };
                result.extend(unit.to_le_bytes());
            }
        } else {
            for i in 0..field.element_size {
                result.push(unsafe { address.add(i).read() });
            }
        }
    }
    result
}
unsafe fn destroy(access: CoreAccess<'_>, base: *mut u8, field: &ScriptFieldDescriptor) {
    if field.kind == "Core.StrProperty" {
        for i in 0..field.array_dim {
            unsafe {
                access
                    .destroy_owned_fstring(base.add(field.offset + i * field.element_size).cast())
                    .expect("destroy caller FString")
            };
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    values: Vec<Vec<u8>>,
    result: Option<Vec<u8>>,
    outs: Vec<Vec<u8>>,
}

unsafe fn invoke(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    binding: &ScriptBindingDescriptor,
    compiled: bool,
    separate_result: bool,
    seed_return: bool,
) -> Outcome {
    let sig = &binding.signature;
    let mut params = Buffer::new(sig.parms_size as usize);
    let base = params.address();
    let fields: Vec<_> = sig.fields.iter().filter(|f| f.property_flags & PARM != 0).collect();
    for field in &fields {
        unsafe { initialize(access, base, field, field.property_flags & RETURN == 0 || seed_return) };
    }
    let args: Vec<_> = fields.iter().copied().filter(|f| f.property_flags & RETURN == 0).collect();
    let ret = fields.iter().copied().find(|f| f.property_flags & RETURN != 0);
    let before: Vec<_> = args.iter().map(|f| unsafe { snapshot(base, f) }).collect();
    let mut return_buffer = Buffer::new(ret.map_or(0, |f| f.element_size * f.array_dim));
    let return_address = return_buffer.address();
    if separate_result && let Some(field) = ret {
        let mut descriptor = *field;
        descriptor.offset = 0;
        unsafe { initialize(access, return_address, &descriptor, seed_return) };
    }
    let result = if separate_result && ret.is_some() { return_address.cast() } else { ptr::null_mut() };
    COUNTS.set([0; 2]);
    TARGET.set(function);
    // SAFETY: the canonical receiver and function remain live; the parameter
    // prefix and optional result contain initialized reflected values.
    unsafe {
        access
            .execute_event(receiver, function, base.cast(), result)
            .unwrap_or_else(|error| panic!("{}: {error}", binding.identity))
    };
    assert_eq!(COUNTS.get(), if compiled { [0, 1] } else { [1, 0] }, "{} selected backend", binding.identity);
    let values: Vec<_> = args.iter().map(|f| unsafe { snapshot(base, f) }).collect();
    assert_eq!(values, before, "{} preserves typed arguments", binding.identity);
    let outs = args
        .iter()
        .enumerate()
        .filter(|(_, f)| f.property_flags & OUT != 0)
        .map(|(index, _)| values[index].clone())
        .collect();
    let result = ret.map(|field| {
        if separate_result {
            let mut descriptor = *field;
            descriptor.offset = 0;
            unsafe { snapshot(return_address, &descriptor) }
        } else {
            unsafe { snapshot(base, field) }
        }
    });
    if let Some(value) = &result
        && !seed_return
    {
        assert!(value.iter().all(|byte| *byte == 0), "{} initialized default return", binding.identity);
    }
    for field in &fields {
        unsafe { destroy(access, base, field) };
    }
    if separate_result && let Some(field) = ret {
        let mut descriptor = *field;
        descriptor.offset = 0;
        unsafe { destroy(access, return_address, &descriptor) };
    }
    Outcome { values, result, outs }
}

// Concrete frozen descendants and complete ancestry evidence are retained in
// authored-empty-01/source-audit.json. None changes the declaring UFunction.
fn concrete_actor(class: &str) -> Option<&'static str> {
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

fn run(compiled: bool, bindings: &[&ScriptBindingDescriptor]) -> Vec<(String, [Outcome; 4])> {
    let root = stage(compiled, bindings);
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
        // SAFETY: this owner is confined to a private frozen-profile comparison.
        unsafe { crate::EngineOwner::new_for_script_reference(options) }
    }
    .expect("retail Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    // Canonical actor instances require the same begun-play event admission as
    // ordinary game actors, including a live LevelInfo.
    let (world, level) = unsafe {
        let world = access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("fixture level");
        let level = access
            .construct_object(access.native_class("Engine.LevelInfo").unwrap(), world, 0, 0, ptr::null_mut())
            .expect("fixture level info")
            .cast::<ALevelInfo>();
        (*level).set_b_begun_play(true);
        (world, level)
    };
    let mut actors = std::collections::HashMap::new();
    access.set_vm_observer(Some(observe));
    let mut outcomes = Vec::with_capacity(bindings.len());
    let mut unavailable = Vec::new();
    for binding in bindings {
        let mut parts = binding.identity.split('.');
        let class_name = format!("{}.{}", parts.next().unwrap(), parts.next().unwrap());
        // Loading the complete function path resolves state-scoped declarations by
        // their actual UState outer, rather than class-global name lookup.
        let (class, function) = unsafe {
            let class = access
                .static_load_class(
                    access.native_class("Object").unwrap(),
                    ptr::null_mut(),
                    &wide(&class_name),
                    1,
                )
                .unwrap_or_else(|e| panic!("{class_name}: {e}"));
            let function = access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &wide(binding.identity),
                    1,
                )
                .unwrap_or_else(|e| panic!("{}: {e}", binding.identity))
                .cast::<UFunction>();
            (class, function)
        };
        assert!(!class.is_null() && !function.is_null(), "{} canonical target", binding.identity);
        let is_actor = unsafe {
            hp2_core::object_model::is_child_of(
                class.cast(),
                access.native_class("Engine.Actor").unwrap().cast(),
            )
        };
        let receiver_class = if is_actor && unsafe { (*class).class_flags & 1 != 0 } {
            match concrete_actor(&class_name) {
                Some(name) => {
                    let concrete = unsafe {
                        access.static_load_class(
                            access.native_class("Engine.Actor").unwrap(),
                            ptr::null_mut(),
                            &wide(name),
                            1,
                        )
                    }
                    .unwrap_or_else(|e| panic!("{name} concrete receiver: {e}"));
                    assert!(!concrete.is_null() && unsafe { (*concrete).class_flags & 1 == 0 });
                    assert!(
                        unsafe { hp2_core::object_model::is_child_of(concrete.cast(), class.cast()) },
                        "{name} must descend from {class_name}"
                    );
                    concrete
                }
                None if class_name == "Engine.Pickup" || class_name == "Engine.VoicePack" => {
                    unavailable.push(binding.identity);
                    continue;
                }
                None => panic!("{class_name}: unclassified abstract Actor receiver"),
            }
        } else {
            class
        };
        let receiver = if is_actor {
            *actors.entry(receiver_class as usize).or_insert_with(|| unsafe {
                let object = access
                    .construct_object(receiver_class, world, 0, 0, ptr::null_mut())
                    .unwrap_or_else(|e| panic!("{class_name} canonical actor: {e}"));
                (*object.cast::<AActor>()).level = level.cast();
                (*object.cast::<AActor>()).x_level = world.cast();
                object
            })
        } else {
            unsafe { access.default_object(class).expect("canonical class default") }
        };
        assert!(!receiver.is_null(), "{} canonical receiver", binding.identity);
        let first = unsafe { invoke(access, receiver, function, binding, compiled, false, false) };
        let second = unsafe { invoke(access, receiver, function, binding, compiled, true, false) };
        let seeded_inline = unsafe { invoke(access, receiver, function, binding, compiled, false, true) };
        let seeded_separate = unsafe { invoke(access, receiver, function, binding, compiled, true, true) };
        outcomes.push((binding.identity.to_owned(), [first, second, seeded_inline, seeded_separate]));
    }
    unavailable.sort_unstable();
    assert_eq!(
        unavailable,
        [
            "Engine.Pickup.PickupFunction",
            "Engine.Pickup.UseCharge",
            "Engine.VoicePack.ClientInitialize",
            "Engine.VoicePack.PlayerSpeech"
        ],
        "every declaration without a concrete frozen receiver must be explicitly classified"
    );
    eprintln!("unqualified: no non-abstract frozen Actor descendant for {unavailable:?}");
    assert_eq!(outcomes.len(), 572, "all remaining declarations require genuine execution");
    access.set_vm_observer(None);
    owner.shutdown().expect("retail owner shutdown");
    outcomes
}

#[test]
#[ignore = "requires complete authored-empty production registry, frozen retail data and private artifacts"]
fn retail_authored_empty_vm_and_production_match() {
    let bindings: Vec<_> = SCRIPT_BINDINGS.iter().filter(|binding| binding.body_sha256 == BODY_SHA).collect();
    assert_eq!(bindings.len(), 576, "complete authored-empty production catalog required");
    let reference = run(false, &bindings);
    let compiled = run(true, &bindings);
    assert_eq!(compiled, reference, "frozen VM versus production typed parameters, returns and out values");
}
