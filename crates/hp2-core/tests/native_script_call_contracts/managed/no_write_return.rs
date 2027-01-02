//! No-write interpreter and replacement paths must not publish output storage.
use super::super::*;
use hp2_abi::engine::generated::FFrame;

static FIELDS: [OnceLock<[ScriptFieldDescriptor; 1]>; 2] = [const { OnceLock::new() }; 2];
static STRING_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();

unsafe fn consume(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *mut FFrame,
) -> RuntimeResult<ScriptPreCallDecision> {
    Ok(ScriptPreCallDecision::Consume)
}

fn save(root: &Path) {
    let owner = owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("NoWriteFixture", FindName::Add).unwrap(),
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
        let functions = [make_function(access, suite, "Nothing"), make_function(access, suite, "Writable")];
        let string = super::lvalue_return::result_function(access, suite, "StringNothing");
        (*suite).properties_align = 4;
        (*suite).children = functions[0].cast();
        (*functions[0].cast::<UField>()).next = functions[1].cast();
        (*functions[1].cast::<UField>()).next = string.cast();
        let mut writable = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
        writable.extend(77_i32.to_le_bytes());
        writable.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut scripts = Scripts(vec![
            (functions[0], vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
            (functions[1], writable),
            (string, vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
        ]);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/NoWriteFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
    }
    owner.shutdown().unwrap();
}

#[test]
fn nothing_and_consumed_body_leave_old_and_output_only_untouched() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("no-write-return-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    save(&root);
    let owner = owner(&root);
    let access = owner.access();
    let functions = ["Nothing", "Writable"].map(|name| unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("NoWriteFixture.Suite.{name}")),
                1,
            )
            .unwrap()
            .cast::<UFunction>()
    });
    let string = unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text("NoWriteFixture.Suite.StringNothing"),
                1,
            )
            .unwrap()
            .cast::<UFunction>()
    };
    let string_signature =
        super::schema(string, ["NoWriteFixture.Suite.StringNothing.ReturnValue"], &STRING_FIELDS);
    let names = ["NoWriteFixture.Suite.Nothing", "NoWriteFixture.Suite.Writable"];
    let field_names =
        ["NoWriteFixture.Suite.Nothing.ReturnValue", "NoWriteFixture.Suite.Writable.ReturnValue"];
    let signatures = std::array::from_fn::<_, 2, _>(|i| {
        signature(access, functions[i], names[i], [field_names[i]], &FIELDS[i])
    });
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
        for value in [object, functions[0].cast(), functions[1].cast(), string.cast()] {
            access.add_root(value);
        }
    }
    let mut control_parameters = 0_i32;
    let mut control_output = MaybeUninit::<i32>::uninit();
    let mut control = unsafe {
        NativeCall::new_output(
            &signatures[1],
            CallStorage { address: (&raw mut control_parameters).cast(), len: 4 },
            CallStorage { address: control_output.as_mut_ptr().cast(), len: 4 },
            &[],
            &[],
        )
        .unwrap()
    };
    unsafe {
        access.execute_script_function(object, functions[1], &mut control).unwrap();
    }
    assert!(control.return_is_initialized());
    assert_eq!(unsafe { control_output.assume_init() }, 77);
    for consumed in [false, true] {
        let function = functions[usize::from(consumed)];
        let signature = signatures[usize::from(consumed)];
        let guard = if consumed {
            Some(unsafe {
                access.install_script_body_replacement("no-write-consume", &[function], consume).unwrap()
            })
        } else {
            None
        };
        let mut parameters = 0_i32;
        let mut old = 0x1234_5678_i32;
        unsafe {
            access
                .execute_event(object, function, (&raw mut parameters).cast(), (&raw mut old).cast())
                .unwrap();
        }
        assert_eq!(old, 0x1234_5678, "consumed={consumed}");
        let mut output = MaybeUninit::<i32>::new(0x5a5a_5a5a);
        let mut call = unsafe {
            NativeCall::new_output(
                &signature,
                CallStorage { address: (&raw mut parameters).cast(), len: 4 },
                CallStorage { address: output.as_mut_ptr().cast(), len: 4 },
                &[],
                &[],
            )
            .unwrap()
        };
        unsafe {
            access.execute_script_function(object, function, &mut call).unwrap();
        }
        assert!(!call.return_is_initialized(), "consumed={consumed}");
        assert_eq!(unsafe { output.assume_init() }, 0x5a5a_5a5a, "consumed={consumed}");
        drop(guard);
    }
    for consumed in [false, true] {
        let guard = if consumed {
            Some(unsafe {
                access.install_script_body_replacement("no-write-string-consume", &[string], consume).unwrap()
            })
        } else {
            None
        };
        let mut parameters = super::EMPTY;
        let mut old = super::EMPTY;
        unsafe {
            access.assign_fstring(&raw mut old, &text("OLD")).unwrap();
            access
                .execute_event(object, string, (&raw mut parameters).cast(), (&raw mut old).cast())
                .unwrap();
            assert_eq!(super::units(&old), text("OLD"));
        }
        let mut output = MaybeUninit::<TArrayRaw>::uninit();
        unsafe {
            output.as_mut_ptr().cast::<u8>().write_bytes(0xa5, 16);
        }
        let mut call = unsafe {
            NativeCall::new_output(
                &string_signature,
                CallStorage { address: (&raw mut parameters).cast(), len: 16 },
                CallStorage { address: output.as_mut_ptr().cast(), len: 16 },
                &[],
                &[],
            )
            .unwrap()
        };
        unsafe {
            access.execute_script_function(object, string, &mut call).unwrap();
        }
        assert!(!call.return_is_initialized(), "managed consumed={consumed}");
        assert_eq!(unsafe { std::slice::from_raw_parts(output.as_ptr().cast::<u8>(), 16) }, &[0xa5; 16]);
        unsafe {
            access.destroy_owned_fstring(&raw mut old).unwrap();
            access.destroy_owned_fstring(&raw mut parameters).unwrap();
        }
        drop(guard);
    }
    for value in [object, functions[0].cast(), functions[1].cast(), string.cast()] {
        access.remove_root(value);
    }
    owner.shutdown().unwrap();
}
