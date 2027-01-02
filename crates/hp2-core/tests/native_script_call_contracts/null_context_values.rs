//! Native-width results of expressions skipped by the real null-context VM path.
use super::*;
use hp2_abi::engine::generated::{UArrayProperty, UClassProperty, UObjectProperty, UStructProperty};

thread_local! { static SKIPPED_CALLS: Cell<usize> = const { Cell::new(0) }; }

unsafe fn skipped(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    SKIPPED_CALLS.set(SKIPPED_CALLS.get() + 1);
    Ok(ScriptPreCallDecision::Continue)
}

// Restore the canonical class's child chain even if an assertion unwinds.
struct Children(*mut UStruct, *mut std::ffi::c_void);
impl Drop for Children {
    fn drop(&mut self) {
        unsafe {
            (*self.0).children = self.1;
        }
    }
}

unsafe fn property(
    access: CoreAccess<'_>,
    outer: *mut UObject,
    name: &str,
    kind: &str,
    size: usize,
    dim: i32,
) -> *mut UProperty {
    let p = unsafe {
        access
            .construct_object(
                access.native_class(kind).unwrap(),
                outer,
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>()
    };
    unsafe {
        (*p).array_dim = dim;
        (*p).element_size = size as i32;
        (*p).offset = 0;
    }
    p
}

fn field(op: u8, object: *mut UObject) -> Vec<u8> {
    let mut bytes = vec![op];
    bytes.extend(unsafe { (*object).index }.to_le_bytes());
    bytes
}

fn call(op: u8, operand: i32, argument: &[u8]) -> Vec<u8> {
    let mut bytes = vec![op];
    bytes.extend(operand.to_le_bytes());
    bytes.extend(argument);
    bytes.push(generated::EX_EndFunctionParms as u8);
    bytes
}

unsafe fn run(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    context: u8,
    receiver: &[u8],
    body: &[u8],
    wire: u8,
    width: usize,
    label: &str,
) {
    let mut code = vec![hp2_core::expression_archive::token::RETURN, context];
    code.extend(receiver);
    code.extend(u16::try_from(body.len()).unwrap().to_le_bytes());
    code.push(wire);
    code.extend(body);
    code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let mut scripts = Scripts(vec![(function, code)]);
    let bytes = &mut scripts.0[0].1;
    unsafe {
        (*function.cast::<UStruct>()).script =
            TArrayRaw { data: bytes.as_mut_ptr().cast(), num: bytes.len() as i32, max: bytes.len() as i32 };
    }
    let mut result = [0xa5_u8; 96];
    SKIPPED_CALLS.set(0);
    unsafe {
        access.execute_event(object, function, ptr::null_mut(), result.as_mut_ptr().add(8).cast()).unwrap();
    }
    assert!(result[..8].iter().all(|b| *b == 0xa5), "{label}: leading canary");
    assert!(
        result[8..8 + width].iter().all(|b| *b == 0),
        "{label}: incomplete clear: {:?}",
        &result[8..8 + width]
    );
    assert!(result[8 + width..].iter().all(|b| *b == 0xa5), "{label}: trailing canary");
    assert_eq!(SKIPPED_CALLS.get(), 0, "{label}: skipped call executed");
    drop(scripts);
}

#[test]
fn null_context_infers_calls_arrays_and_nested_receivers() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("null-context-values-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let owner = owner(&root);
    let access = owner.access();
    // SAFETY: all temporary records belong to this owner; scripts and class links
    // are restored before the owner is shut down. Result bytes are never dropped as values.
    unsafe {
        let class = access.native_class("Object").unwrap();
        let object = access
            .construct_object(
                class,
                access.transient_package(),
                access.intern_str("ContextValuesObject", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let probe = access
            .construct_object(
                access.native_class("Function").unwrap(),
                class.cast(),
                access.intern_str("ContextValuesProbe", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        (*probe).function_flags = 0;
        (*probe).parms_size = 0;
        (*probe).return_value_offset = u16::MAX;
        (*probe.cast::<UStruct>()).properties_size = 16;
        (*probe.cast::<UStruct>()).properties_align = 8;
        let children = (*class.cast::<UStruct>()).children;
        let restore = Children(class.cast(), children);
        let mut functions = Vec::new();
        for (name, kind, width) in [
            ("ContextObjectResult", "ObjectProperty", std::mem::size_of::<*mut UObject>()),
            ("ContextStringResult", "StrProperty", std::mem::size_of::<TArrayRaw>()),
        ] {
            let f = access
                .construct_object(
                    access.native_class("Function").unwrap(),
                    class.cast(),
                    access.intern_str(name, FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UFunction>();
            let result = property(access, f.cast(), "ReturnValue", kind, width, 1);
            (*result).property_flags = 0x480;
            let argument = property(
                access,
                f.cast(),
                "Argument",
                if kind == "ObjectProperty" { "BoolProperty" } else { "ObjectProperty" },
                if kind == "ObjectProperty" { 4 } else { std::mem::size_of::<*mut UObject>() },
                1,
            );
            (*argument).property_flags = 0x80;
            if kind == "ObjectProperty" {
                (*result.cast::<UObjectProperty>()).property_class = class.cast();
            } else {
                (*argument.cast::<UObjectProperty>()).property_class = class.cast();
            }
            (*argument.cast::<UField>()).next = result.cast();
            (*f.cast::<UStruct>()).children = argument.cast();
            (*f.cast::<UStruct>()).property_link = result.cast();
            (*f.cast::<UField>()).next = (*class.cast::<UStruct>()).children;
            (*class.cast::<UStruct>()).children = f.cast();
            functions.push(f);
        }
        let guard = access.install_script_pre_observer("context-skipped", &functions, skipped).unwrap();
        let class_receiver = property(
            access,
            probe.cast(),
            "NullClass",
            "ClassProperty",
            std::mem::size_of::<*mut UObject>(),
            1,
        );
        (*class_receiver.cast::<UObjectProperty>()).property_class =
            access.native_class("Class").unwrap().cast();
        (*class_receiver.cast::<UClassProperty>()).meta_class = class.cast();
        let no_object = [generated::EX_NoObject as u8];
        let class_expr = field(generated::EX_LocalVariable as u8, class_receiver.cast());
        let bool_property = property(access, probe.cast(), "BoolOperand", "BoolProperty", 4, 1);
        let mut bool_arg = vec![generated::EX_BoolVariable as u8];
        bool_arg.extend(field(generated::EX_LocalVariable as u8, bool_property.cast()));
        let side_effect_arg = call(
            generated::EX_FinalFunction as u8,
            (*functions[0].cast::<UObject>()).index,
            &[generated::EX_False as u8],
        );
        let mut bool_side_effect = vec![114_u8];
        bool_side_effect.extend(&side_effect_arg);
        bool_side_effect.push(generated::EX_NoObject as u8);
        bool_side_effect.push(generated::EX_EndFunctionParms as u8);
        for (context, receiver) in [
            (generated::EX_Context as u8, &no_object[..]),
            (generated::EX_ClassContext as u8, &class_expr[..]),
        ] {
            for (f, width, wire) in [
                (functions[0], std::mem::size_of::<*mut UObject>(), 4),
                (functions[1], std::mem::size_of::<TArrayRaw>(), 12),
            ] {
                for op in [
                    generated::EX_FinalFunction as u8,
                    generated::EX_VirtualFunction as u8,
                    generated::EX_GlobalFunction as u8,
                ] {
                    let operand = if op == generated::EX_FinalFunction as u8 {
                        (*f.cast::<UObject>()).index
                    } else {
                        i32::from_ne_bytes((*f.cast::<UObject>()).name)
                    };
                    let argument = if f == functions[0] { &bool_side_effect } else { &side_effect_arg };
                    let body = call(op, operand, argument);
                    run(access, object, probe, context, receiver, &body, wire, width, "function return");
                }
            }
            // The inner receiver call contains a runtime BoolVariable operand. Its
            // complete archive scan must land on the inner context header.
            let receiver_call =
                call(generated::EX_FinalFunction as u8, (*functions[0].cast::<UObject>()).index, &bool_arg);
            let inner_call = call(
                generated::EX_VirtualFunction as u8,
                i32::from_ne_bytes((*functions[1].cast::<UObject>()).name),
                &side_effect_arg,
            );
            let mut nested = vec![generated::EX_Context as u8];
            nested.extend(receiver_call);
            nested.extend((inner_call.len() as u16).to_le_bytes());
            nested.push(12);
            nested.extend(inner_call);
            run(
                access,
                object,
                probe,
                context,
                receiver,
                &nested,
                12,
                std::mem::size_of::<TArrayRaw>(),
                "nested relative receiver",
            );
            // Core's canonical indexed Object comparison returns bool, not an Engine Spawn object.
            let native = [
                114_u8,
                generated::EX_NoObject as u8,
                generated::EX_NoObject as u8,
                generated::EX_EndFunctionParms as u8,
            ];
            run(access, object, probe, context, receiver, &native, 4, 4, "canonical indexed bool native");
        }
        // After skipping a call including its nested argument, execution must
        // resume at the next statement rather than inside an operand.
        let destination = property(access, probe.cast(), "CursorDestination", "IntProperty", 4, 1);
        (*destination).offset = 8;
        let mut cursor_code = vec![generated::EX_Let as u8];
        cursor_code.extend(field(generated::EX_LocalVariable as u8, destination.cast()));
        cursor_code.extend([generated::EX_Context as u8, generated::EX_NoObject as u8]);
        cursor_code.extend((bool_side_effect.len() as u16).to_le_bytes());
        cursor_code.push(4);
        cursor_code.extend(&bool_side_effect);
        cursor_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8]);
        cursor_code.extend(73_i32.to_le_bytes());
        cursor_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut scripts = Scripts(vec![(probe, cursor_code)]);
        let bytes = &mut scripts.0[0].1;
        (*probe.cast::<UStruct>()).script =
            TArrayRaw { data: bytes.as_mut_ptr().cast(), num: bytes.len() as i32, max: bytes.len() as i32 };
        let mut cursor_result = -1_i32;
        SKIPPED_CALLS.set(0);
        access.execute_event(object, probe, ptr::null_mut(), (&raw mut cursor_result).cast()).unwrap();
        assert_eq!(cursor_result, 73, "skipped call must resume at the next statement");
        assert_eq!(SKIPPED_CALLS.get(), 0, "skipped argument must not execute");
        drop(scripts);
        let fixed = property(
            access,
            probe.cast(),
            "FixedObjects",
            "ObjectProperty",
            std::mem::size_of::<*mut UObject>(),
            3,
        );
        (*fixed.cast::<UObjectProperty>()).property_class = class.cast();
        let dynamic = property(
            access,
            probe.cast(),
            "DynamicObjects",
            "ArrayProperty",
            std::mem::size_of::<TArrayRaw>(),
            1,
        );
        let inner = property(
            access,
            dynamic.cast(),
            "Inner",
            "ObjectProperty",
            std::mem::size_of::<*mut UObject>(),
            1,
        );
        (*inner.cast::<UObjectProperty>()).property_class = class.cast();
        (*dynamic.cast::<UArrayProperty>()).inner = inner.cast();
        let structure = access
            .construct_object(
                access.native_class("Struct").unwrap(),
                access.transient_package(),
                access.intern_str("ObjectBearingContextStruct", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let member = property(
            access,
            structure.cast(),
            "ObjectMember",
            "ObjectProperty",
            std::mem::size_of::<*mut UObject>(),
            1,
        );
        (*member.cast::<UObjectProperty>()).property_class = class.cast();
        (*structure).children = member.cast();
        (*structure).properties_size = 16;
        (*structure).properties_align = 8;
        let struct_property = property(access, probe.cast(), "StructValue", "StructProperty", 16, 1);
        (*struct_property.cast::<UStructProperty>()).r#struct = structure.cast();
        for (op, p) in
            [(generated::EX_ArrayElement as u8, fixed), (generated::EX_DynArrayElement as u8, dynamic)]
        {
            let mut body = vec![op, generated::EX_IntZero as u8];
            body.extend(field(generated::EX_LocalVariable as u8, p.cast()));
            run(
                access,
                object,
                probe,
                generated::EX_Context as u8,
                &no_object,
                &body,
                4,
                std::mem::size_of::<*mut UObject>(),
                "array element",
            );
        }
        let struct_body = field(generated::EX_LocalVariable as u8, struct_property.cast());
        run(
            access,
            object,
            probe,
            generated::EX_Context as u8,
            &no_object,
            &struct_body,
            12,
            16,
            "object-bearing struct",
        );
        drop(guard);
        drop(restore);
    }
    owner.shutdown().unwrap();
}
