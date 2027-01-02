//! Frozen-origin authority across real function retirement and slot reuse.
use super::*;
use hp2_abi::engine::generated::{UField, UStruct};

fn frozen_owner(root: &std::path::Path) -> CoreOwner {
    // SAFETY: no extra native declarations/context; this controlled fixture keeps
    // its instrumented catalog separate while retaining frozen package/node checks.
    let owner = unsafe {
        CoreOwner::new_for_script_reference(
            CoreOptions {
                content_profile: None,
                data_root: root.to_path_buf(),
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
    access.install_compiled_scripts(CATALOG).unwrap();
    owner
}

unsafe fn load_vec(access: CoreAccess<'_>) -> (*mut UFunction, *mut UObject) {
    let name: Vec<u32> = "Core.SimpleCommandlet".chars().map(u32::from).chain([0]).collect();
    unsafe {
        access
            .static_load_class(access.native_class("Commandlet").unwrap(), ptr::null_mut(), &name, 1)
            .unwrap();
        let class = access.native_class("Object").unwrap();
        let function = access
            .find_field(
                class.cast(),
                access.intern_str("Vec", FindName::Find).unwrap(),
                access.native_class("Function").unwrap(),
            )
            .cast::<UFunction>();
        assert!(!function.is_null());
        let receiver = access
            .construct_object(
                access.native_class("TextBuffer").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap();
        (function, receiver)
    }
}

unsafe fn call_vec(access: CoreAccess<'_>, function: *mut UFunction, receiver: *mut UObject) {
    let mut parameters = [1.25_f32.to_bits(), 2.5_f32.to_bits(), 3.75_f32.to_bits(), 0, 0, 0];
    let mut result = FVector { x: 0.0, y: 0.0, z: 0.0 };
    unsafe {
        access
            .execute_event(receiver, function, parameters.as_mut_ptr().cast(), (&raw mut result).cast())
            .unwrap();
    }
    assert_eq!([result.x, result.y, result.z], [1.25, 2.5, 3.75]);
}

#[test]
#[ignore = "requires explicit frozen retail Core.u and isolated HP2_ARTIFACT_DIR"]
fn frozen_function_retirement_does_not_authorize_recycled_slot() {
    BODY_CALLS.set(0);
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("frozen-lifetime-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    for (from, to) in [("Core.u", "Core.u"), ("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(source.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let owner = frozen_owner(&root);
    let access = owner.access();
    // SAFETY: all metadata and receivers belong to this live owner. The retired
    // function is removed from its class before teardown, its children are freed
    // before their outer, and no retired pointer is used after the final free.
    unsafe {
        let (function, receiver) = load_vec(access);
        call_vec(access, function, receiver);
        assert_eq!(BODY_CALLS.get(), 1);
        assert!(OwnedFunctionRecord::compiled(function.cast()).unwrap().is_some());
        assert!(access.script_object_origin(function.cast()).unwrap().frozen_export().is_some());
        assert!(!(*function.cast::<UObject>())._linker.is_null());
        access.unlink_object(function.cast()).unwrap();
        assert!((*function.cast::<UObject>())._linker.is_null());
        call_vec(access, function, receiver);
        assert_eq!(BODY_CALLS.get(), 2, "detached immutable origin remains authoritative");

        let class = access.native_class("Object").unwrap();
        let function_class = access.native_class("Function").unwrap();
        let retired_index = (*function.cast::<UObject>()).index;
        let mut children = Vec::new();
        let mut child = (*function.cast::<UStruct>()).children.cast::<UField>();
        while !child.is_null() {
            children.push(child.cast::<UObject>());
            child = (*child).next.cast();
        }
        let mut link = ptr::addr_of_mut!((*class.cast::<UStruct>()).children);
        while *link != function.cast() {
            assert!(!(*link).is_null(), "loaded function belongs to its declaring class");
            link = ptr::addr_of_mut!((*(*link).cast::<UField>()).next);
        }
        *link = (*function.cast::<UField>()).next;
        (*function.cast::<UField>()).next = ptr::null_mut();
        access.destroy_slot(retired_index).unwrap();
        assert!(
            OwnedFunctionRecord::compiled(function.cast()).is_err(),
            "Destroy retires the actual binding"
        );
        for child in children {
            let index = (*child).index;
            access.destroy_slot(index).unwrap();
            access.free_slot(index).unwrap();
        }
        (*function.cast::<UStruct>()).children = ptr::null_mut();
        access.free_slot(retired_index).unwrap();
        assert!(access.object_at(retired_index).is_null());

        let name = access.intern_str("FrozenLifetimeReplacement", FindName::Add).unwrap();
        let boundary = match access.construct_object(function_class, class.cast(), name, 4, ptr::null_mut()) {
            Ok(replacement) => {
                assert!(!replacement.is_null());
                assert_eq!((*replacement).index, retired_index, "actual canonical slot reuse");
                assert!(access.script_object_origin(replacement).unwrap().frozen_export().is_none());
                assert!(OwnedFunctionRecord::compiled(replacement.cast()).unwrap().is_none());
                let mut parameters = [0_u32; 6];
                let mut result = [11_u32, 12, 13];
                let error = access
                    .execute_event(
                        receiver,
                        replacement.cast(),
                        parameters.as_mut_ptr().cast(),
                        result.as_mut_ptr().cast(),
                    )
                    .unwrap_err();
                assert!(error.to_string().contains("no frozen executable-package provenance"), "{error}");
                assert_eq!(result, [11, 12, 13]);
                assert_eq!(BODY_CALLS.get(), 2, "retired compiled body cannot execute for replacement");
                "canonical_slot_reuse_rejected_at_call"
            }
            Err(error) => {
                assert!(error.to_string().contains("no frozen executable-package provenance"), "{error}");
                assert!(
                    access.find_object(function_class, class.cast(), name, true).is_null(),
                    "rejected construction must not publish the replacement"
                );
                assert!(
                    access.object_at(retired_index).is_null(),
                    "rejected construction did not reuse the retired slot"
                );
                assert_eq!(BODY_CALLS.get(), 2);
                "construction_rejected_before_publication"
            }
        };
        fs::write(root.join("retirement-observation.json"), format!(
            "{{\"retired_index\":{retired_index},\"observed_boundary\":\"{boundary}\",\"retired_body_calls\":{}}}\n",
            BODY_CALLS.get())).unwrap();
    }
    owner.shutdown().unwrap();

    // A new production owner reloads the original package rather than relying on
    // the retired record or a manually restored cache/provenance token.
    let owner = frozen_owner(&root);
    unsafe {
        let (function, receiver) = load_vec(owner.access());
        call_vec(owner.access(), function, receiver);
    }
    assert_eq!(BODY_CALLS.get(), 3, "fresh authenticated package remains usable");
    owner.shutdown().unwrap();
}
