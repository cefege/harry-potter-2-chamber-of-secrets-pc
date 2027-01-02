//! Frozen Core.Object VM-versus-production differential; requires the retail profile.
use hp2_abi::engine::generated::UFunction;
use hp2_core::{
    compiled_script::generated_registry::SCRIPT_BINDINGS,
    core_access::{
        CompiledCallPhase, CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult, VmObservation,
    },
    name_owner::FindName,
    script_call::{CallStorage, NativeCall, OutDestination},
    sha256::{self, Sha256Context},
};
use std::{cell::Cell, fs, mem::MaybeUninit, path::PathBuf, ptr};

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static PLANE_F: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static TARGET_COUNTS: Cell<[usize; 2]> = const { Cell::new([0, 0]) };
    static PLANE_COUNTS: Cell<[usize; 2]> = const { Cell::new([0, 0]) };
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
        let mut n = TARGET_COUNTS.get();
        n[backend] += 1;
        TARGET_COUNTS.set(n);
    }
    if function == PLANE_F.get() {
        let mut n = PLANE_COUNTS.get();
        n[backend] += 1;
        PLANE_COUNTS.set(n);
    }
    Ok(())
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut state = MaybeUninit::<Sha256Context>::uninit();
    let mut result = [0; 32];
    // SAFETY: state and digest have the sizes required by the SHA owner.
    unsafe {
        sha256::init(state.as_mut_ptr());
        sha256::update(state.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(result.as_mut_ptr(), state.as_mut_ptr());
    }
    result
}
fn stage(compiled: bool) -> PathBuf {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail data root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"))
        .join(format!("core-object-{compiled}-{}", std::process::id()));
    assert!(!root.exists(), "fresh profile directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    for entry in fs::read_dir(data.join("System")).unwrap() {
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
    let core = fs::read(root.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(
        hash(&core),
        [
            0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d,
            0x86, 0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b
        ]
    );
    root
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Observation {
    parameters: [u32; 12],
    result: [u32; 4],
    out: [u32; 4],
    target: [usize; 2],
    plane: [usize; 2],
}

fn run(compiled: bool) -> Vec<Observation> {
    let root = stage(compiled);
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
        // SAFETY: private frozen retail differential; never a game launch.
        unsafe { crate::EngineOwner::new_for_script_reference(options) }
    }
    .expect("create retail Engine owner");
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    let wide: Vec<u32> = "Core.SimpleCommandlet".chars().map(u32::from).chain([0]).collect();
    // SAFETY: the owning graph, retail names and package paths are live throughout.
    unsafe {
        access
            .static_load_class(access.native_class("Commandlet").unwrap(), ptr::null_mut(), &wide, 1)
            .unwrap();
    }
    let class = access.native_class("Object").unwrap();
    let find = |name: &str| unsafe {
        access
            .find_field(
                class.cast(),
                access.intern_str(name, FindName::Find).unwrap(),
                access.native_class("Function").unwrap(),
            )
            .cast::<UFunction>()
    };
    let object = unsafe {
        access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap()
    };
    PLANE_F.set(find("PlaneF"));
    assert!(!PLANE_F.get().is_null());
    access.set_vm_observer(Some(observe));
    let mut observations = Vec::new();
    for (name, args, returns, out, virtual_plane) in [
        ("Vec", 3, 3, false, false),
        ("VSize2D", 1, 1, false, false),
        ("PlaneF", 4, 4, false, false),
        ("PlaneV", 2, 4, false, false),
        ("PlaneC", 1, 4, false, false),
        ("Add_PlanePlane", 2, 4, false, true),
        ("AddEqual_PlanePlane", 2, 4, true, false),
        ("Subtract_PlanePlane", 2, 4, false, true),
        ("SubtractEqual_PlanePlane", 2, 4, true, false),
        ("Multiply_PlaneFloat", 2, 4, false, true),
        ("MultiplyEqual_PlaneFloat", 2, 4, true, false),
        ("BeginState", 0, 0, false, false),
        ("EndState", 0, 0, false, false),
    ] {
        let identity = format!("Core.Object.{name}");
        let signature = &SCRIPT_BINDINGS
            .iter()
            .find(|b| b.identity == identity)
            .expect("production Core binding")
            .signature;
        let function = find(name);
        assert!(!function.is_null(), "{name}");
        TARGET.set(function);
        for input in [
            [
                0x3f80_0000,
                0xc000_0000,
                0x4040_0000,
                0x4080_0000,
                0x3f00_0000,
                0xbf80_0000,
                0x4000_0000,
                0x3e80_0000,
            ],
            [
                0x8000_0000,
                0x0000_0001,
                0x7f80_0000,
                0xff7f_ffff,
                0x4000_0000,
                0x3f80_0000,
                0xff80_0000,
                0x0000_0000,
            ],
            [
                0x7fc0_1234,
                0xbf00_0000,
                0x0000_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x4000_0000,
                0x4040_0000,
                0x4080_0000,
            ],
        ] {
            // Ordinary separate return, ignored return, and return aliased with the out destination.
            for mode in 0..3 {
                let mut params = [0u32; 12];
                params[..8].copy_from_slice(&input);
                let mut result = [0x5a5a_5a5a; 4];
                let mut destination = [0xa5a5_a5a5; 4];
                let result_ptr =
                    if mode == 2 && out { destination.as_mut_ptr() } else { result.as_mut_ptr() };
                let result_storage = if returns == 0 {
                    None
                } else {
                    Some(CallStorage { address: result_ptr.cast(), len: returns * 4 })
                };
                let destinations = [OutDestination {
                    argument: 0,
                    storage: CallStorage { address: destination.as_mut_ptr().cast(), len: 16 },
                    bit_mask: 0,
                }];
                let present = [true; 4];
                TARGET_COUNTS.set([0; 2]);
                PLANE_COUNTS.set([0; 2]);
                if mode == 1 {
                    // A null ProcessEvent result exercises the owner's ignored-return path.
                    unsafe {
                        access
                            .execute_event(object, function, params.as_mut_ptr().cast(), ptr::null_mut())
                            .expect("retail event with ignored return")
                    };
                } else {
                    let mut call = unsafe {
                        NativeCall::new(
                            signature,
                            CallStorage {
                                address: params.as_mut_ptr().cast(),
                                len: signature.parms_size as usize,
                            },
                            result_storage,
                            &present[..args],
                            if out { &destinations } else { &[] },
                        )
                        .unwrap()
                    };
                    unsafe {
                        access
                            .execute_script_function(object, function, &mut call)
                            .expect("retail nested call")
                    };
                }
                let target = TARGET_COUNTS.get();
                let plane = PLANE_COUNTS.get();
                assert_eq!(target, if compiled { [0, 1] } else { [1, 0] }, "{name}: genuine backend");
                let expected_plane = usize::from(virtual_plane || name == "PlaneF");
                assert_eq!(
                    plane,
                    if compiled { [0, expected_plane] } else { [expected_plane, 0] },
                    "{name}: virtual PlaneF dispatch"
                );
                observations.push(Observation {
                    parameters: params,
                    result,
                    out: destination,
                    target: [target[0] + target[1], 0],
                    plane: [plane[0] + plane[1], 0],
                });
            }
        }
    }
    access.set_vm_observer(None);
    owner.shutdown().unwrap();
    observations
}

#[test]
#[ignore = "requires explicit frozen retail data and private artifacts"]
fn retail_object_vm_and_compiled_match() {
    let vm = run(false);
    let compiled = run(true);
    assert_eq!(compiled, vm, "retail parameter, out and result bits");
}
