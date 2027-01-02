//! Actual owned-function teardown and slot reuse, not stale-token injection.
use super::*;
use crate::array_storage::{self, Hp2ArraySlots};
use hp2_abi::engine::generated::{self, TArrayRaw, UField, UProperty, UStruct};

#[test]
#[ignore = "requires explicit retail Core.u and isolated artifacts; synthetic replacement uses fixture authoring policy"]
fn owned_function_teardown_and_slot_reuse_do_not_retain_compiled_body() {
    BODY_CALLS.set(0);
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("binding-lifetime-{}", std::process::id()));
    assert!(!root.exists(), "fixture root must be fresh");
    fs::create_dir_all(root.join("System")).unwrap();
    for (from, to) in [("Core.u", "Core.u"), ("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(source.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    // SAFETY: only exact copied Core and the explicitly authored replacement below
    // execute. This synthetic lifetime witness does not establish frozen-profile admission.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.clone(),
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
    let commandlet: Vec<u32> = "Core.SimpleCommandlet".chars().map(u32::from).chain([0]).collect();
    // SAFETY: canonical owner-local metadata is detached from its field list before
    // destruction. Each child's outer remains allocated until its own teardown;
    // no retired function pointer is dereferenced after free_slot.
    unsafe {
        access
            .static_load_class(access.native_class("Commandlet").unwrap(), ptr::null_mut(), &commandlet, 1)
            .unwrap();
        let class = access.native_class("Object").unwrap();
        let function_class = access.native_class("Function").unwrap();
        let function = access
            .find_field(class.cast(), access.intern_str("Vec", FindName::Find).unwrap(), function_class)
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
        let mut parameters = [1.25_f32.to_bits(), 2.5_f32.to_bits(), 3.75_f32.to_bits(), 0, 0, 0];
        let mut result = FVector { x: 0.0, y: 0.0, z: 0.0 };
        access
            .execute_event(receiver, function, parameters.as_mut_ptr().cast(), (&raw mut result).cast())
            .unwrap();
        assert_eq!([result.x, result.y, result.z], [1.25, 2.5, 3.75]);
        assert_eq!(BODY_CALLS.get(), 1, "original compiled body executed");
        assert!(
            OwnedFunctionRecord::compiled(function.cast()).unwrap().is_some(),
            "warm actual owned binding"
        );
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
            "virtual Destroy retires binding metadata"
        );
        for child in children {
            let index = (*child).index;
            access.destroy_slot(index).unwrap();
            access.free_slot(index).unwrap();
        }
        (*function.cast::<UStruct>()).children = ptr::null_mut();
        access.free_slot(retired_index).unwrap();
        assert!(access.object_at(retired_index).is_null(), "retired allocation removed");

        let replacement = access
            .construct_object(
                function_class,
                class.cast(),
                access.intern_str("BindingLifetimeReplacement", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        assert_eq!(
            (*replacement.cast::<UObject>()).index,
            retired_index,
            "exercise actual recycled function slot"
        );
        let property = access
            .construct_object(
                access.native_class("IntProperty").unwrap(),
                replacement.cast(),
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
        (*replacement).function_flags = 2;
        (*replacement).num_parms = 1;
        (*replacement).parms_size = 4;
        (*replacement).return_value_offset = 0;
        (*replacement.cast::<UStruct>()).properties_size = 4;
        (*replacement.cast::<UStruct>()).properties_align = 4;
        (*replacement.cast::<UStruct>()).children = property.cast();
        (*replacement.cast::<UField>()).next = (*class.cast::<UStruct>()).children;
        (*class.cast::<UStruct>()).children = replacement.cast();
        let mut code = vec![crate::expression_archive::token::RETURN, generated::EX_IntConst as u8];
        code.extend(77_i32.to_le_bytes());
        code.extend([crate::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let script = ptr::addr_of_mut!((*replacement.cast::<UStruct>()).script).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*script).data,
                num: &raw mut (*script).num,
                max: &raw mut (*script).max,
            },
            code.len() as i32,
            1,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast(), code.len());
        let mut replacement_parameters = [0_i32];
        let mut replacement_result = -1_i32;
        access
            .execute_event(
                receiver,
                replacement,
                replacement_parameters.as_mut_ptr().cast(),
                (&raw mut replacement_result).cast(),
            )
            .unwrap();
        assert_eq!(
            replacement_result, 77,
            "new VM body, signature and result replace the retired compiled function"
        );
        assert_eq!(BODY_CALLS.get(), 1, "recycled slot never reuses old compiled body");
    }
    owner.shutdown().unwrap();
}
