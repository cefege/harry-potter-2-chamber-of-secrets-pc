//! Output-only managed returns through the saved-package compiled call owner.
use super::*;
use hp2_core::script_aot::{Frame, Slot};
use std::mem::MaybeUninit;

static CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static FAILURE: Cell<u8> = const { Cell::new(0) };
    static RAW: Cell<bool> = const { Cell::new(false) };
    static RAW_RESULT: Cell<*mut TArrayRaw> = const { Cell::new(ptr::null_mut()) };
}

unsafe fn caller(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe {
        let frame = Frame::enter(access, object, function, call);
        frame.step()?;
        let leaf = frame.resolve_exact(object, "ManagedCallFixture.Suite.Leaf")?;
        let input = frame.lv(frame.local(0), "Input", 0);
        frame.invoke_return::<32, 16>(leaf, object, 1, 12, None, |args| {
            access.collect_garbage(0, 0, &|_| Ok(()))?;
            if FAILURE.get() == 1 {
                return Err(RuntimeError::new("output argument failure"));
            }
            args.out(Slot::Str, input)
        })
    }
}

unsafe fn raw_leaf(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *mut generated::FFrame,
    result: *mut std::ffi::c_void,
) -> RuntimeResult<ScriptPreCallDecision> {
    RAW_RESULT.set(result.cast());
    unsafe {
        access.assign_fstring(result.cast(), &text("NEW"))?;
    }
    if FAILURE.get() == 4 {
        return Err(RuntimeError::new("raw output failure"));
    }
    Ok(ScriptPreCallDecision::Consume)
}

unsafe fn observe(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if RAW.get() && !RAW_RESULT.get().is_null() && matches!(phase, ScriptScopePhase::Exit { .. }) {
        assert_eq!(unsafe { units(RAW_RESULT.get()) }, text("NEW"));
        access.collect_garbage(0, 0, &|_| Ok(()))?;
    }
    match phase {
        ScriptScopePhase::Enter if FAILURE.get() == 2 => {
            access.collect_garbage(0, 0, &|_| Ok(()))?;
            Err(RuntimeError::new("output enter failure"))
        }
        ScriptScopePhase::Exit { succeeded: true } if FAILURE.get() == 3 => {
            Err(RuntimeError::new("output exit failure"))
        }
        _ => Ok(()),
    }
}

#[test]
fn lowered_output_only_string_is_not_read_or_written_before_return() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("managed-output-only-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save_managed_fixture(&root);
    let package_sha = hash(&fs::read(root.join("System/ManagedCallFixture.u")).unwrap());
    let owner = owner(&root);
    let access = owner.access();
    let leaf = load(access, "Leaf");
    let function = load(access, "Caller");
    let signature = schema(
        function,
        ["ManagedCallFixture.Suite.Caller.Input", "ManagedCallFixture.Suite.Caller.ReturnValue"],
        &CALLER_FIELDS,
    );
    let descriptors = [ScriptBindingDescriptor {
        identity: "ManagedCallFixture.Suite.Caller",
        package_sha256: package_sha,
        body_sha256: hashes[1],
        signature,
        receiver_fields: &[],
        body: caller,
        entry: hp2_core::script_runtime::local_entry::<32, 4>,
    }];
    access.install_compiled_scripts(CATALOG.get_or_init(|| descriptors)).unwrap();
    let object = unsafe {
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
        for value in [object, leaf.cast(), function.cast()] {
            access.add_root(value);
        }
    }
    let guard =
        unsafe { access.install_script_scope_observer("output-only-enter", &[leaf], observe).unwrap() };
    for raw in [false, true] {
        RAW.set(raw);
        let replacement = if raw {
            Some(unsafe {
                access.install_script_result_body_replacement("output-raw-leaf", &[leaf], raw_leaf).unwrap()
            })
        } else {
            None
        };
        for failure in if raw { &[1, 2, 3, 4, 0][..] } else { &[1, 2, 3, 0][..] } {
            let failure = *failure;
            FAILURE.set(failure);
            for poison in [false, true] {
                RAW_RESULT.set(ptr::null_mut());
                let mut parameters = [EMPTY, EMPTY];
                let source = TArrayRaw { data: INPUT.as_ptr().cast_mut().cast(), num: 4, max: 4 };
                unsafe {
                    access.copy_owned_fstring(&raw mut parameters[0], &source).unwrap();
                }
                let mut output = MaybeUninit::<TArrayRaw>::uninit();
                if poison {
                    unsafe {
                        output.as_mut_ptr().cast::<u8>().write_bytes(0xa5, 16);
                    }
                }
                let result = CallStorage { address: output.as_mut_ptr().cast(), len: 16 };
                let mut call = unsafe {
                    NativeCall::new_output(
                        &signature,
                        CallStorage { address: parameters.as_mut_ptr().cast(), len: 32 },
                        result,
                        &[true],
                        &[],
                    )
                    .unwrap()
                };
                let outcome = unsafe { access.execute_script_function(object, function, &mut call) };
                assert_eq!(outcome.is_err(), failure != 0, "failure={failure} poison={poison}");
                assert_eq!(
                    call.return_is_initialized(),
                    failure == 0 || failure == 3 || failure == 4,
                    "failure={failure} poison={poison}"
                );
                if failure == 1 || failure == 2 {
                    let expected =
                        if failure == 1 { "output argument failure" } else { "output enter failure" };
                    assert!(outcome.unwrap_err().to_string().contains(expected));
                    if poison {
                        assert_eq!(
                            unsafe { std::slice::from_raw_parts(output.as_ptr().cast::<u8>(), 16) },
                            &[0xa5; 16]
                        );
                    }
                } else {
                    if failure == 3 {
                        assert!(outcome.unwrap_err().to_string().contains("output exit failure"));
                    } else if failure == 4 {
                        assert!(outcome.unwrap_err().to_string().contains("raw output failure"));
                    }
                    assert_eq!(
                        unsafe { units(output.as_ptr()) },
                        if raw { text("NEW") } else { INPUT.to_vec() }
                    );
                    unsafe {
                        access.destroy_owned_fstring(output.as_mut_ptr()).unwrap();
                    }
                }
                unsafe {
                    for value in &mut parameters {
                        access.destroy_owned_fstring(value).unwrap();
                    }
                }
            }
        }
        drop(replacement);
    }
    RAW.set(false);
    RAW_RESULT.set(ptr::null_mut());
    FAILURE.set(0);
    drop(guard);
    for value in [object, leaf.cast(), function.cast()] {
        access.remove_root(value);
    }
    owner.shutdown().unwrap();
}
