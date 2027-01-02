//! Retail Engine indexed-native return extents in skipped context expressions.
#[path = "support/fixture_assets.rs"]
mod fixture_assets;

use hp2_abi::engine::generated::{
    self, AActor, ALevelInfo, TArrayRaw, UClassProperty, UFunction, ULevel, UObject, UObjectProperty,
    UProperty, UStruct, UStructProperty,
};
use hp2_core::ScriptPreCallDecision;
use hp2_core::array_storage::{self, Hp2ArraySlots};
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeError, RuntimeResult};
use hp2_core::expression_archive::token;
use hp2_core::name_owner::FindName;
use hp2_core::sha256::{self, Sha256Context};
use hp2_engine::EngineOwner;
use std::{cell::Cell, fs, mem::MaybeUninit, path::Path, ptr};

thread_local! { static ARGUMENT_CALLS: Cell<usize> = const { Cell::new(0) }; }

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

unsafe fn reject_argument(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    ARGUMENT_CALLS.set(ARGUMENT_CALLS.get() + 1);
    Err(RuntimeError::new("native context argument was evaluated"))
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

#[repr(align(16))]
struct ResultBytes([u8; 64]);

unsafe fn run(
    access: CoreAccess<'_>,
    actor: *mut UObject,
    caller: *mut UFunction,
    context: u8,
    receiver: &[u8],
    body: &[u8],
    wire_width: u8,
    width: usize,
    label: &str,
) {
    let mut code = vec![token::RETURN, context];
    code.extend(receiver);
    code.extend(u16::try_from(body.len()).unwrap().to_le_bytes());
    code.push(wire_width);
    code.extend(body);
    code.extend([token::RETURN, generated::EX_Nothing as u8]);
    let _script = unsafe { Script::new(caller, code) };
    let mut result = ResultBytes([0xa5; 64]);
    ARGUMENT_CALLS.set(0);
    unsafe {
        access.execute_event(actor, caller, ptr::null_mut(), result.0.as_mut_ptr().add(16).cast()).unwrap();
    }
    assert!(result.0[..16].iter().all(|&b| b == 0xa5), "{label}: leading canary");
    assert!(
        result.0[16..16 + width].iter().all(|&b| b == 0),
        "{label}: native result not fully cleared: {:?}",
        &result.0[16..16 + width]
    );
    assert!(result.0[16 + width..].iter().all(|&b| b == 0xa5), "{label}: trailing canary");
    assert_eq!(ARGUMENT_CALLS.get(), 0, "{label}: skipped argument executed");
}

#[test]
#[ignore = "requires frozen retail data and HP2_ARTIFACT_DIR"]
fn retail_external_native_context_result_widths() {
    let data =
        std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("explicit retail data root"));
    let root =
        std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"))
            .join(format!("native-context-result-widths-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    copy_tree(&data.join("System"), &root.join("System"));
    // These are the selected entries in the frozen 20261114T105729Z manifest,
    // not trust in an overlay label or a mutable manifest at the input root.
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
    // SAFETY: all records belong to this live owner. Scripts are detached by
    // guards before teardown, and result buffers are bytes, never dropped as values.
    unsafe {
        a.load_package(&root.join("System/Engine.u"), 1).unwrap();
        let actor_class = a
            .static_load_class(
                a.native_class("Engine.Actor").unwrap(),
                ptr::null_mut(),
                &"Engine.Actor".chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                2,
            )
            .unwrap();
        assert!(!actor_class.is_null(), "retail Engine.Actor must load");
        // Actor is abstract; this real concrete subclass inherits its natives.
        let actor = a
            .construct_object(
                a.native_class("Engine.LevelInfo").unwrap(),
                a.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap();
        let level = a
            .construct_object(
                a.native_class("Engine.LevelInfo").unwrap(),
                a.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap();
        let world = a
            .construct_object(
                a.native_class("Engine.Level").unwrap(),
                a.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap();
        (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
        let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
        array_storage::add(
            Hp2ArraySlots {
                data: &raw mut (*actors).data,
                num: &raw mut (*actors).num,
                max: &raw mut (*actors).max,
            },
            2,
            std::mem::size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        let level_property = a
            .find_field(
                actor_class.cast(),
                a.intern_str("Level", FindName::Find).unwrap(),
                a.native_class("ObjectProperty").unwrap(),
            )
            .cast::<UProperty>();
        assert!(!level_property.is_null(), "real Actor.Level property");
        for (index, object) in [level, actor].into_iter().enumerate() {
            (*actors).data.cast::<*mut AActor>().add(index).write(object.cast());
            (*object.cast::<AActor>()).x_level = world.cast();
            object.cast::<u8>().add((*level_property).offset as usize).cast::<*mut UObject>().write(level);
        }
        // The frozen-profile owner admits only functions exported by the loaded retail package. Use two real
        // retail Engine.Actor script functions that have no compiled binding and no parameters as the caller
        // and argument carriers; their bodies are replaced by the Script guards and their local layout is
        // widened to the fixture's 16-byte scratch (the record is this test's private copy of Engine.u).
        let bound = hp2_engine::compiled_script::generated_registry::SCRIPT_BINDINGS
            .iter()
            .filter_map(|binding| {
                binding.identity.strip_prefix("Engine.Actor.").filter(|name| !name.contains('.'))
            })
            .filter_map(|name| a.intern_str(name, FindName::Find).ok())
            .collect::<Vec<_>>();
        let mut carriers = Vec::new();
        let mut child =
            (*actor_class.cast::<UStruct>()).children.cast::<hp2_abi::engine::generated::UField>();
        while !child.is_null() && carriers.len() < 2 {
            if child.cast::<UObject>().read().class == a.native_class("Function").unwrap().cast() {
                let function = child.cast::<UFunction>();
                let name = i32::from_ne_bytes((*child.cast::<UObject>()).name);
                if (*function).function_flags & 0x400 == 0
                    && (*function).parms_size == 0
                    && (*function).return_value_offset == u16::MAX
                    && !bound.contains(&name)
                {
                    carriers.push(function);
                }
            }
            child = (*child).next.cast();
        }
        assert_eq!(carriers.len(), 2, "two real unbound parameterless Engine.Actor functions");
        let (caller, argument) = (carriers[0], carriers[1]);
        for function in [caller, argument] {
            (*function.cast::<UStruct>()).properties_size = 16;
            (*function.cast::<UStruct>()).properties_align = 8;
        }
        let class_receiver = a
            .construct_object(
                a.native_class("ClassProperty").unwrap(),
                caller.cast(),
                a.intern_str("NullClass", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*class_receiver).array_dim = 1;
        (*class_receiver).element_size = std::mem::size_of::<*mut UObject>() as i32;
        (*class_receiver).offset = 0;
        (*class_receiver.cast::<UObjectProperty>()).property_class = a.native_class("Class").unwrap().cast();
        (*class_receiver.cast::<UClassProperty>()).meta_class = actor_class.cast();
        let _argument_script = Script::new(argument, vec![token::RETURN, generated::EX_Nothing as u8]);
        let _observer =
            a.install_script_pre_observer("native-context-argument", &[argument], reject_argument).unwrap();
        let mut arg = field(generated::EX_FinalFunction as u8, argument.cast());
        arg.push(generated::EX_EndFunctionParms as u8);
        let find_function = |name: &str| {
            let f = a
                .find_field(
                    actor_class.cast(),
                    a.intern_str(name, FindName::Find).unwrap(),
                    a.native_class("Function").unwrap(),
                )
                .cast::<UFunction>();
            assert!(!f.is_null(), "missing real Engine.Actor.{name}");
            f
        };
        let cases = [
            ("Spawn", 278u16, "ObjectProperty", 4u8, 8usize),
            ("SetLocation", 267, "BoolProperty", 4, 4),
            ("GetRenderExtent", 274, "StructProperty", 12, 12),
        ];
        assert_eq!(std::mem::size_of::<*mut UObject>(), 8, "this witness requires the 64-bit retail ABI");
        for (name, index, kind, wire, width) in cases {
            let function = find_function(name);
            assert_eq!((*function).i_native, index, "Engine.Actor.{name} native index");
            assert_ne!((*function).function_flags & 0x400, 0, "Engine.Actor.{name} must be native");
            let binding = hp2_engine::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS
                .iter()
                .flat_map(|catalog| catalog.iter())
                .find(|spec| {
                    spec.class_name == "Engine.Actor"
                        && spec.function_name == name
                        && spec.native_index == Some(index)
                })
                .expect("real Engine native registration");
            assert!(
                a.effective_frame_free_native_is(index, binding),
                "Engine.Actor.{name} effective native registration"
            );
            let mut result = (*function.cast::<UStruct>()).property_link.cast::<UProperty>();
            while !result.is_null() && (*result).property_flags & 0x400 == 0 {
                result = (*result).property_link_next.cast();
            }
            assert!(!result.is_null(), "Engine.Actor.{name} missing return property");
            assert_eq!(
                (*result.cast::<UObject>()).class,
                a.native_class(kind).unwrap().cast(),
                "Engine.Actor.{name} return kind"
            );
            assert_eq!((*result).element_size as usize, width, "Engine.Actor.{name} native result extent");
            if name == "GetRenderExtent" {
                let structure = (*result.cast::<UStructProperty>()).r#struct.cast::<UObject>();
                assert!(!structure.is_null(), "GetRenderExtent return struct");
                assert_eq!(
                    i32::from_ne_bytes((*structure).name),
                    a.intern_str("Vector", FindName::Find).unwrap(),
                    "GetRenderExtent must return Vector"
                );
            }
            let mut args = Vec::new();
            if name != "GetRenderExtent" {
                args.extend(&arg);
            }
            if name == "Spawn" {
                args.extend([generated::EX_Nothing as u8; 4]);
            }
            let body = native_call(index, &args);
            assert_eq!(body[0], token::EXTENDED_NATIVE + 1);
            assert_eq!(body[1], index as u8);
            for (context, receiver) in [
                (generated::EX_Context as u8, vec![generated::EX_NoObject as u8]),
                (
                    generated::EX_ClassContext as u8,
                    field(generated::EX_LocalVariable as u8, class_receiver.cast()),
                ),
            ] {
                run(a, actor, caller, context, &receiver, &body, wire, width, name);
            }
            if name != "GetRenderExtent" {
                // The same registered native with a live receiver must enter its
                // first argument and hit the deliberate error before world effects.
                let mut live = vec![token::RETURN];
                live.extend(&body);
                live.extend([token::RETURN, generated::EX_Nothing as u8]);
                let _script = Script::new(caller, live);
                let mut result = ResultBytes([0xa5; 64]);
                ARGUMENT_CALLS.set(0);
                assert!(
                    a.execute_event(actor, caller, ptr::null_mut(), result.0.as_mut_ptr().add(16).cast())
                        .is_err(),
                    "{name}: live native must evaluate its argument"
                );
                assert_eq!(ARGUMENT_CALLS.get(), 1, "{name}: live native argument observer");
            }
        }
    }
    owner.shutdown().unwrap();
}
