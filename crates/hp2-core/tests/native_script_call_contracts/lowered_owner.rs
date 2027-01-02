//! Lifecycle and collecting-root witnesses for the frame-free lowered callback owner.
use super::*;
use hp2_abi::engine::generated::UObjectProperty;
use std::mem::size_of;

const SINGULAR: u32 = hp2_core::vm_dispatch::FUNC_SINGULAR;
thread_local! {
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static PRE_MODE: Cell<u8> = const { Cell::new(0) };
}
fn log(event: &'static str) {
    LOG.with(|log| log.borrow_mut().push(event));
}
fn take_log() -> Vec<&'static str> {
    LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

fn fixture(name: &str) -> (CoreOwner, PathBuf) {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("lowered-owner-{name}-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    (owner(&root), root)
}

unsafe fn function(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    // SAFETY: Function's Within=Struct constraint accepts this canonical class.
    let function = unsafe {
        access
            .construct_object(
                access.native_class("Function").unwrap(),
                access.native_class("Object").unwrap().cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                0,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UFunction>();
    unsafe {
        (*function).function_flags = 2;
        (*function).return_value_offset = u16::MAX;
    }
    function
}
unsafe fn pre(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    log("pre");
    match PRE_MODE.get() {
        1 => Ok(ScriptPreCallDecision::Consume),
        2 => Err(RuntimeError::new("lowered pre failure")),
        _ => Ok(ScriptPreCallDecision::Continue),
    }
}
unsafe fn scope_a(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    log(match phase {
        ScriptScopePhase::Enter => "a+",
        ScriptScopePhase::Exit { .. } => "a-",
    });
    Ok(())
}
unsafe fn scope_b(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    log(match phase {
        ScriptScopePhase::Enter => "b+",
        ScriptScopePhase::Exit { .. } => "b-",
    });
    Ok(())
}
unsafe fn post(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<()> {
    log("post");
    Ok(())
}
unsafe fn observer(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<()> {
    log("observer");
    Ok(())
}
fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    if let VmObservation::CompiledCall { phase, .. } = event {
        log(match phase {
            CompiledCallPhase::ScriptCallEnter => "script+",
            CompiledCallPhase::FunctionEnter => "function+",
            CompiledCallPhase::FunctionExit => "function-",
            CompiledCallPhase::ScriptCallExit => "script-",
        });
    }
    Ok(())
}

#[test]
fn lowered_admission_hooks_reentry_and_errors() {
    let (owner, _root) = fixture("lifecycle");
    let access = owner.access();
    // SAFETY: these canonical records and the initialized argument storage outlive every synchronous call.
    unsafe {
        let receiver = access
            .construct_object(
                access.native_class("Object").unwrap(),
                access.transient_package(),
                0,
                0x4000,
                ptr::null_mut(),
            )
            .unwrap();
        let f = function(access, "LoweredLifecycle");
        let value = int_out_parameter(access, f, "Value", 0, ptr::null_mut());
        (*f.cast::<UStruct>()).children = value.cast();
        (*f.cast::<UStruct>()).property_link = value.cast();
        (*f.cast::<UStruct>()).properties_size = 4;
        (*f.cast::<UStruct>()).properties_align = 4;
        (*f).num_parms = 1;
        (*f).parms_size = 4;
        let pre_guard = access.install_script_pre_observer("lowered-pre", &[f], pre).unwrap();
        let a = access.install_script_scope_observer("lowered-a", &[f], scope_a).unwrap();
        let b = access.install_script_scope_observer("lowered-b", &[f], scope_b).unwrap();
        let post_guard = access.install_script_post_call_hook([f, f], post).unwrap();
        let observer_guard = access.install_script_observer("lowered-observer", &[f], observer).unwrap();
        access.set_vm_observer(Some(observe));
        let mut value = 7_i32;
        let storage = CallStorage { address: (&raw mut value).cast(), len: 4 };
        PRE_MODE.set(0);
        take_log();
        access
            .execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                log("body");
                value = 42;
                Ok(())
            })
            .unwrap();
        assert_eq!(value, 42);
        assert_eq!(
            take_log(),
            [
                "script+",
                "function+",
                "pre",
                "a+",
                "b+",
                "body",
                "b-",
                "a-",
                "function-",
                "script-",
                "post",
                "observer"
            ]
        );
        PRE_MODE.set(1);
        access
            .execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                log("body");
                Ok(())
            })
            .unwrap();
        assert_eq!(take_log(), ["script+", "function+", "pre", "function-", "script-"]);
        PRE_MODE.set(2);
        let error = access
            .execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                log("body");
                Ok(())
            })
            .unwrap_err();
        assert!(error.to_string().contains("lowered pre failure"));
        assert_eq!(take_log(), ["script+", "function+", "pre"]);
        PRE_MODE.set(0);
        let error = access
            .execute_lowered_script_function(
                receiver,
                f,
                CallStorage { address: storage.address, len: 3 },
                ptr::null_mut(),
                || {
                    log("body");
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("Invalid lowered script callback ABI"));
        assert!(take_log().is_empty());
        (*f).function_flags |= hp2_core::vm_dispatch::FUNC_NATIVE;
        assert!(
            access
                .execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                    log("body");
                    Ok(())
                })
                .is_err()
        );
        (*f).function_flags &= !hp2_core::vm_dispatch::FUNC_NATIVE;
        assert!(take_log().is_empty());
        assert!(
            access
                .execute_lowered_script_function(ptr::null_mut(), f, storage, ptr::null_mut(), || {
                    log("body");
                    Ok(())
                })
                .is_err()
        );
        assert!(take_log().is_empty());
        (*f).function_flags |= SINGULAR;
        access
            .execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                log("body");
                access.execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                    log("nested-body");
                    Ok(())
                })?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            take_log(),
            [
                "script+",
                "function+",
                "pre",
                "a+",
                "b+",
                "body",
                "script+",
                "script-",
                "b-",
                "a-",
                "function-",
                "script-",
                "post",
                "observer"
            ]
        );
        assert_eq!((*receiver).object_flags & SINGULAR, 0);
        let error = access
            .execute_lowered_script_function(receiver, f, storage, ptr::null_mut(), || {
                log("body");
                value = 81;
                Err(RuntimeError::new("lowered body failure"))
            })
            .unwrap_err();
        assert!(error.to_string().contains("lowered body failure"));
        assert_eq!(value, 81);
        assert_eq!(take_log(), ["script+", "function+", "pre", "a+", "b+", "body", "b-", "a-"]);
        assert_ne!(
            (*receiver).object_flags & SINGULAR,
            0,
            "execution failure retains the canonical singular flag"
        );
        (*receiver).object_flags &= !SINGULAR;
        access.set_vm_observer(None);
        drop(observer_guard);
        drop(post_guard);
        drop(b);
        drop(a);
        drop(pre_guard);
    }
    owner.shutdown().unwrap();
}

#[repr(C)]
struct ObjectParameters {
    argument: *mut UObject,
    returned: *mut UObject,
}

#[test]
fn lowered_argument_and_initialized_result_survive_collection_then_release() {
    let (owner, _root) = fixture("roots");
    let access = owner.access();
    // SAFETY: property links, storage and object records remain valid through each collection;
    // all synthetic records are owned by Core and rooted until the final collection.
    unsafe {
        let class = access.native_class("Object").unwrap();
        let receiver =
            access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        let f = function(access, "LoweredRootFunction");
        let mut properties = Vec::new();
        for (name, offset, flags) in
            [("Argument", 0, 0x80), ("ReturnValue", size_of::<*mut UObject>(), 0x480)]
        {
            let p = access
                .construct_object(
                    access.native_class("ObjectProperty").unwrap(),
                    f.cast(),
                    access.intern_str(name, FindName::Add).unwrap(),
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*p).array_dim = 1;
            (*p).element_size = size_of::<*mut UObject>() as i32;
            (*p).offset = offset as i32;
            (*p).property_flags = flags;
            (*p.cast::<UObjectProperty>()).property_class = class.cast();
            properties.push(p);
        }
        (*properties[0].cast::<UField>()).next = properties[1].cast();
        (*properties[0]).property_link_next = properties[1].cast();
        (*f.cast::<UStruct>()).children = properties[0].cast();
        (*f.cast::<UStruct>()).property_link = properties[0].cast();
        (*f.cast::<UStruct>()).properties_size = size_of::<ObjectParameters>() as i32;
        (*f.cast::<UStruct>()).properties_align = size_of::<*mut UObject>() as i32;
        (*f).num_parms = 2;
        (*f).parms_size = size_of::<ObjectParameters>() as u16;
        (*f).return_value_offset = size_of::<*mut UObject>() as u16;
        access.add_root(receiver);
        access.add_root(f.cast());
        for &property in &properties {
            access.add_root(property.cast());
        }
        for fail in [false, true] {
            let arg =
                access.construct_object(class, access.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let result_object =
                access.construct_object(class, access.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let sentinel =
                access.construct_object(class, access.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let (arg_index, result_index, sentinel_index) =
                ((*arg).index, (*result_object).index, (*sentinel).index);
            let mut params = ObjectParameters { argument: arg, returned: ptr::null_mut() };
            let mut result = result_object;
            let storage =
                CallStorage { address: (&raw mut params).cast(), len: size_of::<ObjectParameters>() };
            let outcome = access.execute_lowered_script_function(
                receiver,
                f,
                storage,
                (&raw mut result).cast(),
                || {
                    access.collect_garbage(0, 0, &|_| Ok(()))?;
                    assert_eq!(
                        access.object_at(arg_index),
                        arg,
                        "only the argument prefix retains this object"
                    );
                    assert_eq!(
                        access.object_at(result_index),
                        result_object,
                        "only the initialized direct result retains this object"
                    );
                    assert!(access.object_at(sentinel_index).is_null(), "collection really occurred");
                    assert_eq!(params.argument, arg);
                    if fail { Err(RuntimeError::new("lowered root body failure")) } else { Ok(()) }
                },
            );
            assert_eq!(outcome.is_err(), fail);
            if fail {
                assert!(outcome.unwrap_err().to_string().contains("lowered root body failure"));
            }
            params.argument = ptr::null_mut();
            result = ptr::null_mut();
            let _ = (params, result);
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            assert!(access.object_at(arg_index).is_null(), "argument root released after return or error");
            assert!(access.object_at(result_index).is_null(), "result root released after return or error");
        }
        for &property in &properties {
            access.remove_root(property.cast());
        }
        access.remove_root(f.cast());
        access.remove_root(receiver);
    }
    owner.shutdown().unwrap();
}

thread_local! {
    static REDIRECT_TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
}
unsafe fn redirect_pre(
    _: CoreAccess<'_>,
    _: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    len: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    assert_eq!(function, REDIRECT_TARGET.get(), "the resolved target owns admission hooks");
    assert_eq!(len, 4);
    assert_eq!(unsafe { params.cast::<i32>().read_unaligned() }, 7);
    log("target-pre");
    Ok(ScriptPreCallDecision::Continue)
}
unsafe fn redirect_post(
    _: CoreAccess<'_>,
    _: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    len: usize,
) -> RuntimeResult<()> {
    assert_eq!(function, REDIRECT_TARGET.get());
    assert_eq!(len, 4);
    assert_eq!(unsafe { params.cast::<i32>().read_unaligned() }, 42);
    log("target-post");
    Ok(())
}
fn redirect_observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (function, phase) = match event {
        VmObservation::CompiledCall { function, phase, .. } => (function, phase),
        VmObservation::FunctionEnter { function, .. } => (function, CompiledCallPhase::FunctionEnter),
        VmObservation::FunctionExit { function, .. } => (function, CompiledCallPhase::FunctionExit),
        VmObservation::ScriptCallEnter { function, .. } => (function, CompiledCallPhase::ScriptCallEnter),
        VmObservation::ScriptCallExit { function, .. } => (function, CompiledCallPhase::ScriptCallExit),
        _ => return Ok(()),
    };
    assert_eq!(function, REDIRECT_TARGET.get(), "observation must name the resolved function");
    log(match phase {
        CompiledCallPhase::ScriptCallEnter => "script+",
        CompiledCallPhase::FunctionEnter => "function+",
        CompiledCallPhase::FunctionExit => "function-",
        CompiledCallPhase::ScriptCallExit => "script-",
    });
    Ok(())
}

#[test]
fn lowered_redirect_runs_resolved_interpreted_target_not_original_closure() {
    let (owner, _root) = fixture("redirect");
    let access = owner.access();
    // SAFETY: both canonical functions have identical initialized parameter layouts.
    // The target's borrowed script bytes remain attached only until Scripts is dropped.
    unsafe {
        let receiver = access
            .construct_object(
                access.native_class("Object").unwrap(),
                access.transient_package(),
                0,
                0x4000,
                ptr::null_mut(),
            )
            .unwrap();
        let source = function(access, "LoweredRedirectSource");
        let target = function(access, "LoweredRedirectTarget");
        let mut target_value = ptr::null_mut();
        for f in [source, target] {
            let value = int_out_parameter(access, f, "Value", 0, ptr::null_mut());
            (*f.cast::<UStruct>()).children = value.cast();
            (*f.cast::<UStruct>()).property_link = value.cast();
            (*f.cast::<UStruct>()).properties_size = 4;
            (*f.cast::<UStruct>()).properties_align = 4;
            (*f).num_parms = 1;
            (*f).parms_size = 4;
            if f == target {
                target_value = value;
            }
        }
        let mut code = vec![generated::EX_Let as u8, generated::EX_LocalVariable as u8];
        code.extend((*target_value.cast::<UObject>()).index.to_le_bytes());
        code.push(generated::EX_IntConst as u8);
        code.extend(42_i32.to_le_bytes());
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut scripts = Scripts(vec![(target, code)]);
        let bytes = &mut scripts.0[0].1;
        (*target.cast::<UStruct>()).script =
            TArrayRaw { data: bytes.as_mut_ptr().cast(), num: bytes.len() as i32, max: bytes.len() as i32 };
        REDIRECT_TARGET.set(target);
        take_log();
        let pre_guard = access
            .install_script_pre_observer("lowered-redirect-pre", &[source, target], redirect_pre)
            .unwrap();
        let post_guard = access.install_script_post_call_hook([source, target], redirect_post).unwrap();
        let redirect = access.install_script_redirect(receiver, source, target).unwrap();
        access.set_vm_observer(Some(redirect_observe));
        let mut value = 7_i32;
        let mut original_ran = false;
        let storage = CallStorage { address: (&raw mut value).cast(), len: 4 };
        access
            .execute_lowered_script_function(receiver, source, storage, ptr::null_mut(), || {
                original_ran = true;
                Ok(())
            })
            .unwrap();
        assert!(!original_ran, "a redirected call cannot run the source closure");
        assert_eq!(value, 42, "the actual target script changed its reflected prefix");
        assert_eq!(take_log(), ["script+", "function+", "target-pre", "function-", "script-", "target-post"]);
        access.set_vm_observer(None);
        drop(redirect);
        drop(post_guard);
        drop(pre_guard);
        REDIRECT_TARGET.set(ptr::null_mut());
        drop(scripts);
    }
    owner.shutdown().unwrap();
}
