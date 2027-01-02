//! Internal fault injection; never exposes cache mutation to runtime consumers.
use super::*;
use crate::core_access::{CompiledCallPhase, CoreOptions, CoreOwner, CoreProcessMode, VmObservation};
use crate::name_owner::FindName;
use crate::script_binding::{ScriptFieldDescriptor, ScriptSignature};
use crate::script_call::CallValue;
use hp2_abi::FVector;
use std::{fs, path::PathBuf};

// Independent frozen-retail signature witness, not generated from the layout under test.
const fn field(
    identity: &'static str,
    kind: &'static str,
    offset: usize,
    size: usize,
    flags: u64,
    type_identity: Option<&'static str>,
) -> ScriptFieldDescriptor {
    ScriptFieldDescriptor {
        identity,
        kind,
        offset,
        element_size: size,
        array_dim: 1,
        property_flags: flags,
        bit_mask: 0,
        type_identity,
        inner: None,
        fixed_count: None,
    }
}
static CATALOG: &[ScriptBindingDescriptor] = &[ScriptBindingDescriptor {
    identity: "Core.Object.Vec",
    package_sha256: [
        0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d, 0x86,
        0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
    ],
    body_sha256: [
        0xce, 0x20, 0x4b, 0xb0, 0x64, 0x25, 0x1a, 0x70, 0xba, 0x7b, 0xe1, 0xd6, 0x5f, 0x8b, 0x6e, 0x52, 0xad,
        0x66, 0x04, 0xe9, 0x85, 0x25, 0xd7, 0x03, 0xf2, 0xbe, 0xed, 0xc8, 0x32, 0xc9, 0xc9, 0xb6,
    ],
    signature: ScriptSignature {
        properties_size: 36,
        properties_align: 4,
        parms_size: 24,
        num_parms: 4,
        return_value_offset: 12,
        function_flags: 8195,
        fields: &[
            field("Core.Object.Vec.X", "Core.FloatProperty", 0, 4, 128, None),
            field("Core.Object.Vec.Y", "Core.FloatProperty", 4, 4, 128, None),
            field("Core.Object.Vec.Z", "Core.FloatProperty", 8, 4, 128, None),
            field(
                "Core.Object.Vec.ReturnValue",
                "Core.StructProperty",
                12,
                12,
                1408,
                Some("Core.Object.Vector"),
            ),
            field("Core.Object.Vec.V", "Core.StructProperty", 24, 12, 0, Some("Core.Object.Vector")),
        ],
    },
    receiver_fields: &[],
    body: vec_body,
    entry: local_entry::<36, 4>,
}];
thread_local! {
    static BODY_CALLS: Cell<usize> = const { Cell::new(0) };
    static PRE_CALLS: Cell<usize> = const { Cell::new(0) };
    static ENTERED: Cell<usize> = const { Cell::new(0) };
}
unsafe fn vec_body(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODY_CALLS.set(BODY_CALLS.get() + 1);
    let value = FVector {
        x: call.float(CallValue::Argument(0), 0)?,
        y: call.float(CallValue::Argument(1), 0)?,
        z: call.float(CallValue::Argument(2), 0)?,
    };
    call.set_vector(CallValue::Local(4), 0, value)?;
    call.set_vector(CallValue::Return, 0, call.vector(CallValue::Local(4), 0)?)
}
unsafe fn consume(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<crate::ScriptPreCallDecision> {
    PRE_CALLS.set(PRE_CALLS.get() + 1);
    Ok(crate::ScriptPreCallDecision::Consume)
}
fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    if matches!(
        event,
        VmObservation::FunctionEnter { .. }
            | VmObservation::ScriptCallEnter { .. }
            | VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, .. }
            | VmObservation::CompiledCall { phase: CompiledCallPhase::ScriptCallEnter, .. }
    ) {
        ENTERED.set(ENTERED.get() + 1);
    }
    Ok(())
}
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

#[test]
#[ignore = "requires explicit frozen retail Core.u and isolated HP2_ARTIFACT_DIR"]
fn cached_stale_tokens_fail_before_hooks_or_body() {
    BODY_CALLS.set(0);
    PRE_CALLS.set(0);
    ENTERED.set(0);
    let source = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("stale-binding-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    for (from, to) in [("Core.u", "Core.u"), ("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(source.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    // SAFETY: trusted native Core graph; this custom-catalog fixture still uses
    // frozen authentication rather than the synthetic authority.
    let owner = unsafe {
        CoreOwner::new_for_script_reference(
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
    let name: Vec<u32> = "Core.SimpleCommandlet".chars().map(u32::from).chain([0]).collect();
    // SAFETY: owner-local canonical records; copied retail data and all call storage
    // remain live until shutdown. Only the private owned cache tail is fault-injected.
    unsafe {
        access
            .static_load_class(access.native_class("Commandlet").unwrap(), ptr::null_mut(), &name, 1)
            .unwrap();
        let class = access.native_class("Object").unwrap();
        let function_class = access.native_class("Function").unwrap();
        let function = access
            .find_field(class.cast(), access.intern_str("Vec", FindName::Find).unwrap(), function_class)
            .cast::<UFunction>();
        assert!(!function.is_null());
        let mut field = (*class.cast::<UStruct>()).children.cast::<UField>();
        let other = loop {
            assert!(!field.is_null(), "a distinct canonical function is required");
            if field.cast::<UFunction>() != function
                && access.record_kind(field.cast()).unwrap()
                    == crate::core_class_specs::NativeRecordKind::Function
            {
                break field.cast::<UFunction>();
            }
            field = (*field).next.cast();
        };
        let object =
            access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap();
        let valid = access.compiled_script_binding(function).unwrap().unwrap();
        let wrong_target = ValidatedScriptBinding {
            function: other,
            object_index: (*other.cast::<UObject>()).index,
            ..valid
        };
        assert!(wrong_target.is_current(access, access.reflection_epoch()));
        let pre =
            access.install_script_pre_observer("stale-cache-must-not-consume", &[function], consume).unwrap();
        access.set_vm_observer(Some(observe));
        for bad in [
            ValidatedScriptBinding { metadata_epoch: valid.metadata_epoch.wrapping_sub(1), ..valid },
            ValidatedScriptBinding { object_index: (*other.cast::<UObject>()).index, ..valid },
            wrong_target,
        ] {
            for nested in [false, true] {
                OwnedFunctionRecord::cache_compiled(
                    function.cast(),
                    CachedScriptBinding {
                        metadata_epoch: access.reflection_epoch(),
                        catalog_epoch: access.script_runtime().catalog_epoch.get(),
                        binding: Some(bad),
                    },
                );
                let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 7, 8, 9];
                let before = parameters;
                let mut result = [11_u32, 12, 13];
                let storage = CallStorage { address: parameters.as_mut_ptr().cast(), len: 24 };
                let execution = if nested {
                    let mut call = NativeCall::new(
                        &CATALOG[0].signature,
                        storage,
                        Some(CallStorage { address: result.as_mut_ptr().cast(), len: 12 }),
                        &[true; 3],
                        &[],
                    )
                    .unwrap();
                    access.execute_script_function(object, function, &mut call)
                } else {
                    access.execute_event(object, function, storage.address.cast(), result.as_mut_ptr().cast())
                };
                assert!(execution.unwrap_err().to_string().contains("compiled function binding is stale"));
                assert_eq!(parameters, before);
                assert_eq!(result, [11, 12, 13]);
                assert_eq!((PRE_CALLS.get(), BODY_CALLS.get(), ENTERED.get()), (0, 0, 0));
            }
        }
        drop(pre);
        OwnedFunctionRecord::cache_compiled(
            function.cast(),
            CachedScriptBinding {
                metadata_epoch: access.reflection_epoch(),
                catalog_epoch: access.script_runtime().catalog_epoch.get(),
                binding: Some(valid),
            },
        );
        let mut parameters = [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits(), 7, 8, 9];
        let mut result = [11_u32, 12, 13];
        access
            .execute_event(object, function, parameters.as_mut_ptr().cast(), result.as_mut_ptr().cast())
            .unwrap();
        assert_eq!(result, [1.0_f32.to_bits(), 2.0_f32.to_bits(), 3.0_f32.to_bits()]);
        assert_eq!(BODY_CALLS.get(), 1);
        assert_eq!(PRE_CALLS.get(), 0);
        access.set_vm_observer(None);
    }
    owner.shutdown().unwrap();
}

#[path = "script_runtime_binding_lifetime_tests.rs"]
mod lifetime_tests;

#[path = "script_runtime_frozen_lifetime_tests.rs"]
mod frozen_lifetime_tests;
