//! Frame-free Engine natives against their frozen frame adapters, through retail Engine.u bindings.
//!
//! `Actor.SetCollision` (indexed 262, three optional bools) and `Pawn.FindBestInventoryPath`
//! (indexed 540, out float plus bool, object return) are called from interpreted bytecode through
//! the marshalling bridge and from a compiled caller through `execute_script_function`. Both are
//! compared with verbatim copies of the removed frame handlers.
#[path = "support/fixture_assets.rs"]
mod fixture_assets;

use hp2_abi::engine::generated::{
    self, AActor, ALevelInfo, ANavigationPoint, APawn, FFrame, TArrayRaw, UClass, UFunction, ULevel, UObject,
    UProperty, UStruct,
};
use hp2_core::array_storage::{self, Hp2ArraySlots};
use hp2_core::canonical_vm_native::{finish_arguments, step_argument, step_argument_out};
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult};
use hp2_core::expression_archive::token;
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, CallValue, NativeCall, OutDestination};
use hp2_core::sha256::{self, Sha256Context};
use hp2_engine::EngineOwner;
use std::{ffi::c_void, fs, mem::MaybeUninit, path::Path, ptr};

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

fn field(opcode: u8, object: *mut UObject) -> Vec<u8> {
    let mut code = vec![opcode];
    // SAFETY: this fixture only passes live canonical records.
    code.extend(unsafe { (*object).index }.to_le_bytes());
    code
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

fn bool_token(value: Option<bool>) -> u8 {
    match value {
        Some(true) => generated::EX_True as u8,
        Some(false) => generated::EX_False as u8,
        None => generated::EX_Nothing as u8,
    }
}

// Frozen copy of the removed `engine_vm_native::set_collision` frame adapter. The fixture level has
// no collision hash, so the hash remove/add steps of `set_collision_with_ops` are no-ops here.
unsafe fn frame_set_collision(
    access: CoreAccess<'_>,
    object: *mut UObject,
    frame: *mut FFrame,
    _result: *mut c_void,
) -> RuntimeResult<()> {
    let actor = object.cast::<AActor>();
    let mut collide_actors = unsafe { u32::from((*actor).b_collide_actors()) };
    let mut block_actors = unsafe { u32::from((*actor).b_block_actors()) };
    let mut block_players = unsafe { u32::from((*actor).b_block_players()) };
    unsafe {
        step_argument(access, frame, (&raw mut collide_actors).cast())?;
        step_argument(access, frame, (&raw mut block_actors).cast())?;
        step_argument(access, frame, (&raw mut block_players).cast())?;
        finish_arguments(access, frame)?;
        (*actor).set_b_collide_actors(collide_actors != 0);
        (*actor).set_b_block_actors(block_actors != 0);
        (*actor).set_b_block_players(block_players != 0);
    }
    Ok(())
}

// Frozen copy of the removed `pawn_path_vm_native::inventory_path` frame adapter.
unsafe fn frame_inventory_path(
    access: CoreAccess<'_>,
    object: *mut UObject,
    frame: *mut FFrame,
    result: *mut c_void,
) -> RuntimeResult<()> {
    unsafe {
        let mut weight = 0_f32;
        let mut predict = 0_i32;
        let weight_out = step_argument_out(access, frame, (&raw mut weight).cast())?.cast::<f32>();
        step_argument(access, frame, (&raw mut predict).cast())?;
        finish_arguments(access, frame)?;
        let initial = weight_out.read_unaligned();
        hp2_engine::pawn_native_move::clock_find_path_begin(object.cast()).unwrap();
        let value = hp2_engine::pawn_native_move_owner::find_best_inventory_path(
            access,
            object.cast::<APawn>(),
            initial,
            predict != 0,
            weight_out,
        )?;
        hp2_engine::pawn_native_move::clock_find_path_end(object.cast()).unwrap();
        result.cast::<*mut c_void>().write_unaligned(value);
        Ok(())
    }
}

type FrameHandler = unsafe fn(CoreAccess<'_>, *mut UObject, *mut FFrame, *mut c_void) -> RuntimeResult<()>;

unsafe fn frame_reference(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    object: *mut UObject,
    handler: FrameHandler,
    arguments: &[u8],
    result: *mut c_void,
) -> RuntimeResult<()> {
    unsafe {
        let mut code = arguments.to_vec();
        code.push(generated::EX_EndFunctionParms as u8);
        let length = code.len();
        let _script = Script::new(function, code);
        let start = (*function.cast::<UStruct>()).script.data.cast::<u8>();
        let mut frame = FFrame {
            node: function.cast(),
            object: object.cast(),
            code: start,
            locals: ptr::null_mut(),
            parent: ptr::null_mut(),
        };
        handler(access, object, &raw mut frame, result)?;
        assert_eq!(frame.code, start.add(length), "frame reference consumes its arguments and terminator");
        Ok(())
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

#[test]
#[ignore = "requires frozen retail data and HP2_ARTIFACT_DIR"]
fn retail_engine_frame_free_natives_match_their_frame_adapters() {
    let data =
        std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("explicit retail data root"));
    let root =
        std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
            .join(format!("frame-free-engine-natives-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    copy_tree(&data.join("System"), &root.join("System"));
    // The selected entries of the frozen 20261114T105729Z manifest, not an overlay label.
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
    // The production frozen-retail owner: the interpreted caller below is a real retail Engine.Actor function.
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
        let actor_class = load_class("Engine.Actor");
        let pawn_class = load_class("Engine.Pawn");
        // Pawn and NavigationPoint are abstract in retail Engine.u: use their concrete subclasses as fixtures.
        load_class("Engine.Scout");
        load_class("Engine.PathNode");
        let find = |class: *mut UClass, name: &str, kind: &str| {
            let found = a.find_field(
                class.cast(),
                a.intern_str(name, FindName::Find).unwrap(),
                a.native_class(kind).unwrap(),
            );
            assert!(!found.is_null(), "missing real {name}");
            found
        };
        let set_collision = find(actor_class, "SetCollision", "Function").cast::<UFunction>();
        let inventory = find(pawn_class, "FindBestInventoryPath", "Function").cast::<UFunction>();
        for (function, name, index) in
            [(set_collision, "SetCollision", 262), (inventory, "FindBestInventoryPath", 540)]
        {
            assert_eq!((*function).i_native, index, "{name} native index");
            assert_ne!((*function).function_flags & 0x400, 0, "{name} is a declared native");
            assert!(
                hp2_engine::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS
                    .iter()
                    .flat_map(|catalog| catalog.iter())
                    .any(|spec| spec.native_index == Some(index) && spec.function_name == name),
                "{name} must be frame-free"
            );
        }
        let latent_float = find(actor_class, "LatentFloat", "FloatProperty").cast::<UProperty>();

        // World: Level, LevelInfo, a Pawn and two navigation points, as in the data-free path fixture.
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
        }
        // Actor events are admitted only once the level has begun play.
        (*info).set_b_begun_play(true);
        assert!((*level).hash.is_null(), "frozen SetCollision reference assumes no collision hash");
        (*info).navigation_point_list = first.cast();
        (*first).next_navigation_point = second;
        for node in [first, second] {
            (*node).visited_weight = 13;
            (*node).next_ordered = second;
            (*node).prev_ordered = first;
            (*node).set_b_end_point(true);
            (*node).set_b_special_cost(false);
            (*node).paths = [-1; 16];
            (*node).upstream_paths = [-1; 16];
        }
        let object = pawn.cast::<UObject>();

        // The frozen-retail owner admits only functions exported by the loaded package, so the interpreted caller is a
        // real retail Engine.Actor script function with no parameters and no compiled binding; its body is replaced by
        // the Script guard and its locals widened to the fixture scratch (a private copy of Engine.u).
        let bound = hp2_engine::compiled_script::generated_registry::SCRIPT_BINDINGS
            .iter()
            .filter_map(|binding| {
                binding.identity.strip_prefix("Engine.Actor.").filter(|name| !name.contains('.'))
            })
            .filter_map(|name| a.intern_str(name, FindName::Find).ok())
            .collect::<Vec<_>>();
        let mut carriers = Vec::new();
        let mut child = (*actor_class.cast::<UStruct>()).children.cast::<generated::UField>();
        while !child.is_null() && carriers.len() < 2 {
            if (*child.cast::<UObject>()).class == a.native_class("Function").unwrap().cast() {
                let function = child.cast::<UFunction>();
                if (*function).function_flags & 0x400 == 0
                    && (*function).parms_size == 0
                    && (*function).return_value_offset == u16::MAX
                    && !bound.contains(&i32::from_ne_bytes((*child.cast::<UObject>()).name))
                {
                    carriers.push(function);
                }
            }
            child = (*child).next.cast();
        }
        assert_eq!(carriers.len(), 2, "two real unbound parameterless Engine.Actor functions");
        // The frame reference also needs a frozen-provenance node: the second carrier hosts its argument bytes.
        let (caller, reference_node) = (carriers[0], carriers[1]);
        for function in [caller, reference_node] {
            (*function.cast::<UStruct>()).properties_size = 16;
            (*function.cast::<UStruct>()).properties_align = 8;
        }
        let collide_property = find(actor_class, "bCollideActors", "BoolProperty");

        // ---- Actor.SetCollision: optional presence and defaults.
        let flags = |pawn: *mut APawn| {
            ((*pawn).base.b_collide_actors(), (*pawn).base.b_block_actors(), (*pawn).base.b_block_players())
        };
        // (initial flags, SetCollision arguments, expected flags)
        type SetCollisionCase = ([bool; 3], [Option<bool>; 3], [bool; 3]);
        let cases: [SetCollisionCase; 8] = [
            ([true, true, true], [None, None, None], [true, true, true]),
            ([true, true, true], [Some(false), None, None], [false, true, true]),
            ([true, true, true], [None, Some(false), None], [true, false, true]),
            ([true, true, true], [None, None, Some(false)], [true, true, false]),
            ([false, true, false], [Some(true), None, Some(true)], [true, true, true]),
            ([true, false, true], [Some(false), Some(false), Some(false)], [false, false, false]),
            ([false, false, false], [Some(true), Some(true), Some(true)], [true, true, true]),
            ([false, true, true], [None, Some(true), None], [false, true, true]),
        ];
        let set_state = |state: [bool; 3]| {
            (*pawn).base.set_b_collide_actors(state[0]);
            (*pawn).base.set_b_block_actors(state[1]);
            (*pawn).base.set_b_block_players(state[2]);
        };
        let get = || {
            let (c, b, p) = flags(pawn);
            [c, b, p]
        };
        let signature = a.reflected_script_signature(set_collision).unwrap();
        let signature_collision = signature;
        for (initial, arguments, expected) in cases {
            // Omitted trailing optionals may be encoded as EX_Nothing or by an early terminator.
            let full = arguments.iter().map(|argument| bool_token(*argument)).collect::<Vec<_>>();
            let mut trimmed = full.clone();
            while trimmed.last() == Some(&(generated::EX_Nothing as u8)) {
                trimmed.pop();
            }
            set_state(initial);
            frame_reference(a, reference_node, object, frame_set_collision, &trimmed, ptr::null_mut())
                .unwrap();
            let reference = get();
            assert_eq!(reference, expected, "frame reference {arguments:?} from {initial:?}");
            for encoding in [&full, &trimmed] {
                set_state(initial);
                interpreted(a, object, caller, 262, encoding).unwrap();
                assert_eq!(
                    get(),
                    reference,
                    "interpreted bridge {arguments:?} from {initial:?} ({encoding:?})"
                );
            }
            set_state(initial);
            let mut storage = [0_u128; 2];
            let presence = arguments.map(|argument| argument.is_some());
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
                None,
                &presence,
                &[],
            )
            .unwrap();
            for (index, argument) in arguments.iter().enumerate() {
                if let Some(value) = argument {
                    call.set_boolean(CallValue::Argument(index), 0, *value).unwrap();
                }
            }
            a.execute_script_function(object, set_collision, &mut call).unwrap();
            assert_eq!(get(), reference, "compiled caller {arguments:?} from {initial:?}");
        }

        // ---- Omitted-optional default ordering: arg0 is omitted and arg1's expression clears bCollideActors
        // (EX_LetBool writes no result, so the supplied slot stays zero in both callers; block flags start false so the
        // frame reference's pre-seeded slot equals it). The original steps arg0 first, so its default is the old value.
        {
            let mut expression = vec![bool_token(None), generated::EX_LetBool as u8];
            expression.extend(field(generated::EX_InstanceVariable as u8, collide_property.cast()));
            expression.push(generated::EX_False as u8);
            expression.push(bool_token(Some(false)));
            let initial = [true, false, false];
            set_state(initial);
            frame_reference(a, reference_node, object, frame_set_collision, &expression, ptr::null_mut())
                .unwrap();
            let reference = get();
            assert_eq!(
                reference,
                [true, false, false],
                "frame reference reads the omitted default before the later expression"
            );
            set_state(initial);
            interpreted(a, object, caller, 262, &expression).unwrap();
            assert_eq!(
                get(),
                reference,
                "interpreted bridge resolves the omitted default at its omission point"
            );
            // Compiled caller: resolve at the omission point, then run the mutating expression, then call.
            let presence = [false, true, true];
            let mut storage = [0_u128; 2];
            set_state(initial);
            let mut call = NativeCall::new(
                signature_collision,
                CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
                None,
                &presence,
                &[],
            )
            .unwrap();
            a.resolve_omitted_native_default(object, set_collision, &call, 0).unwrap();
            assert!(call.default_is_resolved(0));
            (*pawn).base.set_b_collide_actors(false);
            call.set_boolean(CallValue::Argument(1), 0, false).unwrap();
            call.set_boolean(CallValue::Argument(2), 0, false).unwrap();
            a.execute_script_function(object, set_collision, &mut call).unwrap();
            assert_eq!(get(), reference, "compiled caller with explicit omission-point resolution");
            // Without it the owner resolves at entry, after the caller's expressions: documented ABI difference.
            let mut storage = [0_u128; 2];
            set_state(initial);
            let mut call = NativeCall::new(
                signature_collision,
                CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
                None,
                &presence,
                &[],
            )
            .unwrap();
            (*pawn).base.set_b_collide_actors(false);
            call.set_boolean(CallValue::Argument(1), 0, false).unwrap();
            call.set_boolean(CallValue::Argument(2), 0, false).unwrap();
            a.execute_script_function(object, set_collision, &mut call).unwrap();
            assert_eq!(
                get(),
                [false, false, false],
                "entry-time resolution reads the receiver after caller expressions"
            );
        }

        // ---- Pawn.FindBestInventoryPath: out float copy-in/copyback, bool, object return.
        let signature = a.reflected_script_signature(inventory).unwrap();
        let weight_argument = field(generated::EX_InstanceVariable as u8, latent_float.cast());
        let weight_address = ptr::addr_of_mut!((*pawn).base.latent_float).cast::<u8>();
        let mut changed = 0;
        for (initial_weight, predict, pause) in
            [(-1000_f32, false, 3_f32), (-1000., true, 5.), (7.5, true, 9.), (f32::MAX, false, 1.)]
        {
            let mut arguments = weight_argument.clone();
            arguments.push(bool_token(Some(predict)));
            let reset = || {
                (*pawn).base.latent_float = initial_weight;
                (*pawn).special_pause = pause;
            };
            let observe = || ((*pawn).base.latent_float.to_bits(), (*pawn).special_pause.to_bits());
            reset();
            let mut value = usize::MAX;
            frame_reference(
                a,
                reference_node,
                object,
                frame_inventory_path,
                &arguments,
                (&raw mut value).cast(),
            )
            .unwrap();
            let reference = (observe(), value);
            if reference.0.0 != initial_weight.to_bits() {
                changed += 1;
            }
            reset();
            interpreted(a, object, caller, 540, &arguments).unwrap();
            assert_eq!(
                observe(),
                reference.0,
                "interpreted bridge Weight/SpecialPause for {initial_weight} {predict}"
            );
            reset();
            let mut storage = [0_u128; 2];
            let presence = [true, true];
            let destination = [OutDestination {
                argument: 0,
                storage: CallStorage { address: weight_address, len: 4 },
                bit_mask: 0,
            }];
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
                None,
                &presence,
                &destination,
            )
            .unwrap();
            call.set_float(CallValue::Argument(0), 0, initial_weight).unwrap();
            call.set_boolean(CallValue::Argument(1), 0, predict).unwrap();
            a.execute_script_function(object, inventory, &mut call).unwrap();
            assert_eq!(
                observe(),
                reference.0,
                "compiled caller Weight/SpecialPause for {initial_weight} {predict}"
            );
            assert_eq!(
                call.object(CallValue::Return, 0).unwrap() as usize,
                reference.1,
                "compiled caller return"
            );
            assert_eq!(
                (*pawn).base.latent_float.to_bits(),
                call.float(CallValue::Argument(0), 0).unwrap().to_bits(),
                "out argument slot and destination agree"
            );
        }
        assert!(changed >= 1, "at least one case must exercise a published out weight");
    }
    fs::write(root.join("report.txt"), "data_profile=data-retail\nset_collision_optional_presence_defaults_three_callers=ok\nfind_best_inventory_path_out_copyback_three_callers=ok\n").unwrap();
    owner.shutdown().unwrap();
}
