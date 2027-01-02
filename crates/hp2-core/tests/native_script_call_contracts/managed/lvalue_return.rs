//! Saved VM Let destinations observed during mixed compiled return forwarding.
use super::*;
use hp2_core::script_aot::Frame;

#[repr(C)]
struct Receiver {
    raw: UObject,
    value: TArrayRaw,
}
const OPS: hp2_core::object_owner::ClassOps =
    hp2_core::core_class_specs::NativeRecordKind::Object.operations();
static CLASSES: &[hp2_core::core_class_specs::NativeClassSpec] =
    &[hp2_core::core_class_specs::NativeClassSpec {
        short_name: "ManagedLvalueReceiver",
        package: "Core",
        super_name: Some("Object"),
        within: "Object",
        flags: 0,
        object_flags: 4 | 0x0008_0000 | 0x0000_4000 | 0x0400_0000,
        config: "System",
        guid: [0; 4],
        kind: hp2_core::core_class_specs::NativeRecordKind::Object,
        layout: Some(std::alloc::Layout::new::<Receiver>()),
        operations: Some(OPS),
        properties: &[hp2_core::core_class_specs::StartupProperty {
            name: "Value",
            kind: hp2_core::core_class_specs::StartupPropertyKind::String,
            category: "Fixture",
            property_flags: 0x400001,
            object_flags: 4,
            inner_name: None,
            offset: std::mem::offset_of!(Receiver, value),
            array_dim: 1,
        }],
        defaults: &[],
    }];
static RETURN_FIELDS: [OnceLock<[ScriptFieldDescriptor; 1]>; 2] = [const { OnceLock::new() }; 2];
static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
thread_local! {
    static DESTINATION: Cell<*mut TArrayRaw> = const { Cell::new(ptr::null_mut()) };
    static CALLER: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static WHICH: Cell<usize> = const { Cell::new(0) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static SEEN: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static BODY_FAIL: Cell<bool> = const { Cell::new(false) };
    static SENTINEL: Cell<i32> = const { Cell::new(-1) };
}
fn fixture_owner(root: &Path) -> CoreOwner {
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
            CLASSES,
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
pub(super) unsafe fn result_function(
    access: CoreAccess<'_>,
    suite: *mut UStruct,
    name: &str,
) -> *mut UFunction {
    unsafe {
        let f = access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let p = access
            .construct_object(
                access.native_class("StrProperty").unwrap(),
                f.cast(),
                access.intern_str("ReturnValue", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*p).array_dim = 1;
        (*p).element_size = 16;
        (*p).offset = 0;
        (*p).property_flags = 0x400480;
        (*f).function_flags = 2;
        (*f).num_parms = 1;
        (*f).parms_size = 16;
        (*f).return_value_offset = 0;
        (*f.cast::<UStruct>()).children = p.cast();
        (*f.cast::<UStruct>()).constructor_link = p.cast();
        (*f.cast::<UStruct>()).properties_size = 16;
        (*f.cast::<UStruct>()).properties_align = 4;
        f
    }
}
fn save(root: &Path) -> [[u8; 32]; 2] {
    let owner = fixture_owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("ManagedLvalueFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let suite = access
            .construct_object(
                access.native_class("State").unwrap(),
                package,
                access.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let callers =
            ["Receiver", "Out", "Local"].map(|name| string_function(access, suite, name, false, false));
        let temporary = string_function(access, suite, "Temporary", false, false);
        let sink = string_function(access, suite, "Sink", false, false);
        let sink_input = (*sink.cast::<UStruct>()).children.cast::<UProperty>();
        (*sink_input).property_flags = 0x400080;
        let wrapper = result_function(access, suite, "Wrapper");
        let leaf = result_function(access, suite, "Leaf");
        (*suite).properties_align = 4;
        (*suite).children = callers[0].cast();
        for pair in callers.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*callers[2].cast::<UField>()).next = temporary.cast();
        (*temporary.cast::<UField>()).next = sink.cast();
        (*sink.cast::<UField>()).next = wrapper.cast();
        (*wrapper.cast::<UField>()).next = leaf.cast();
        // The third caller's field is a genuine constructed local, not a parameter.
        let local = (*callers[2].cast::<UStruct>()).children.cast::<UProperty>();
        (*local).property_flags = 0x400000;
        (*callers[2]).num_parms = 0;
        (*callers[2]).parms_size = 0;
        let class = access.native_class("Core.ManagedLvalueReceiver").unwrap();
        let property = access
            .find_field(
                class.cast(),
                access.intern_str("Value", FindName::Find).unwrap(),
                access.native_class("Property").unwrap(),
            )
            .cast::<UProperty>();
        assert!(!property.is_null());
        let mut scripts = Vec::new();
        for (index, function) in callers.into_iter().enumerate() {
            let destination =
                if index == 0 { property } else { (*function.cast::<UStruct>()).children.cast() };
            let token =
                if index == 0 { generated::EX_InstanceVariable } else { generated::EX_LocalVariable } as u8;
            let mut code = Vec::new();
            for rhs in 0..2 {
                code.extend([generated::EX_Let as u8, token]);
                code.extend((*destination.cast::<UObject>()).index.to_le_bytes());
                if rhs == 0 {
                    code.extend([generated::EX_StringConst as u8, b'O', b'L', b'D', 0]);
                } else {
                    code.push(generated::EX_FinalFunction as u8);
                    code.extend((*wrapper.cast::<UObject>()).index.to_le_bytes());
                    code.push(generated::EX_EndFunctionParms as u8);
                }
            }
            code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
            scripts.push((function, code));
        }
        let mut temporary_code = vec![generated::EX_Let as u8, generated::EX_InstanceVariable as u8];
        temporary_code.extend((*property.cast::<UObject>()).index.to_le_bytes());
        temporary_code.extend([
            generated::EX_StringConst as u8,
            b'O',
            b'L',
            b'D',
            0,
            generated::EX_FinalFunction as u8,
        ]);
        temporary_code.extend((*sink.cast::<UObject>()).index.to_le_bytes());
        temporary_code.push(generated::EX_FinalFunction as u8);
        temporary_code.extend((*wrapper.cast::<UObject>()).index.to_le_bytes());
        temporary_code.extend([
            generated::EX_EndFunctionParms as u8,
            generated::EX_EndFunctionParms as u8,
            hp2_core::expression_archive::token::RETURN,
            generated::EX_Nothing as u8,
        ]);
        let mut sink_code = vec![generated::EX_Let as u8, generated::EX_InstanceVariable as u8];
        sink_code.extend((*property.cast::<UObject>()).index.to_le_bytes());
        sink_code.push(generated::EX_LocalVariable as u8);
        sink_code.extend((*sink_input.cast::<UObject>()).index.to_le_bytes());
        sink_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        scripts.push((temporary, temporary_code));
        scripts.push((sink, sink_code));
        let wrapper_code = call_code(leaf, &[]);
        let leaf_code = vec![
            hp2_core::expression_archive::token::RETURN,
            generated::EX_StringConst as u8,
            b'N',
            b'E',
            b'W',
            0,
            hp2_core::expression_archive::token::RETURN,
            generated::EX_Nothing as u8,
        ];
        let hashes = [hash(&wrapper_code), hash(&leaf_code)];
        scripts.push((wrapper, wrapper_code));
        scripts.push((leaf, leaf_code));
        let mut scripts = Scripts(scripts);
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/ManagedLvalueFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}
unsafe fn wrapper(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let leaf = f.resolve_exact(object, "ManagedLvalueFixture.Suite.Leaf")?;
        f.invoke_return::<16, 16>(leaf, object, 1, 6, None, |_| Ok(()))
    }
}
unsafe fn leaf(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let address = call.value_address(CallValue::Return, 0)?.address.cast::<TArrayRaw>();
    unsafe {
        if !call.return_is_initialized() {
            address.write_unaligned(EMPTY);
        }
        access.assign_fstring(address, &text("NEW"))?;
        call.mark_return_initialized();
    }
    Ok(())
}

unsafe fn raw_leaf(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *mut generated::FFrame,
    result: *mut std::ffi::c_void,
) -> RuntimeResult<ScriptPreCallDecision> {
    if WHICH.get() == 3 {
        DESTINATION.set(result.cast());
    }
    unsafe {
        access.assign_fstring(result.cast(), &text("NEW"))?;
    }
    if BODY_FAIL.get() {
        return Err(RuntimeError::new("raw leaf failure"));
    }
    Ok(ScriptPreCallDecision::Consume)
}
unsafe fn observe(
    access: CoreAccess<'_>,
    _: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if function == CALLER.get() && matches!(phase, ScriptScopePhase::Enter) && WHICH.get() != 0 {
        DESTINATION.set(params.cast_mut().cast());
    } else if function != CALLER.get() && matches!(phase, ScriptScopePhase::Exit { .. }) {
        SEEN.with(|seen| *seen.borrow_mut() = unsafe { units(DESTINATION.get()) });
        access.collect_garbage(0, 0, &|_| Ok(()))?;
        assert!(access.object_at(SENTINEL.get()).is_null());
        if matches!(phase, ScriptScopePhase::Exit { succeeded: true }) && FAIL.get() {
            return Err(RuntimeError::new("managed lvalue leaf exit"));
        }
    }
    Ok(())
}
#[test]
fn constructed_lvalues_are_updated_before_collecting_leaf_exit() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("managed-lvalue-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/ManagedLvalueFixture.u")).unwrap());
    for mode in 0..4 {
        let owner = fixture_owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(&format!("ManagedLvalueFixture.Suite.{name}")),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        let callers = ["Receiver", "Out", "Local", "Temporary"].map(load);
        let functions = [load("Wrapper"), load("Leaf")];
        let names = ["ManagedLvalueFixture.Suite.Wrapper", "ManagedLvalueFixture.Suite.Leaf"];
        let field_names =
            ["ManagedLvalueFixture.Suite.Wrapper.ReturnValue", "ManagedLvalueFixture.Suite.Leaf.ReturnValue"];
        let descriptors = std::array::from_fn(|i| ScriptBindingDescriptor {
            identity: names[i],
            package_sha256: package_sha,
            body_sha256: hashes[i],
            signature: schema(functions[i], [field_names[i]], &RETURN_FIELDS[i]),
            receiver_fields: &[],
            body: if i == 0 { wrapper } else { leaf },
            entry: hp2_core::script_runtime::local_entry::<16, 4>,
        });
        let catalog = CATALOG.get_or_init(|| descriptors);
        if mode != 0 {
            access.install_compiled_scripts(if mode == 2 { catalog } else { &catalog[..1] }).unwrap();
        }
        let object = unsafe {
            access
                .construct_object(
                    access.native_class("Core.ManagedLvalueReceiver").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        unsafe {
            for value in [
                object,
                functions[0].cast(),
                functions[1].cast(),
                callers[0].cast(),
                callers[1].cast(),
                callers[2].cast(),
                callers[3].cast(),
            ] {
                access.add_root(value);
            }
        }
        let guard = unsafe {
            access
                .install_script_scope_observer(
                    "managed-lvalue",
                    &[functions[1], callers[0], callers[1], callers[2], callers[3]],
                    observe,
                )
                .unwrap()
        };
        let replacement = if mode == 3 {
            Some(unsafe {
                access
                    .install_script_result_body_replacement("managed-raw-leaf", &[functions[1]], raw_leaf)
                    .unwrap()
            })
        } else {
            None
        };
        for (index, caller) in callers.into_iter().enumerate() {
            if index == 3 && mode != 0 && mode != 3 {
                continue;
            }
            CALLER.set(caller);
            WHICH.set(index);
            for failure in 0..if mode == 3 { 3 } else { 2 } {
                let fail = failure != 0;
                FAIL.set(failure == 1);
                BODY_FAIL.set(failure == 2);
                SEEN.with(|seen| seen.borrow_mut().clear());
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
                SENTINEL.set(unsafe { (*sentinel).index });
                DESTINATION.set(unsafe { &raw mut (*object.cast::<Receiver>()).value });
                let mut params = EMPTY;
                let outcome = unsafe {
                    access.execute_event(object, caller, (&raw mut params).cast(), ptr::null_mut())
                };
                assert_eq!(outcome.is_err(), fail, "mode={mode} destination={index}");
                if index != 3 || mode == 3 {
                    assert_eq!(
                        SEEN.with(|seen| seen.borrow().clone()),
                        text("NEW"),
                        "mode={mode} destination={index} fail={fail}"
                    );
                }
                if index == 3 {
                    let expected = if fail { "OLD" } else { "NEW" };
                    assert_eq!(unsafe { units(&raw mut (*object.cast::<Receiver>()).value) }, text(expected));
                }
                unsafe {
                    access.destroy_owned_fstring(&raw mut params).unwrap();
                }
            }
        }
        drop(replacement);
        drop(guard);
        DESTINATION.set(ptr::null_mut());
        CALLER.set(ptr::null_mut());
        BODY_FAIL.set(false);
        for value in [
            object,
            functions[0].cast(),
            functions[1].cast(),
            callers[0].cast(),
            callers[1].cast(),
            callers[2].cast(),
            callers[3].cast(),
        ] {
            access.remove_root(value);
        }
        owner.shutdown().unwrap();
    }
}
