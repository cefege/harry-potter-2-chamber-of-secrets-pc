//! Shipping-feature execution of authenticated retail functions, without a VM fallback.

#[cfg(feature = "script-reference")]
compile_error!("retail_script_no_vm must run without script-reference");

use hp2_abi::engine::generated::{UFunction, UObject, UStruct};
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreOwner, CoreProcessMode, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, NativeCall};
use std::{fs, path::PathBuf, ptr};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn wide(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).chain([0]).collect()
}

#[test]
fn retail_callbacks_require_compiled_bodies_and_states_require_continuations() {
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let artifact = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    for compiled in [false, true] {
        let root = artifact.join(format!("compiled-only-{compiled}-{}", std::process::id()));
        assert!(!root.exists(), "fresh isolated data directory");
        fs::create_dir_all(root.join("System")).unwrap();
        fs::copy(source.join("System/Core.u"), root.join("System/Core.u")).unwrap();
        fs::write(root.join("System/System.ini"), "[Core.System]\nPaths=*.u\n").unwrap();
        fs::write(root.join("System/User.ini"), "").unwrap();
        let options = CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/System.ini"),
            user_ini: root.join("System/User.ini"),
            command_line: Vec::new(),
            output,
            log_file: None,
        };
        let owner = if compiled {
            CoreOwner::new(options)
        } else {
            // SAFETY: no extra declarations or context; retain frozen retail admission,
            // deliberately omitting the compiled catalog rather than enabling fixtures.
            unsafe { CoreOwner::with_native_classes_context_and_scripts(options, &[], (), &[], &[]) }
        }
        .unwrap();
        let access = owner.access();
        access.set_process_mode(CoreProcessMode {
            is_client: true,
            is_scriptable: true,
            ..CoreProcessMode::default()
        });
        // SAFETY: the loader authenticates Core.u; all records and scalar call storage
        // below remain owned and live until shutdown, with no destructive reentry.
        unsafe {
            let class = access
                .static_load_class(
                    access.native_class("Commandlet").unwrap(),
                    ptr::null_mut(),
                    &wide("Core.SimpleCommandlet"),
                    1,
                )
                .unwrap();
            assert!(!class.is_null());
            let object: *mut UObject =
                access.construct_object(class, access.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let function: *mut UFunction = access
                .find_object_function_by_name(
                    object,
                    access.intern_str("TestFunction", FindName::Find).unwrap(),
                    false,
                )
                .unwrap();
            assert!(!function.is_null());
            let mut result = -12345_i32;
            let event = access.execute_event(object, function, (&raw mut result).cast(), ptr::null_mut());
            if compiled {
                event.unwrap();
                assert_eq!(result, 666, "actual frozen retail function return");
            } else {
                assert!(event.unwrap_err().to_string().contains("no compiled or frame-free native binding"));
                assert_eq!(result, -12345, "missing event binding must not execute retail bytecode");
            }
            let descriptor = hp2_core::compiled_script::generated_registry::SCRIPT_BINDINGS
                .iter()
                .find(|binding| binding.identity == "Core.SimpleCommandlet.TestFunction")
                .unwrap();
            result = -23456;
            let mut call = NativeCall::new(
                &descriptor.signature,
                CallStorage { address: (&raw mut result).cast(), len: size_of::<i32>() },
                None,
                &[],
                &[],
            )
            .unwrap();
            let nested = access.execute_script_function(object, function, &mut call);
            if compiled {
                nested.unwrap();
                assert_eq!(result, 666, "nested compiled call return");
            } else {
                assert!(nested.unwrap_err().to_string().contains("no compiled binding"));
                assert_eq!(result, -23456, "missing nested binding must not execute retail bytecode");
            }
            // An attached Core-owned frame without a semantic binding cannot run
            // its non-null legacy cursor, even when the referenced script is valid.
            let frame = hp2_core::script_state::allocate(object.cast(), class.cast());
            ptr::addr_of_mut!((*frame).code).write((*function.cast::<UStruct>()).script.data.cast());
            let cursor = ptr::addr_of!((*frame).code).read();
            let state = access.execute_discarded_script_state_step(frame);
            assert!(state.unwrap_err().to_string().contains("no compiled continuation"));
            assert_eq!(
                ptr::addr_of!((*frame).code).read(),
                cursor,
                "rejected state cannot consume its cursor"
            );
            hp2_core::script_state::release(frame);
        }
        owner.shutdown().unwrap();
    }
}
