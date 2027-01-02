//! Saved synthetic bodies qualify compiled dispatch, not retail behavior ports.
use super::*;
use hp2_abi::engine::generated::{FStateFrame, UField, UProperty, UState};
use hp2_core::script_binding;
use std::{path::Path, sync::OnceLock};

const IDENTITIES: [&str; 3] = [
    "SavedResolutionFixture.Base.ResolutionTarget",
    "SavedResolutionFixture.Derived.ResolutionTarget",
    "SavedResolutionFixture.Active.ResolutionTarget",
];
const RETURN_FIELDS: [ScriptFieldDescriptor; 3] = [
    field(
        "SavedResolutionFixture.Base.ResolutionTarget.ReturnValue",
        "Core.IntProperty",
        0,
        4,
        0x480,
        None,
        0,
    ),
    field(
        "SavedResolutionFixture.Derived.ResolutionTarget.ReturnValue",
        "Core.IntProperty",
        0,
        4,
        0x480,
        None,
        0,
    ),
    field(
        "SavedResolutionFixture.Active.ResolutionTarget.ReturnValue",
        "Core.IntProperty",
        0,
        4,
        0x480,
        None,
        0,
    ),
];
static CATALOG: OnceLock<[ScriptBindingDescriptor; 3]> = OnceLock::new();
thread_local! {
    static ENTERED: RefCell<Vec<(*mut UFunction, bool)>> = const { RefCell::new(Vec::new()) };
    static BODIES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}
fn observe_target(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let entry = match event {
        VmObservation::FunctionEnter { function, .. } => Some((function, false)),
        VmObservation::CompiledCall { function, phase: Phase::FunctionEnter, .. } => Some((function, true)),
        _ => None,
    };
    if let Some(entry) = entry {
        ENTERED.with(|entered| entered.borrow_mut().push(entry));
    }
    Ok(())
}
unsafe fn base_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODIES.with(|bodies| bodies.borrow_mut().push(0));
    call.set_int(CallValue::Return, 0, 11)
}
unsafe fn derived_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODIES.with(|bodies| bodies.borrow_mut().push(1));
    call.set_int(CallValue::Return, 0, 22)
}
unsafe fn state_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODIES.with(|bodies| bodies.borrow_mut().push(2));
    call.set_int(CallValue::Return, 0, 33)
}
fn signature(index: usize) -> ScriptSignature {
    ScriptSignature {
        properties_size: 4,
        properties_align: 4,
        parms_size: 4,
        num_parms: 1,
        return_value_offset: 0,
        function_flags: 2,
        fields: &RETURN_FIELDS[index..index + 1],
    }
}
fn returning(value: i32) -> Vec<u8> {
    let mut bytes = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
    bytes.extend(value.to_le_bytes());
    bytes.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    bytes
}
fn text(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).chain([0]).collect()
}

struct Scripts(Vec<(*mut UFunction, Vec<u8>)>);
impl Drop for Scripts {
    fn drop(&mut self) {
        for (function, _) in &self.0 {
            // SAFETY: the source owner still owns the records; detach borrowed Vecs before freeing them.
            unsafe {
                (*(*function).cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            }
        }
    }
}
fn save_fixture(access: CoreAccess<'_>) {
    let mut scripts = Scripts(Vec::new());
    // SAFETY: trusted fixture metadata and owned script buffers remain live throughout serialization.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedResolutionFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let mut first = ptr::null_mut();
        for (index, name) in ["Base", "Derived", "Active"].into_iter().enumerate() {
            let container = access
                .construct_object(
                    access.native_class("State").unwrap(),
                    package,
                    access.intern_str(name, FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UStruct>();
            if index == 0 {
                first = container;
            }
            let function = access
                .construct_object(
                    access.native_class("Function").unwrap(),
                    container.cast(),
                    access.intern_str("ResolutionTarget", FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UFunction>();
            let property = access
                .construct_object(
                    access.native_class("IntProperty").unwrap(),
                    function.cast(),
                    access.intern_str("ReturnValue", FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).array_dim = 1;
            (*property).element_size = 4;
            (*property).offset = 0;
            (*property).property_flags = 0x480;
            (*function).function_flags = 2;
            (*function).num_parms = 1;
            (*function).parms_size = 4;
            (*function).return_value_offset = 0;
            (*function.cast::<UStruct>()).properties_size = 4;
            (*function.cast::<UStruct>()).properties_align = 4;
            (*function.cast::<UStruct>()).children = property.cast();
            (*container).properties_align = 4;
            (*container).children = function.cast();
            scripts.0.push((function, returning([11, 22, 33][index])));
            let bytes = &mut scripts.0.last_mut().unwrap().1;
            (*function.cast::<UStruct>()).script = TArrayRaw {
                data: bytes.as_mut_ptr().cast(),
                num: bytes.len().try_into().unwrap(),
                max: bytes.len().try_into().unwrap(),
            };
        }
        assert!(
            access
                .save_package(
                    package,
                    first.cast(),
                    4,
                    &access.data_root().join("System/SavedResolutionFixture.u"),
                    None
                )
                .unwrap()
        );
    }
}
fn reload(root: &Path) -> CoreOwner {
    // SAFETY: this owner loads only trusted saved synthetic code and exact copied retail Core metadata.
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
    owner.access().set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    // A nonempty unrelated catalog makes unconverted saved targets take the negative-cache path.
    owner.access().install_compiled_scripts(super::CATALOG).unwrap();
    owner
}
struct ClassLinks {
    base: *mut UStruct,
    derived: *mut UStruct,
    base_children: *mut std::ffi::c_void,
    derived_children: *mut std::ffi::c_void,
}
impl Drop for ClassLinks {
    fn drop(&mut self) {
        // SAFETY: the owner outlives this guard; restore borrowed class lookup chains even on failure.
        unsafe {
            (*self.base).children = self.base_children;
            (*self.derived).children = self.derived_children;
        }
    }
}

#[test]
fn saved_compiled_overrides_match_vm_resolution_and_invalidate_negative_cache() {
    let (source, _, _) = fixture_with_owner("saved-resolution", &[], |options| unsafe {
        CoreOwner::new_for_script_fixtures(options, &[], None)
    });
    let root = source.access().data_root().to_owned();
    save_fixture(source.access());
    source.shutdown().unwrap();
    let owner = reload(&root);
    let access = owner.access();
    // SAFETY: loaded targets, lookup chains, receiver and all parameter/result slots belong
    // to this owner and remain live through each synchronous call. Native class chains are
    // fixture lookup hosts, not claims that these synthetic functions are retail overrides.
    unsafe {
        // Materialize declaring containers first, as normal class/state loading does.
        // Legacy Linker::Create otherwise searches unloaded exports across groups by
        // class/name and may select a different same-named function.
        for identity in IDENTITIES {
            let (container, _) = identity.rsplit_once('.').unwrap();
            let state = access
                .static_load_object(
                    access.native_class("State").unwrap(),
                    ptr::null_mut(),
                    &text(container),
                    1,
                )
                .unwrap();
            assert!(!state.is_null());
        }
        let functions = IDENTITIES.map(|identity| {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(identity),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        });
        let package_sha = hash(&fs::read(root.join("System/SavedResolutionFixture.u")).unwrap());
        for (index, function) in functions.into_iter().enumerate() {
            assert!(!function.is_null());
            assert_eq!(
                script_binding::function_profile(access, function).unwrap(),
                (IDENTITIES[index].to_owned(), package_sha)
            );
        }
        let base = access.native_class("Object").unwrap();
        let derived = access.native_class("Core.TextBuffer").unwrap();
        let receiver =
            access.construct_object(derived, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        let state = (*functions[2].cast::<UObject>()).outer.cast::<UState>();
        let links = ClassLinks {
            base: base.cast(),
            derived: derived.cast(),
            base_children: (*base.cast::<UStruct>()).children,
            derived_children: (*derived.cast::<UStruct>()).children,
        };
        (*functions[0].cast::<UField>()).next = links.base_children;
        (*base.cast::<UStruct>()).children = functions[0].cast();
        (*functions[1].cast::<UField>()).next = links.derived_children;
        (*derived.cast::<UStruct>()).children = functions[1].cast();
        (*state).probe_mask = u64::MAX;
        (*state).ignore_mask = u64::MAX;
        access.initialize_execution(receiver).unwrap();
        let frame = (*receiver).state_frame.cast::<FStateFrame>();
        assert!(!frame.is_null());
        let name = access.intern_str("ResolutionTarget", FindName::Find).unwrap();
        access.set_vm_observer(Some(observe_target));
        for compiled in [false, true] {
            if compiled {
                let bodies: [hp2_core::script_binding::CompiledBody; 3] =
                    [base_body, derived_body, state_body];
                let catalog = std::array::from_fn(|index| ScriptBindingDescriptor {
                    identity: IDENTITIES[index],
                    package_sha256: package_sha,
                    body_sha256: hash(&returning([11, 22, 33][index])),
                    signature: signature(index),
                    receiver_fields: &[],
                    body: bodies[index],
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                });
                access.install_compiled_scripts(CATALOG.get_or_init(|| catalog)).unwrap();
            }
            for (opcode, active_state, index) in [
                (generated::EX_VirtualFunction as u8, false, 1),
                (generated::EX_VirtualFunction as u8, true, 2),
                (generated::EX_GlobalFunction as u8, true, 1),
                (generated::EX_FinalFunction as u8, true, 0),
            ] {
                (*frame).state_node = if active_state { state.cast() } else { derived.cast() };
                let selected = if opcode == generated::EX_FinalFunction as u8 {
                    functions[0]
                } else {
                    access
                        .find_object_function_by_name(
                            receiver,
                            name,
                            opcode == generated::EX_GlobalFunction as u8,
                        )
                        .unwrap()
                };
                assert_eq!(selected, functions[index], "wrong lowered dispatch identity for {opcode:#x}");
                for origin in 0..3 {
                    ENTERED.with(|entered| entered.borrow_mut().clear());
                    BODIES.with(|bodies| bodies.borrow_mut().clear());
                    let mut parameters = -1_i32;
                    let mut result = -1_i32;
                    match origin {
                        0 => {
                            let sig = signature(index);
                            let mut call = NativeCall::new(
                                &sig,
                                CallStorage { address: (&raw mut parameters).cast(), len: 4 },
                                Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
                                &[],
                                &[],
                            )
                            .unwrap();
                            access.execute_script_function(receiver, selected, &mut call).unwrap();
                        }
                        1 => {
                            let mut bytes = vec![opcode];
                            bytes.extend(
                                (if opcode == generated::EX_FinalFunction as u8 {
                                    (*functions[0].cast::<UObject>()).index
                                } else {
                                    name
                                })
                                .to_le_bytes(),
                            );
                            bytes.extend([
                                generated::EX_EndFunctionParms as u8,
                                hp2_core::expression_archive::token::RETURN,
                                generated::EX_Nothing as u8,
                            ]);
                            let mut caller = generated::FFrame {
                                node: derived.cast(),
                                object: receiver.cast(),
                                code: bytes.as_mut_ptr(),
                                locals: ptr::null_mut(),
                                parent: ptr::null_mut(),
                            };
                            access
                                .execute_script_frame_step(&raw mut caller, (&raw mut result).cast())
                                .unwrap();
                        }
                        _ => access
                            .execute_event(
                                receiver,
                                selected,
                                (&raw mut parameters).cast(),
                                (&raw mut result).cast(),
                            )
                            .unwrap(),
                    }
                    assert_eq!(
                        result,
                        [11, 22, 33][index],
                        "wrong body result: compiled={compiled} opcode={opcode:#x} origin={origin}"
                    );
                    assert_eq!(
                        ENTERED.with(|entered| entered.borrow().clone()),
                        [(functions[index], compiled)],
                        "wrong backend or function identity after catalog installation"
                    );
                    assert_eq!(
                        BODIES.with(|bodies| bodies.borrow().clone()),
                        if compiled { vec![index] } else { Vec::new() },
                        "dispatch must execute exactly the selected compiled body, never a sibling or VM fallback"
                    );
                }
            }
        }
        access.set_vm_observer(None);
        drop(links);
    }
    owner.shutdown().unwrap();
}
