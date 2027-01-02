//! Retail Engine.u conformance for the actor-animation, pawn-movement and pawn-path natives of slice S4.
//!
//! Every native in [`s4_declared_natives::DECLARATIONS`] is looked up in the real retail Engine.u and its
//! reflected declaration (index, flags, parameter layout) is compared with the table the data-free
//! owner contracts author. Then representative natives run through the real functions from an
//! interpreted caller (bytecode through the marshalling bridge) and from a compiled caller
//! (`execute_script_function`): the Sleep latent starter and its poll resume, PlayAnim with omitted
//! optional arguments and the describeSpec out parameters.
#[path = "support/fixture_assets.rs"]
mod fixture_assets;

use hp2_abi::engine::generated::{
    self, AActor, ALevelInfo, ANavigationPoint, APawn, FMeshAnimSeq, FReachSpec, FStateFrame, TArrayRaw,
    UClass, UFunction, ULevel, UMesh, UObject, UProperty, UStruct,
};
use hp2_core::array_storage::{self, Hp2ArraySlots};
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult};
use hp2_core::expression_archive::token;
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, CallValue, OutDestination};
use hp2_core::sha256::{self, Sha256Context};
use hp2_engine::EngineOwner;
use std::{fs, mem::MaybeUninit, path::Path, ptr};
mod s4_declared_natives;

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

fn hash(bytes: &[u8]) -> String {
    let mut context = MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0u8; 32];
    // SAFETY: init initializes the context; the checked length fits the API.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn copy_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

// The borrowed Vec backing a script must be detached even during unwinding.
struct Script {
    function: *mut UFunction,
    _code: Vec<u8>,
}
impl Script {
    unsafe fn new(function: *mut UFunction, mut code: Vec<u8>) -> Self {
        unsafe {
            (*function.cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        Self { function, _code: code }
    }
}
impl Drop for Script {
    fn drop(&mut self) {
        // SAFETY: the owner and function outlive this guard, including on unwind.
        unsafe {
            (*self.function.cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
        }
    }
}

unsafe fn set_array<T: Copy>(raw: *mut TArrayRaw, values: &[T]) {
    unsafe {
        array_storage::set(
            Hp2ArraySlots { data: &raw mut (*raw).data, num: &raw mut (*raw).num, max: &raw mut (*raw).max },
            values.len() as i32,
            size_of::<T>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        ptr::copy_nonoverlapping(values.as_ptr(), (*raw).data.cast(), values.len());
    }
}

fn native_call(index: u16, arguments: &[u8]) -> Vec<u8> {
    assert!((u16::from(token::FIRST_NATIVE)..4096).contains(&index));
    let mut code = if index < 256 {
        vec![index as u8]
    } else {
        vec![token::EXTENDED_NATIVE + (index >> 8) as u8, index as u8]
    };
    code.extend(arguments);
    code.push(generated::EX_EndFunctionParms as u8);
    code
}

#[allow(dead_code)]
fn bool_token(value: Option<bool>) -> u8 {
    match value {
        Some(true) => generated::EX_True as u8,
        Some(false) => generated::EX_False as u8,
        None => generated::EX_Nothing as u8,
    }
}

#[repr(align(16))]
struct ResultBytes([u8; 64]);

unsafe fn interpreted(
    access: CoreAccess<'_>,
    object: *mut UObject,
    caller: *mut UFunction,
    index: u16,
    arguments: &[u8],
) -> RuntimeResult<()> {
    unsafe {
        let mut code = native_call(index, arguments);
        code.extend([token::RETURN, generated::EX_Nothing as u8]);
        let _script = Script::new(caller, code);
        let mut result = ResultBytes([0; 64]);
        access.execute_event(object, caller, ptr::null_mut(), result.0.as_mut_ptr().cast())
    }
}

fn name_arg(name: i32) -> Vec<u8> {
    let mut code = vec![0x21];
    code.extend(name.to_le_bytes());
    code
}
fn float_arg(value: f32) -> Vec<u8> {
    let mut code = vec![0x1e];
    code.extend(value.to_le_bytes());
    code
}
fn int_arg(value: i32) -> Vec<u8> {
    let mut code = vec![0x1d];
    code.extend(value.to_le_bytes());
    code
}

#[test]
#[ignore = "requires frozen retail data and HP2_ARTIFACT_DIR"]
fn retail_engine_s4_natives_match_retail_declarations_and_both_callers() {
    let data =
        std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("explicit retail data root"));
    let root =
        std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
            .join(format!("s4-pawn-animation-natives-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    copy_tree(&data.join("System"), &root.join("System"));
    for (name, length, expected) in [
        ("Core.u", 61684, "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", 1470047, "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
    ] {
        let bytes = fs::read(root.join("System").join(name)).unwrap();
        assert_eq!(bytes.len(), length, "{name} size");
        assert_eq!(hash(&bytes), expected, "{name} frozen SHA-256");
    }
    for dir in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(dir);
        if source.is_dir() {
            crate::fixture_assets::stage(fs::canonicalize(source).unwrap(), root.join(dir)).unwrap();
        }
    }
    let owner = EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .unwrap();
    let a = owner.access();
    a.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: true,
        is_scriptable: true,
        lazy_load: false,
    });
    assert_eq!(size_of::<*mut UObject>(), 8, "this witness requires the 64-bit retail ABI");
    // SAFETY: all records belong to this live owner; scripts are detached by guards before teardown.
    unsafe {
        a.load_package(&root.join("System/Engine.u"), 1).unwrap();
        let load_class = |name: &str| {
            let class = a
                .static_load_class(
                    a.native_class("Engine.Actor").unwrap(),
                    ptr::null_mut(),
                    &name.chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                    2,
                )
                .unwrap();
            assert!(!class.is_null(), "retail {name} must load");
            class
        };
        let find = |class: *mut UClass, name: &str, kind: &str| {
            let found = a.find_field(
                class.cast(),
                a.intern_str(name, FindName::Find).unwrap(),
                a.native_class(kind).unwrap(),
            );
            assert!(!found.is_null(), "missing real {name}");
            found
        };
        let actor_class = load_class("Engine.Actor");
        let pawn_class = load_class("Engine.Pawn");
        let nav_class = load_class("Engine.NavigationPoint");
        load_class("Engine.Scout");
        load_class("Engine.PathNode");

        // ---- Declarations: the shared table equals the real retail Engine.u signatures.
        for decl in s4_declared_natives::DECLARATIONS.iter() {
            let class = load_class(decl.class);
            let function = find(class, decl.name, "Function").cast::<UFunction>();
            let label = format!("{}.{} ({})", decl.class, decl.name, decl.index);
            assert_eq!((*function).i_native, decl.index, "{label} native index");
            assert_eq!((*function).function_flags, decl.flags, "{label} function flags");
            assert_eq!((*function).parms_size as i32, decl.parms_size(), "{label} parms size");
            assert_eq!((*function).num_parms as usize, decl.params.len(), "{label} parameter count");
            assert_eq!(
                Some((*function).return_value_offset).filter(|offset| *offset != u16::MAX),
                decl.return_offset(),
                "{label} return offset"
            );
            for param in decl.params {
                let property =
                    find(function.cast(), param.name, param.kind.class_name().trim_start_matches("Core."))
                        .cast::<UProperty>();
                assert_eq!((*property).offset, param.offset, "{label}.{} offset", param.name);
                assert_eq!((*property).element_size, param.kind.size(), "{label}.{} size", param.name);
                assert_eq!((*property).array_dim, 1, "{label}.{} dimension", param.name);
                assert_eq!((*property).property_flags, param.flags, "{label}.{} flags", param.name);
                match param.kind {
                    s4_declared_natives::Kind::Object(class_name) => assert_eq!(
                        (*property.cast::<generated::UObjectProperty>()).property_class,
                        load_class(class_name).cast(),
                        "{label}.{} class",
                        param.name
                    ),
                    s4_declared_natives::Kind::Class(meta) => assert_eq!(
                        (*property.cast::<generated::UClassProperty>()).meta_class,
                        if meta.starts_with("Core.") {
                            a.native_class(meta).unwrap().cast()
                        } else {
                            load_class(meta).cast()
                        },
                        "{label}.{} meta class",
                        param.name
                    ),
                    _ => {}
                }
            }
            a.reflected_script_signature(function)
                .unwrap_or_else(|error| panic!("{label}: signature rejected: {error:?}"));
            assert!(
                hp2_engine::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS
                    .iter()
                    .flat_map(|catalog| catalog.iter())
                    .any(|spec| spec.native_index == Some(decl.index) && spec.function_name == decl.name),
                "{label} must be frame-free"
            );
        }

        // ---- World, as in the S1 retail fixture.
        let construct = |class: &str, outer: *mut UObject| {
            a.construct_object(a.native_class(class).unwrap(), outer, 0, 0, ptr::null_mut()).unwrap()
        };
        let level = construct("Engine.Level", a.transient_package()).cast::<ULevel>();
        let info = construct("Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
        let pawn = construct("Engine.Scout", level.cast()).cast::<APawn>();
        let first = construct("Engine.PathNode", level.cast()).cast::<ANavigationPoint>();
        let second = construct("Engine.PathNode", level.cast()).cast::<ANavigationPoint>();
        let actors = [info.cast::<AActor>(), pawn.cast(), first.cast(), second.cast()];
        set_array(ptr::addr_of_mut!((*level).base.actors).cast(), &actors);
        for actor in actors {
            (*actor).x_level = level.cast();
            (*actor).level = info.cast();
            (*actor).region.zone = info.cast();
        }
        (*info).set_b_begun_play(true);
        (*info).navigation_point_list = first.cast();
        (*first).next_navigation_point = second;
        for node in [first, second] {
            (*node).paths = [-1; 16];
            (*node).upstream_paths = [-1; 16];
        }
        a.initialize_execution(pawn.cast()).unwrap();
        let object = pawn.cast::<UObject>();
        let state = (*object).state_frame.cast::<FStateFrame>();

        // Interpreted-caller carrier: a real retail Engine.Actor function that is unbound, parameterless and non-native.
        let bound = hp2_engine::compiled_script::generated_registry::SCRIPT_BINDINGS
            .iter()
            .filter_map(|binding| {
                binding.identity.strip_prefix("Engine.Actor.").filter(|name| !name.contains('.'))
            })
            .filter_map(|name| a.intern_str(name, FindName::Find).ok())
            .collect::<Vec<_>>();
        let mut caller = ptr::null_mut::<UFunction>();
        let mut child = (*actor_class.cast::<UStruct>()).children.cast::<generated::UField>();
        while !child.is_null() && caller.is_null() {
            if (*child.cast::<UObject>()).class == a.native_class("Function").unwrap().cast() {
                let function = child.cast::<UFunction>();
                if (*function).function_flags & 0x400 == 0
                    && (*function).parms_size == 0
                    && (*function).return_value_offset == u16::MAX
                    && !bound.contains(&i32::from_ne_bytes((*child.cast::<UObject>()).name))
                {
                    caller = function;
                }
            }
            child = (*child).next.cast();
        }
        assert!(!caller.is_null(), "a real unbound parameterless Engine.Actor function");
        (*caller.cast::<UStruct>()).properties_size = 16;
        (*caller.cast::<UStruct>()).properties_align = 8;
        let function_of = |index: u16| -> *mut UFunction {
            let decl = s4_declared_natives::decl(index);
            find(load_class(decl.class), decl.name, "Function").cast()
        };
        let compiled = |index: u16,
                        receiver: *mut UObject,
                        presence: &[bool],
                        destinations: &[OutDestination],
                        fill: &dyn Fn(&mut hp2_core::script_call::NativeCall<'_>)| {
            let function = function_of(index);
            let signature = a.reflected_script_signature(function).unwrap();
            let mut storage = [0_u128; 4];
            let mut call = hp2_core::script_call::NativeCall::new(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
                None,
                presence,
                destinations,
            )
            .unwrap();
            call.set_caller(hp2_core::script_call::NativeCaller {
                object: receiver,
                node: function.cast(),
                offset: 0,
            });
            fill(&mut call);
            a.execute_script_function(receiver, function, &mut call).unwrap();
        };

        // ---- Sleep (256): the latent starter suspends in both callers and the production poll resumes it.
        for caller_kind in ["interpreted bridge", "compiled caller"] {
            (*state).latent_action = 0;
            (*pawn).base.latent_float = 0.;
            if caller_kind == "interpreted bridge" {
                interpreted(a, object, caller, 256, &float_arg(0.375)).unwrap();
            } else {
                compiled(256, object, &[true], &[], &|call| {
                    call.set_float(CallValue::Argument(0), 0, 0.375).unwrap()
                });
            }
            assert_eq!((*state).latent_action, 384, "{caller_kind}: retail Sleep suspends");
            assert_eq!((*pawn).base.latent_float, 0.375, "{caller_kind}");
            hp2_engine::latent_poll::poll(a, pawn.cast(), 384, 0.25).unwrap();
            assert_eq!((*state).latent_action, 384, "{caller_kind}: half-tick equality does not wake Sleep");
            assert_eq!((*pawn).base.latent_float, 0.125);
            hp2_engine::latent_poll::poll(a, pawn.cast(), 384, 0.125).unwrap();
            assert_eq!((*state).latent_action, 0, "{caller_kind}: Sleep resumes after its poll");
        }

        // ---- PlayAnim (259) with omitted optionals: identical effects from both callers (rate 1.0, tween -1.0 defaults).
        let mesh = construct("Engine.Mesh", a.transient_package()).cast::<UMesh>();
        let mut seq: FMeshAnimSeq = std::mem::zeroed();
        seq.name = a.intern_str("Run", FindName::Add).unwrap().to_ne_bytes();
        seq.group = a.intern_str("Locomotion", FindName::Add).unwrap().to_ne_bytes();
        seq.num_frames = 8;
        seq.rate = 16.;
        set_array(ptr::addr_of_mut!((*mesh).anim_seqs).cast(), &[seq]);
        (*pawn).base.mesh = mesh.cast();
        let run = i32::from_ne_bytes(seq.name);
        let observe = || {
            (
                (*pawn).base.anim_sequence,
                (*pawn).base.anim_rate.to_bits(),
                (*pawn).base.anim_last.to_bits(),
                (*pawn).base.tween_rate.to_bits(),
                (*pawn).base.b_anim_loop(),
                (*pawn).base.b_anim_move(),
            )
        };
        let reset = || {
            (*pawn).base.anim_sequence = [0; 4];
            (*pawn).base.anim_rate = 0.;
            (*pawn).base.anim_last = 0.;
            (*pawn).base.tween_rate = 0.;
            (*pawn).base.set_b_anim_loop(false);
            (*pawn).base.set_b_anim_move(false);
            (*pawn).base.anim_frame = 0.;
        };
        reset();
        let mut arguments = name_arg(run);
        arguments.truncate(arguments.len());
        interpreted(a, object, caller, 259, &arguments).unwrap();
        let bridged = observe();
        assert_eq!(
            f32::from_bits(bridged.1),
            2.,
            "retail PlayAnim default Rate 1.0 against a 16 fps/8 frame sequence"
        );
        reset();
        compiled(259, object, &[true, false, false, false, false], &[], &|call| {
            call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap()
        });
        assert_eq!(
            observe(),
            bridged,
            "compiled PlayAnim with omitted optionals equals the interpreted bridge"
        );
        assert_eq!((*pawn).base.anim_sequence, seq.name);
        reset();
        let mut arguments = name_arg(run);
        arguments.extend(float_arg(0.5));
        interpreted(a, object, caller, 259, &arguments).unwrap();
        let bridged = observe();
        reset();
        compiled(259, object, &[true, true, false, false, false], &[], &|call| {
            call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap();
            call.set_float(CallValue::Argument(1), 0, 0.5).unwrap();
        });
        assert_eq!(
            observe(),
            bridged,
            "compiled PlayAnim with a supplied Rate equals the interpreted bridge"
        );
        assert_eq!(f32::from_bits(bridged.1), 1.);

        // ---- describeSpec (519): out parameters bound to receiver fields (interpreted) or destinations (compiled).
        let mut spec: FReachSpec = std::mem::zeroed();
        spec.start = first.cast();
        spec.end = second.cast();
        spec.reach_flags = 9;
        spec.distance = 123;
        set_array(ptr::addr_of_mut!((*level).reach_specs), &[spec]);
        (*first).paths[0] = 0;
        let field = |class: *mut UClass, name: &str, kind: &str| {
            let property = find(class, name, kind);
            let mut code = vec![0x01];
            code.extend((*property.cast::<UObject>()).index.to_le_bytes());
            code
        };
        let base_field = ptr::addr_of_mut!((*first).base.base).cast::<u8>();
        let owner_field = ptr::addr_of_mut!((*first).base.owner).cast::<u8>();
        let net_tag = ptr::addr_of_mut!((*first).base.net_tag).cast::<u8>();
        let cost = ptr::addr_of_mut!((*first).cost).cast::<u8>();
        for index in [-1_i32, 0, 1] {
            let (start, end, flags, distance) =
                if index == 0 { (first as usize, second as usize, 9, 123) } else { (0, 0, 0, 0) };
            (*first).base.base = ptr::null_mut();
            (*first).base.owner = ptr::null_mut();
            (*first).base.net_tag = -5;
            (*first).cost = -6;
            let mut arguments = int_arg(index);
            arguments.extend(field(actor_class, "Base", "ObjectProperty"));
            arguments.extend(field(actor_class, "Owner", "ObjectProperty"));
            arguments.extend(field(actor_class, "NetTag", "IntProperty"));
            arguments.extend(field(nav_class, "Cost", "IntProperty"));
            interpreted(a, first.cast(), caller, 519, &arguments).unwrap();
            let bridged = (
                (*first).base.base as usize,
                (*first).base.owner as usize,
                (*first).base.net_tag,
                (*first).cost,
            );
            assert_eq!(
                bridged,
                (start, end, flags, distance),
                "interpreted describeSpec({index}) on the real retail declaration"
            );
            let destinations = [(1, base_field, 8), (2, owner_field, 8), (3, net_tag, 4), (4, cost, 4)].map(
                |(argument, address, len)| OutDestination {
                    argument,
                    storage: CallStorage { address, len },
                    bit_mask: 0,
                },
            );
            (*first).base.base = ptr::null_mut();
            (*first).base.owner = ptr::null_mut();
            (*first).base.net_tag = -5;
            (*first).cost = -6;
            compiled(519, first.cast(), &[true, true, true, true, true], &destinations, &|call| {
                call.set_int(CallValue::Argument(0), 0, index).unwrap()
            });
            assert_eq!(
                (
                    (*first).base.base as usize,
                    (*first).base.owner as usize,
                    (*first).base.net_tag,
                    (*first).cost
                ),
                bridged,
                "compiled describeSpec({index}) equals the interpreted bridge"
            );
        }
        let _ = (second, pawn_class);
    }
    fs::write(root.join("report.txt"), "data_profile=data-retail\nall_29_declarations_match_retail_Engine_u=ok\nSleep_latent_resume_two_callers=ok\nPlayAnim_omitted_optionals_two_callers=ok\ndescribeSpec_out_parameters_two_callers=ok\n").unwrap();
    owner.shutdown().unwrap();
}
