//! Synthetic saved-package GC witnesses; no retail body is accepted by this fixture.

#[path = "native_script_gc_contracts/arrays.rs"]
mod arrays;
#[path = "native_script_gc_contracts/parameters.rs"]
mod parameters;
use hp2_abi::engine::generated::{
    self, TArrayRaw, UField, UFunction, UObject, UObjectProperty, UProperty, UStruct,
};
use hp2_core::ScriptPreCallDecision;
use hp2_core::core_access::{
    CompiledCallPhase, CoreAccess, CoreOptions, CoreOwner, CoreProcessMode, RuntimeResult, VmObservation,
};
use hp2_core::name_owner::FindName;
use hp2_core::script_binding::{self, ScriptBindingDescriptor, ScriptFieldDescriptor, ScriptSignature};
use hp2_core::script_call::{CallStorage, CallValue, NativeCall};
use hp2_core::sha256::{self, Sha256Context};
use std::{
    cell::Cell,
    fs,
    mem::{MaybeUninit, size_of},
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

const CORE_SHA: [u8; 32] = [
    0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d, 0x86,
    0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
];
static LOCAL_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static RETURN_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static CHECK_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
thread_local! {
    static CHECKPOINT: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static RETURN_FUNCTION: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static CHECK_SIGNATURE: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static TARGET: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static TARGET_INDEX: Cell<i32> = const { Cell::new(-1) };
    static SENTINEL_INDEX: Cell<i32> = const { Cell::new(-1) };
    static COLLECTIONS: Cell<usize> = const { Cell::new(0) };
    static BODY_COUNT: Cell<usize> = const { Cell::new(0) };
    static CHECK_ENTRIES: Cell<usize> = const { Cell::new(0) };
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut context = MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0; 32];
    // SAFETY: init initializes the context and the fixture size fits u32.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest
}
fn text(s: &str) -> Vec<u32> {
    s.chars().map(u32::from).chain([0]).collect()
}
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn owner(root: &Path) -> CoreOwner {
    // SAFETY: callers create these synthetic packages only in private artifact roots.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.to_owned(),
                system_ini: root.join("System/System.ini"),
                user_ini: root.join("System/User.ini"),
                command_line: Vec::new(),
                output,
                log_file: None,
            },
            &[],
            None,
        )
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    // SAFETY: load authentic Core metadata before creating or loading the fixture.
    unsafe {
        access
            .static_load_class(
                access.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                1,
            )
            .unwrap();
    }
    owner
}
struct Scripts(Vec<(*mut UFunction, Vec<u8>)>);
impl Drop for Scripts {
    fn drop(&mut self) {
        for (function, _) in &self.0 {
            // SAFETY: the source owner and functions outlive this guard.
            unsafe {
                (*(*function).cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            }
        }
    }
}
unsafe fn function(access: CoreAccess<'_>, suite: *mut UStruct, name: &str) -> *mut UFunction {
    let f = unsafe {
        access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UFunction>();
    unsafe {
        (*f).function_flags = 2;
        (*f).return_value_offset = u16::MAX;
        (*f.cast::<UStruct>()).properties_align = 4;
    }
    f
}
unsafe fn property(
    access: CoreAccess<'_>,
    outer: *mut UObject,
    name: &str,
    offset: usize,
    flags: u32,
) -> *mut UProperty {
    let p = unsafe {
        access
            .construct_object(
                access.native_class("ObjectProperty").unwrap(),
                outer,
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UProperty>();
    unsafe {
        (*p).array_dim = 1;
        (*p).element_size = size_of::<*mut UObject>() as i32;
        (*p).offset = offset as i32;
        (*p).property_flags = flags;
        (*p.cast::<UObjectProperty>()).property_class = access.native_class("Object").unwrap().cast();
    }
    p
}
fn operand(code: &mut Vec<u8>, opcode: u8, object: *mut UObject) {
    code.push(opcode);
    // SAFETY: the indexed source record remains alive until serialization.
    code.extend(unsafe { (*object).index }.to_le_bytes());
}
fn save_fixture(root: &Path) -> [[u8; 32]; 2] {
    let owner = owner(root);
    let access = owner.access();
    let package = unsafe {
        access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedGcFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    };
    let suite = unsafe {
        access
            .construct_object(
                access.native_class("State").unwrap(),
                package,
                access.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UStruct>();
    let check = unsafe { function(access, suite, "Checkpoint") };
    let local = unsafe { function(access, suite, "Local") };
    let ret = unsafe { function(access, suite, "ReturnNew") };
    let w = size_of::<*mut UObject>();
    let arg = unsafe { property(access, local.cast(), "Input", 0, 0x80) };
    let result = unsafe { property(access, local.cast(), "ReturnValue", w, 0x480) };
    let temporary = unsafe { property(access, local.cast(), "Temporary", 2 * w, 0) };
    let ret_result = unsafe { property(access, ret.cast(), "ReturnValue", 0, 0x480) };
    unsafe {
        (*suite).properties_align = 4;
        (*suite).children = ret.cast();
        (*ret.cast::<UField>()).next = local.cast();
        (*local.cast::<UField>()).next = check.cast();
        (*local.cast::<UStruct>()).children = arg.cast();
        (*arg.cast::<UField>()).next = result.cast();
        (*result.cast::<UField>()).next = temporary.cast();
        (*local.cast::<UStruct>()).properties_size = (3 * w) as i32;
        (*local).num_parms = 2;
        (*local).parms_size = (2 * w) as u16;
        (*local).return_value_offset = w as u16;
        (*ret.cast::<UStruct>()).children = ret_result.cast();
        (*ret.cast::<UStruct>()).properties_size = w as i32;
        (*ret).num_parms = 1;
        (*ret).parms_size = w as u16;
        (*ret).return_value_offset = 0;
    }
    let mut local_code = vec![generated::EX_Let as u8];
    operand(&mut local_code, generated::EX_LocalVariable as u8, temporary.cast());
    operand(&mut local_code, generated::EX_LocalVariable as u8, arg.cast());
    local_code.push(generated::EX_Let as u8);
    operand(&mut local_code, generated::EX_LocalVariable as u8, arg.cast());
    local_code.push(generated::EX_NoObject as u8);
    operand(&mut local_code, generated::EX_FinalFunction as u8, check.cast());
    local_code.push(generated::EX_EndFunctionParms as u8);
    local_code.push(hp2_core::expression_archive::token::RETURN);
    operand(&mut local_code, generated::EX_LocalVariable as u8, temporary.cast());
    local_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let mut return_code = vec![
        hp2_core::expression_archive::token::RETURN,
        generated::EX_New as u8,
        generated::EX_NoObject as u8,
        generated::EX_NameConst as u8,
    ];
    return_code.extend(0_i32.to_le_bytes());
    return_code.push(generated::EX_IntZero as u8);
    operand(&mut return_code, generated::EX_ObjectConst as u8, access.native_class("Object").unwrap().cast());
    return_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let hashes = [hash(&local_code), hash(&return_code)];
    let mut scripts = Scripts(vec![
        (check, vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
        (local, local_code),
        (ret, return_code),
    ]);
    for (f, code) in &mut scripts.0 {
        unsafe {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
    }
    assert!(
        unsafe { access.save_package(package, suite.cast(), 4, &root.join("System/SavedGcFixture.u"), None) }
            .unwrap()
    );
    drop(scripts);
    owner.shutdown().unwrap();
    hashes
}
fn load(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    let f = unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("SavedGcFixture.Suite.{name}")),
                1,
            )
            .unwrap()
    }
    .cast::<UFunction>();
    assert!(!f.is_null(), "missing {name}");
    f
}
fn signature(
    access: CoreAccess<'_>,
    f: *mut UFunction,
    name: &'static str,
    fields: &'static OnceLock<Vec<ScriptFieldDescriptor>>,
) -> ScriptSignature {
    // SAFETY: the loaded function remains owned and stable throughout inspection.
    let identity = unsafe { script_binding::function_identity(access, f).unwrap() };
    assert_eq!(identity, format!("SavedGcFixture.Suite.{name}"));
    let mut found = Vec::new();
    let mut p = unsafe { (*f.cast::<UStruct>()).children }.cast::<UProperty>();
    while !p.is_null() {
        let field_name: String = access
            .name_text(i32::from_ne_bytes(unsafe { (*p.cast::<UObject>()).name }))
            .unwrap()
            .into_iter()
            .map(|c| char::from_u32(c).unwrap())
            .collect();
        let full = format!("{identity}.{field_name}");
        let stable = match full.as_str() {
            "SavedGcFixture.Suite.Local.Input" => "SavedGcFixture.Suite.Local.Input",
            "SavedGcFixture.Suite.Local.ReturnValue" => "SavedGcFixture.Suite.Local.ReturnValue",
            "SavedGcFixture.Suite.Local.Temporary" => "SavedGcFixture.Suite.Local.Temporary",
            "SavedGcFixture.Suite.ReturnNew.ReturnValue" => "SavedGcFixture.Suite.ReturnNew.ReturnValue",
            _ => panic!("unexpected field {full}"),
        };
        found.push(unsafe {
            ScriptFieldDescriptor {
                identity: stable,
                kind: "Core.ObjectProperty",
                offset: (*p).offset as usize,
                element_size: (*p).element_size as usize,
                array_dim: (*p).array_dim as usize,
                property_flags: (*p).property_flags.into(),
                bit_mask: 0,
                type_identity: Some("Core.Object"),
                inner: None,
                fixed_count: None,
            }
        });
        p = unsafe { (*p.cast::<UField>()).next }.cast();
    }
    if let Some(stored) = fields.get() {
        assert_eq!(*stored, found);
    }
    let stored = fields.get_or_init(|| found);
    unsafe {
        ScriptSignature {
            properties_size: (*f.cast::<UStruct>()).properties_size as usize,
            properties_align: (*f.cast::<UStruct>()).properties_align as usize,
            parms_size: (*f).parms_size,
            num_parms: (*f).num_parms,
            return_value_offset: (*f).return_value_offset,
            function_flags: (*f).function_flags,
            fields: stored,
        }
    }
}
unsafe fn local_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODY_COUNT.set(BODY_COUNT.get() + 1);
    let local_index =
        call.signature().fields.iter().position(|f| f.identity.ends_with(".Temporary")).unwrap();
    let value = call.object(CallValue::Argument(0), 0)?;
    unsafe {
        call.set_object(CallValue::Local(local_index), 0, value)?;
        call.set_object(CallValue::Argument(0), 0, ptr::null_mut())?;
    }
    let sig = CHECK_SIGNATURE.get().unwrap();
    let mut nested =
        unsafe { NativeCall::new(&sig, CallStorage { address: ptr::null_mut(), len: 0 }, None, &[], &[]) }?;
    unsafe {
        access.execute_script_function(object, CHECKPOINT.get(), &mut nested)?;
    }
    let value = call.object(CallValue::Local(local_index), 0)?;
    unsafe { call.set_object(CallValue::Return, 0, value) }
}
unsafe fn return_body(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODY_COUNT.set(BODY_COUNT.get() + 1);
    // Like the VM's EX_New, the only lasting reference is the direct result.
    let object = unsafe {
        access.construct_object(
            access.native_class("Object").unwrap(),
            access.transient_package(),
            0,
            0,
            ptr::null_mut(),
        )?
    };
    unsafe { call.set_object(CallValue::Return, 0, object) }
}
fn collect(access: CoreAccess<'_>) -> RuntimeResult<()> {
    access.collect_garbage(0, 0, &|_| Ok(()))?;
    COLLECTIONS.set(COLLECTIONS.get() + 1);
    assert_eq!(access.object_at(TARGET_INDEX.get()), TARGET.get(), "the only script-held object survived");
    assert!(access.object_at(SENTINEL_INDEX.get()).is_null(), "unrooted sentinel was collected");
    Ok(())
}
unsafe fn checkpoint_pre(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    collect(access)?;
    Ok(ScriptPreCallDecision::Continue)
}
fn observe(access: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let result = match event {
        VmObservation::FunctionEnter { function, .. } if function == CHECKPOINT.get() => {
            CHECK_ENTRIES.set(CHECK_ENTRIES.get() + 1);
            return Ok(());
        }
        VmObservation::FunctionExit { function, result, .. } if function == RETURN_FUNCTION.get() => result,
        VmObservation::CompiledCall { function, result, phase: CompiledCallPhase::FunctionExit, .. }
            if function == RETURN_FUNCTION.get() =>
        {
            result
        }
        _ => return Ok(()),
    };
    assert!(!result.is_null(), "the separate return destination is visible at exit");
    let object = unsafe { result.cast::<*mut UObject>().read_unaligned() };
    assert!(access.contains_object(object), "EX_New returned a canonical object");
    assert_eq!(
        unsafe { (*object).class.cast::<generated::UClass>() },
        access.native_class("Object").unwrap()
    );
    TARGET.set(object);
    TARGET_INDEX.set(unsafe { (*object).index });
    collect(access)
}
#[test]
fn saved_mixed_call_locals_and_separate_returns_survive_reentrant_collection() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("saved-gc-contract-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save_fixture(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedGcFixture.u")).unwrap());
    for compiled in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let local = load(access, "Local");
        let ret = load(access, "ReturnNew");
        let check = load(access, "Checkpoint");
        let ls = signature(access, local, "Local", &LOCAL_FIELDS);
        let rs = signature(access, ret, "ReturnNew", &RETURN_FIELDS);
        let cs = signature(access, check, "Checkpoint", &CHECK_FIELDS);
        for f in [local, ret] {
            assert_eq!(unsafe { script_binding::function_profile(access, f).unwrap().1 }, package_sha);
        }
        CHECKPOINT.set(check);
        CHECK_SIGNATURE.set(Some(cs));
        RETURN_FUNCTION.set(ret);
        if compiled {
            assert_eq!((ls.properties_size, ls.properties_align), (3 * size_of::<*mut UObject>(), 4));
            assert_eq!((rs.properties_size, rs.properties_align), (size_of::<*mut UObject>(), 4));
            let descriptors = [
                ScriptBindingDescriptor {
                    identity: "SavedGcFixture.Suite.Local",
                    package_sha256: package_sha,
                    body_sha256: hashes[0],
                    signature: ls,
                    receiver_fields: &[],
                    body: local_body,
                    entry: hp2_core::script_runtime::local_entry::<24, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "SavedGcFixture.Suite.ReturnNew",
                    package_sha256: package_sha,
                    body_sha256: hashes[1],
                    signature: rs,
                    receiver_fields: &[],
                    body: return_body,
                    entry: hp2_core::script_runtime::local_entry::<8, 4>,
                },
            ];
            access.install_compiled_scripts(CATALOG.get_or_init(|| descriptors)).unwrap();
        }
        for f in [local, ret, check] {
            unsafe {
                access.add_root(f.cast());
            }
        }
        let receiver = unsafe {
            access
                .construct_object(
                    access.native_class("Object").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        unsafe {
            access.add_root(receiver);
        }
        let guard =
            unsafe { access.install_script_pre_observer("gc-checkpoint", &[check], checkpoint_pre).unwrap() };
        access.set_vm_observer(Some(observe));
        BODY_COUNT.set(0);
        CHECK_ENTRIES.set(0);
        for is_return in [false, true] {
            let target = if is_return {
                ptr::null_mut()
            } else {
                unsafe {
                    access
                        .construct_object(
                            access.native_class("Object").unwrap(),
                            access.transient_package(),
                            0,
                            0,
                            ptr::null_mut(),
                        )
                        .unwrap()
                }
            };
            let sentinel = unsafe {
                access
                    .construct_object(
                        access.native_class("Object").unwrap(),
                        access.transient_package(),
                        0,
                        0,
                        ptr::null_mut(),
                    )
                    .unwrap()
            };
            TARGET.set(target);
            TARGET_INDEX.set(if target.is_null() { -1 } else { unsafe { (*target).index } });
            SENTINEL_INDEX.set(unsafe { (*sentinel).index });
            COLLECTIONS.set(0);
            let mut result: *mut UObject = ptr::null_mut();
            if is_return {
                let mut params: *mut UObject = ptr::null_mut();
                unsafe {
                    access
                        .execute_event(receiver, ret, (&raw mut params).cast(), (&raw mut result).cast())
                        .unwrap();
                }
            } else {
                let mut params = [target, ptr::null_mut()];
                let mut call = unsafe {
                    NativeCall::new(
                        &ls,
                        CallStorage {
                            address: params.as_mut_ptr().cast(),
                            len: 2 * size_of::<*mut UObject>(),
                        },
                        Some(CallStorage {
                            address: (&raw mut result).cast(),
                            len: size_of::<*mut UObject>(),
                        }),
                        &[true],
                        &[],
                    )
                }
                .unwrap();
                unsafe {
                    access.execute_script_function(receiver, local, &mut call).unwrap();
                }
            }
            assert_eq!(COLLECTIONS.get(), 1);
            assert_eq!(result, TARGET.get(), "returned identity survived collection");
            result = ptr::null_mut();
            let _ = result;
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            assert!(access.object_at(TARGET_INDEX.get()).is_null(), "object becomes collectible after call");
        }
        assert_eq!(BODY_COUNT.get(), if compiled { 2 } else { 0 }, "both compiled bodies must execute");
        assert_eq!(CHECK_ENTRIES.get(), 1, "checkpoint ran through the real VM in both paths");
        access.set_vm_observer(None);
        drop(guard);
        access.remove_root(receiver);
        for f in [local, ret, check] {
            access.remove_root(f.cast());
        }
        CHECKPOINT.set(ptr::null_mut());
        RETURN_FUNCTION.set(ptr::null_mut());
        CHECK_SIGNATURE.set(None);
        owner.shutdown().unwrap();
    }
}
