//! Saved-package fixed object-array roots across both mixed call directions.
use super::*;
use hp2_core::core_access::RuntimeError;

static ARRAY_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static HOP_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static CHECK_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static ARRAY_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
static HOP_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static HOP: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static CHECK: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static HOP_SIG: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static CHECK_SIG: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static TARGET_INDEX: Cell<i32> = const { Cell::new(-1) };
    static TARGET: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static SENTINEL: Cell<i32> = const { Cell::new(-1) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static COLLECTED: Cell<usize> = const { Cell::new(0) };
    static EFFECTS: Cell<usize> = const { Cell::new(0) };
    static NATIVE: Cell<usize> = const { Cell::new(0) };
}

fn element(code: &mut Vec<u8>, p: *mut UProperty) {
    code.extend([generated::EX_ArrayElement as u8, generated::EX_IntOne as u8]);
    operand(code, generated::EX_LocalVariable as u8, p.cast());
}
fn invoke(code: &mut Vec<u8>, f: *mut UFunction) {
    operand(code, generated::EX_FinalFunction as u8, f.cast());
    code.push(generated::EX_EndFunctionParms as u8);
}
fn save(root: &Path) -> [[u8; 32]; 2] {
    let owner = owner(root);
    let access = owner.access();
    // SAFETY: all metadata belongs to the source owner until package serialization finishes.
    let package = unsafe {
        access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedArrayGc", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    };
    let suite = unsafe {
        access
            .construct_object(
                access.native_class("State").unwrap(),
                package,
                access.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UStruct>();
    let array = unsafe { function(access, suite, "Array") };
    let hop = unsafe { function(access, suite, "Hop") };
    let check = unsafe { function(access, suite, "Check") };
    let w = size_of::<*mut UObject>();
    let input = unsafe { property(access, array.cast(), "Input", 0, 0x80) };
    let result = unsafe { property(access, array.cast(), "ReturnValue", w, 0x480) };
    let local = unsafe { property(access, array.cast(), "Objects", 2 * w, 0) };
    unsafe {
        (*local).array_dim = 2;
        (*suite).properties_align = 4;
        (*suite).children = array.cast();
        (*array.cast::<UField>()).next = hop.cast();
        (*hop.cast::<UField>()).next = check.cast();
        (*array.cast::<UStruct>()).children = input.cast();
        (*input.cast::<UField>()).next = result.cast();
        (*result.cast::<UField>()).next = local.cast();
        (*array.cast::<UStruct>()).properties_size = (4 * w) as i32;
        (*array).num_parms = 2;
        (*array).parms_size = (2 * w) as u16;
        (*array).return_value_offset = w as u16;
    }
    let mut array_code = vec![generated::EX_Let as u8];
    element(&mut array_code, local);
    operand(&mut array_code, generated::EX_LocalVariable as u8, input.cast());
    array_code.push(generated::EX_Let as u8);
    operand(&mut array_code, generated::EX_LocalVariable as u8, input.cast());
    array_code.push(generated::EX_NoObject as u8);
    invoke(&mut array_code, hop);
    array_code.push(hp2_core::expression_archive::token::RETURN);
    element(&mut array_code, local);
    array_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let mut hop_code = Vec::new();
    invoke(&mut hop_code, check);
    hop_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let hashes = [hash(&array_code), hash(&hop_code)];
    fs::write(root.join("array-source-bytecode.bin"), &array_code).unwrap();
    fs::write(root.join("hop-source-bytecode.bin"), &hop_code).unwrap();
    let mut scripts = Scripts(vec![
        (array, array_code),
        (hop, hop_code),
        (check, vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
    ]);
    for (f, code) in &mut scripts.0 {
        unsafe {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
    }
    assert!(
        unsafe { access.save_package(package, suite.cast(), 4, &root.join("System/SavedArrayGc.u"), None) }
            .unwrap()
    );
    drop(scripts);
    owner.shutdown().unwrap();
    hashes
}
fn load_function(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    let f = unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("SavedArrayGc.Suite.{name}")),
                1,
            )
            .unwrap()
    }
    .cast::<UFunction>();
    assert!(!f.is_null(), "missing array fixture {name}");
    f
}
fn signature(
    access: CoreAccess<'_>,
    f: *mut UFunction,
    name: &str,
    fields: &'static OnceLock<Vec<ScriptFieldDescriptor>>,
) -> ScriptSignature {
    let identity = unsafe { script_binding::function_identity(access, f).unwrap() };
    assert_eq!(identity, format!("SavedArrayGc.Suite.{name}"));
    let mut found = Vec::new();
    let mut p = unsafe { (*f.cast::<UStruct>()).children }.cast::<UProperty>();
    while !p.is_null() {
        let n: String = access
            .name_text(i32::from_ne_bytes(unsafe { (*p.cast::<UObject>()).name }))
            .unwrap()
            .into_iter()
            .map(|c| char::from_u32(c).unwrap())
            .collect();
        let id = match n.as_str() {
            "Input" => "SavedArrayGc.Suite.Array.Input",
            "ReturnValue" => "SavedArrayGc.Suite.Array.ReturnValue",
            "Objects" => "SavedArrayGc.Suite.Array.Objects",
            _ => panic!("unexpected field {n}"),
        };
        found.push(unsafe {
            ScriptFieldDescriptor {
                identity: id,
                kind: "Core.ObjectProperty",
                offset: (*p).offset as usize,
                element_size: (*p).element_size as usize,
                array_dim: (*p).array_dim as usize,
                property_flags: (*p).property_flags.into(),
                bit_mask: 0,
                type_identity: Some("Core.Object"),
                inner: None,
                fixed_count: None,
            }
        });
        p = unsafe { (*p.cast::<UField>()).next.cast() };
    }
    if let Some(existing) = fields.get() {
        assert_eq!(*existing, found);
    }
    let fields = fields.get_or_init(|| found);
    unsafe {
        ScriptSignature {
            properties_size: (*f.cast::<UStruct>()).properties_size as usize,
            properties_align: (*f.cast::<UStruct>()).properties_align as usize,
            parms_size: (*f).parms_size,
            num_parms: (*f).num_parms,
            return_value_offset: (*f).return_value_offset,
            function_flags: (*f).function_flags,
            fields,
        }
    }
}
unsafe fn array_body(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    let index = call.signature().fields.iter().position(|f| f.identity.ends_with(".Objects")).unwrap();
    let value = call.object(CallValue::Argument(0), 0)?;
    unsafe {
        call.set_object(CallValue::Local(index), 1, value)?;
        call.set_object(CallValue::Argument(0), 0, ptr::null_mut())?;
    }
    let sig = HOP_SIG.get().unwrap();
    let mut nested =
        unsafe { NativeCall::new(&sig, CallStorage { address: ptr::null_mut(), len: 0 }, None, &[], &[]) }?;
    unsafe {
        access.execute_script_function(receiver, HOP.get(), &mut nested)?;
    }
    let value = call.object(CallValue::Local(index), 1)?;
    assert_eq!(value, TARGET.get());
    assert_eq!(access.object_at(TARGET_INDEX.get()), value);
    EFFECTS.set(EFFECTS.get() + 1);
    unsafe { call.set_object(CallValue::Return, 0, value) }
}
unsafe fn hop_body(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    let sig = CHECK_SIG.get().unwrap();
    let mut nested =
        unsafe { NativeCall::new(&sig, CallStorage { address: ptr::null_mut(), len: 0 }, None, &[], &[]) }?;
    unsafe { access.execute_script_function(receiver, CHECK.get(), &mut nested) }
}
unsafe fn checkpoint(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    access.collect_garbage(0, 0, &|_| Ok(()))?;
    COLLECTED.set(COLLECTED.get() + 1);
    assert_eq!(access.object_at(TARGET_INDEX.get()), TARGET.get(), "array element is the remaining root");
    assert!(access.object_at(SENTINEL.get()).is_null(), "unrooted sentinel collected");
    if FAIL.get() {
        return Err(RuntimeError::new("array checkpoint injected error"));
    }
    Ok(ScriptPreCallDecision::Continue)
}
#[test]
fn fixed_object_array_local_survives_both_mixed_directions_and_unwinds() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("saved-array-gc-contract-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture directory required");
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedArrayGc.u")).unwrap());
    for native_array in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let array = load_function(access, "Array");
        let hop = load_function(access, "Hop");
        let check = load_function(access, "Check");
        let a = signature(access, array, "Array", &ARRAY_FIELDS);
        let h = signature(access, hop, "Hop", &HOP_FIELDS);
        let c = signature(access, check, "Check", &CHECK_FIELDS);
        assert_eq!((a.properties_size, a.properties_align), (4 * size_of::<*mut UObject>(), 4));
        assert_eq!((h.properties_size, h.properties_align), (0, 4));
        HOP.set(hop);
        CHECK.set(check);
        HOP_SIG.set(Some(h));
        CHECK_SIG.set(Some(c));
        let descriptor = if native_array {
            ScriptBindingDescriptor {
                identity: "SavedArrayGc.Suite.Array",
                package_sha256: package_sha,
                body_sha256: hashes[0],
                signature: a,
                receiver_fields: &[],
                body: array_body,
                entry: hp2_core::script_runtime::local_entry::<32, 4>,
            }
        } else {
            ScriptBindingDescriptor {
                identity: "SavedArrayGc.Suite.Hop",
                package_sha256: package_sha,
                body_sha256: hashes[1],
                signature: h,
                receiver_fields: &[],
                body: hop_body,
                entry: hp2_core::script_runtime::local_entry::<0, 4>,
            }
        };
        let catalog = if native_array {
            ARRAY_CATALOG.get_or_init(|| [descriptor])
        } else {
            HOP_CATALOG.get_or_init(|| [descriptor])
        };
        access.install_compiled_scripts(catalog).unwrap();
        for f in [array, hop, check] {
            unsafe {
                access.add_root(f.cast());
            }
        }
        let receiver = unsafe {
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
            access.add_root(receiver);
        }
        let guard = unsafe {
            access.install_script_pre_observer("array-gc-checkpoint", &[check], checkpoint).unwrap()
        };
        for fail in [false, true] {
            let target = unsafe {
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
            TARGET.set(target);
            TARGET_INDEX.set(unsafe { (*target).index });
            SENTINEL.set(unsafe { (*sentinel).index });
            FAIL.set(fail);
            COLLECTED.set(0);
            EFFECTS.set(0);
            NATIVE.set(0);
            let mut params = [target, ptr::null_mut()];
            let mut result = ptr::null_mut::<UObject>();
            let mut call = unsafe {
                NativeCall::new(
                    &a,
                    CallStorage { address: params.as_mut_ptr().cast(), len: 2 * size_of::<*mut UObject>() },
                    Some(CallStorage { address: (&raw mut result).cast(), len: size_of::<*mut UObject>() }),
                    &[true],
                    &[],
                )
            }
            .unwrap();
            let outcome = unsafe { access.execute_script_function(receiver, array, &mut call) };
            assert_eq!(outcome.is_err(), fail);
            assert_eq!(COLLECTED.get(), 1);
            assert_eq!(NATIVE.get(), 1);
            if !fail {
                assert_eq!(result, target, "VM/native array element was used after collection");
            }
            if native_array && !fail {
                assert_eq!(EFFECTS.get(), 1);
            }
            result = ptr::null_mut();
            let _ = result;
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            assert!(
                access.object_at(TARGET_INDEX.get()).is_null(),
                "last array root exited, including error unwinding"
            );
        }
        drop(guard);
        access.remove_root(receiver);
        for f in [array, hop, check] {
            access.remove_root(f.cast());
        }
        HOP.set(ptr::null_mut());
        CHECK.set(ptr::null_mut());
        HOP_SIG.set(None);
        CHECK_SIG.set(None);
        owner.shutdown().unwrap();
    }
}

static DYN_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static DYN_INNER: OnceLock<ScriptFieldDescriptor> = OnceLock::new();
static DYN_HOP_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static DYN_CHECK_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static DYN_ARRAY_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
static DYN_HOP_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static DYN_PROPERTY: Cell<*mut UProperty> = const { Cell::new(ptr::null_mut()) };
}

fn dynamic_element(code: &mut Vec<u8>, p: *mut UProperty) {
    code.extend([generated::EX_DynArrayElement as u8, generated::EX_IntOne as u8]);
    operand(code, generated::EX_LocalVariable as u8, p.cast());
}

fn save_dynamic(root: &Path) -> [[u8; 32]; 2] {
    let owner = owner(root);
    let access = owner.access();
    // SAFETY: the canonical package and its referenced metadata live through saving.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedDynamicGc", FindName::Add).unwrap(),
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
        let array = function(access, suite, "Array");
        let hop = function(access, suite, "Hop");
        let check = function(access, suite, "Check");
        let w = size_of::<*mut UObject>();
        let input = property(access, array.cast(), "Input", 0, 0x80);
        let result = property(access, array.cast(), "ReturnValue", w, 0x480);
        let local = access
            .construct_object(
                access.native_class("ArrayProperty").unwrap(),
                array.cast(),
                access.intern_str("Objects", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        let inner = property(access, local.cast(), "Inner", 0, 0);
        (*local).array_dim = 1;
        (*local).element_size = size_of::<TArrayRaw>() as i32;
        (*local).offset = (2 * w) as i32;
        (*local).property_flags = 0x400000;
        (*local.cast::<generated::UArrayProperty>()).inner = inner.cast();
        (*suite).properties_align = 4;
        (*suite).children = array.cast();
        (*array.cast::<UField>()).next = hop.cast();
        (*hop.cast::<UField>()).next = check.cast();
        (*array.cast::<UStruct>()).children = input.cast();
        (*input.cast::<UField>()).next = result.cast();
        (*result.cast::<UField>()).next = local.cast();
        (*array.cast::<UStruct>()).constructor_link = local.cast();
        (*array.cast::<UStruct>()).properties_size = (2 * w + size_of::<TArrayRaw>()) as i32;
        (*array).num_parms = 2;
        (*array).parms_size = (2 * w) as u16;
        (*array).return_value_offset = w as u16;
        let mut code =
            vec![generated::EX_Let as u8, generated::EX_DynArrayElement as u8, generated::EX_IntZero as u8];
        operand(&mut code, generated::EX_LocalVariable as u8, local.cast());
        code.push(generated::EX_NoObject as u8);
        code.push(generated::EX_Let as u8);
        dynamic_element(&mut code, local);
        operand(&mut code, generated::EX_LocalVariable as u8, input.cast());
        code.push(generated::EX_Let as u8);
        operand(&mut code, generated::EX_LocalVariable as u8, input.cast());
        code.push(generated::EX_NoObject as u8);
        invoke(&mut code, hop);
        code.push(hp2_core::expression_archive::token::RETURN);
        dynamic_element(&mut code, local);
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut hop_code = Vec::new();
        invoke(&mut hop_code, check);
        hop_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let hashes = [hash(&code), hash(&hop_code)];
        fs::write(root.join("dynamic-source-bytecode.bin"), &code).unwrap();
        fs::write(root.join("dynamic-hop-source-bytecode.bin"), &hop_code).unwrap();
        let mut scripts = Scripts(vec![
            (array, code),
            (hop, hop_code),
            (check, vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
        ]);
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedDynamicGc.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}

fn dynamic_signature(f: *mut UFunction) -> ScriptSignature {
    // SAFETY: postloaded metadata and its inner record remain stable until shutdown.
    unsafe {
        let mut p = (*f.cast::<UStruct>()).children.cast::<UProperty>();
        let mut fields = Vec::new();
        for (id, kind) in [
            ("SavedDynamicGc.Suite.Array.Input", "Core.ObjectProperty"),
            ("SavedDynamicGc.Suite.Array.ReturnValue", "Core.ObjectProperty"),
            ("SavedDynamicGc.Suite.Array.Objects", "Core.ArrayProperty"),
        ] {
            assert!(!p.is_null());
            let inner = if kind == "Core.ArrayProperty" {
                let item = (*p.cast::<generated::UArrayProperty>()).inner.cast::<UProperty>();
                assert!(!item.is_null());
                Some(DYN_INNER.get_or_init(|| ScriptFieldDescriptor {
                    identity: "SavedDynamicGc.Suite.Array.Objects.Inner",
                    kind: "Core.ObjectProperty",
                    offset: (*item).offset as usize,
                    element_size: (*item).element_size as usize,
                    array_dim: (*item).array_dim as usize,
                    property_flags: (*item).property_flags.into(),
                    bit_mask: 0,
                    type_identity: Some("Core.Object"),
                    inner: None,
                    fixed_count: None,
                }))
            } else {
                None
            };
            fields.push(ScriptFieldDescriptor {
                identity: id,
                kind,
                offset: (*p).offset as usize,
                element_size: (*p).element_size as usize,
                array_dim: (*p).array_dim as usize,
                property_flags: (*p).property_flags.into(),
                bit_mask: 0,
                type_identity: if inner.is_none() { Some("Core.Object") } else { None },
                inner,
                fixed_count: None,
            });
            if inner.is_some() {
                DYN_PROPERTY.set(p);
            }
            p = (*p.cast::<UField>()).next.cast();
        }
        assert!(p.is_null());
        if let Some(existing) = DYN_FIELDS.get() {
            assert_eq!(*existing, fields);
        }
        let fields = DYN_FIELDS.get_or_init(|| fields);
        ScriptSignature {
            properties_size: (*f.cast::<UStruct>()).properties_size as usize,
            properties_align: (*f.cast::<UStruct>()).properties_align as usize,
            parms_size: (*f).parms_size,
            num_parms: (*f).num_parms,
            return_value_offset: (*f).return_value_offset,
            function_flags: (*f).function_flags,
            fields,
        }
    }
}

unsafe fn dynamic_body(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    let value = call.object(CallValue::Argument(0), 0)?;
    let mut entries = [ptr::null_mut(), value];
    let mut source = TArrayRaw { data: entries.as_mut_ptr().cast(), num: 2, max: 2 };
    let slot = call.value_address(CallValue::Local(2), 0)?.address;
    // SAFETY: the source is a borrowed view, and canonical copy owns the resulting local allocation.
    unsafe {
        access.property_value(
            hp2_core::property_value::Hp2ValueOperation::ValueCopySingle,
            DYN_PROPERTY.get(),
            slot.cast(),
            (&raw mut source).cast(),
            0,
            None,
        )?;
        call.set_object(CallValue::Argument(0), 0, ptr::null_mut())?;
    }
    let sig = HOP_SIG.get().unwrap();
    let mut nested =
        unsafe { NativeCall::new(&sig, CallStorage { address: ptr::null_mut(), len: 0 }, None, &[], &[]) }?;
    unsafe {
        access.execute_script_function(receiver, HOP.get(), &mut nested)?;
    }
    // SAFETY: the still-live canonical local has two initialized object elements.
    let raw = unsafe { slot.cast::<TArrayRaw>().read_unaligned() };
    assert_eq!(raw.num, 2);
    let value = unsafe { raw.data.cast::<*mut UObject>().add(1).read_unaligned() };
    assert_eq!(value, TARGET.get());
    assert_eq!(access.object_at(TARGET_INDEX.get()), value);
    EFFECTS.set(EFFECTS.get() + 1);
    unsafe { call.set_object(CallValue::Return, 0, value) }
}

#[test]
fn dynamic_object_array_survives_both_mixed_directions_and_unwinds() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("saved-dynamic-gc-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save_dynamic(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedDynamicGc.u")).unwrap());
    for native_array in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(&format!("SavedDynamicGc.Suite.{name}")),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        let array = load("Array");
        let hop = load("Hop");
        let check = load("Check");
        let a = dynamic_signature(array);
        // These two functions have no fields, so the shared inspector's identity assertion uses their own package.
        let empty_signature = |f: *mut UFunction, fields: &'static OnceLock<Vec<ScriptFieldDescriptor>>| unsafe {
            assert!((*f.cast::<UStruct>()).children.is_null());
            ScriptSignature {
                properties_size: (*f.cast::<UStruct>()).properties_size as usize,
                properties_align: (*f.cast::<UStruct>()).properties_align as usize,
                parms_size: (*f).parms_size,
                num_parms: (*f).num_parms,
                return_value_offset: (*f).return_value_offset,
                function_flags: (*f).function_flags,
                fields: fields.get_or_init(Vec::new),
            }
        };
        let h = empty_signature(hop, &DYN_HOP_FIELDS);
        let c = empty_signature(check, &DYN_CHECK_FIELDS);
        assert_eq!((a.properties_size, a.properties_align), (32, 4));
        assert_eq!((h.properties_size, h.properties_align), (0, 4));
        HOP.set(hop);
        CHECK.set(check);
        HOP_SIG.set(Some(h));
        CHECK_SIG.set(Some(c));
        let descriptor = if native_array {
            ScriptBindingDescriptor {
                identity: "SavedDynamicGc.Suite.Array",
                package_sha256: package_sha,
                body_sha256: hashes[0],
                signature: a,
                receiver_fields: &[],
                body: dynamic_body,
                entry: hp2_core::script_runtime::local_entry::<32, 4>,
            }
        } else {
            ScriptBindingDescriptor {
                identity: "SavedDynamicGc.Suite.Hop",
                package_sha256: package_sha,
                body_sha256: hashes[1],
                signature: h,
                receiver_fields: &[],
                body: hop_body,
                entry: hp2_core::script_runtime::local_entry::<0, 4>,
            }
        };
        let catalog = if native_array {
            DYN_ARRAY_CATALOG.get_or_init(|| [descriptor])
        } else {
            DYN_HOP_CATALOG.get_or_init(|| [descriptor])
        };
        access.install_compiled_scripts(catalog).unwrap();
        for f in [array, hop, check] {
            unsafe {
                access.add_root(f.cast());
            }
        }
        let receiver = unsafe {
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
            access.add_root(receiver);
        }
        let guard = unsafe {
            access.install_script_pre_observer("dynamic-gc-checkpoint", &[check], checkpoint).unwrap()
        };
        for fail in [false, true] {
            let target = unsafe {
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
            TARGET.set(target);
            TARGET_INDEX.set(unsafe { (*target).index });
            SENTINEL.set(unsafe { (*sentinel).index });
            FAIL.set(fail);
            COLLECTED.set(0);
            EFFECTS.set(0);
            NATIVE.set(0);
            let mut params = [target, ptr::null_mut()];
            let mut result = ptr::null_mut::<UObject>();
            let mut call = unsafe {
                NativeCall::new(
                    &a,
                    CallStorage { address: params.as_mut_ptr().cast(), len: 16 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 8 }),
                    &[true],
                    &[],
                )
            }
            .unwrap();
            let outcome = unsafe { access.execute_script_function(receiver, array, &mut call) };
            assert_eq!(outcome.is_err(), fail);
            assert_eq!(COLLECTED.get(), 1);
            assert_eq!(NATIVE.get(), 1);
            if !fail {
                assert_eq!(result, target, "dynamic array element used after collection");
            }
            if native_array && !fail {
                assert_eq!(EFFECTS.get(), 1);
            }
            result = ptr::null_mut();
            let _ = result;
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            assert!(
                access.object_at(TARGET_INDEX.get()).is_null(),
                "dynamic root released on success and error"
            );
        }
        drop(guard);
        access.remove_root(receiver);
        for f in [array, hop, check] {
            access.remove_root(f.cast());
        }
        HOP.set(ptr::null_mut());
        CHECK.set(ptr::null_mut());
        HOP_SIG.set(None);
        CHECK_SIG.set(None);
        DYN_PROPERTY.set(ptr::null_mut());
        owner.shutdown().unwrap();
    }
}

static STRUCT_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static STRUCT_EMPTY_FIELDS: OnceLock<Vec<ScriptFieldDescriptor>> = OnceLock::new();
static STRUCT_ARRAY_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
static STRUCT_HOP_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! { static STRUCT_PROPERTY: Cell<*mut UProperty> = const { Cell::new(ptr::null_mut()) }; }

fn struct_element(code: &mut Vec<u8>, local: *mut UProperty, member: *mut UProperty) {
    operand(code, hp2_core::expression_archive::token::STRUCT_MEMBER, member.cast());
    element(code, local);
}

fn save_struct(root: &Path) -> [[u8; 32]; 2] {
    let owner = owner(root);
    let access = owner.access();
    // SAFETY: the package owns all reflected metadata and script buffers throughout saving.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedStructGc", FindName::Add).unwrap(),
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
        let structure = access
            .construct_object(
                access.native_class("Struct").unwrap(),
                package,
                access.intern_str("Payload", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let member = property(access, structure.cast(), "Reference", 0, 0);
        (*structure).children = member.cast();
        (*structure).properties_size = size_of::<*mut UObject>() as i32;
        (*structure).properties_align = 4;
        let array = function(access, suite, "Array");
        let hop = function(access, suite, "Hop");
        let check = function(access, suite, "Check");
        let w = size_of::<*mut UObject>();
        let input = property(access, array.cast(), "Input", 0, 0x80);
        let result = property(access, array.cast(), "ReturnValue", w, 0x480);
        let local = access
            .construct_object(
                access.native_class("StructProperty").unwrap(),
                array.cast(),
                access.intern_str("Objects", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*local).array_dim = 2;
        (*local).element_size = w as i32;
        (*local).offset = (2 * w) as i32;
        (*local.cast::<generated::UStructProperty>()).r#struct = structure.cast();
        (*suite).properties_align = 4;
        (*suite).children = array.cast();
        (*array.cast::<UField>()).next = hop.cast();
        (*hop.cast::<UField>()).next = check.cast();
        (*array.cast::<UStruct>()).children = input.cast();
        (*input.cast::<UField>()).next = result.cast();
        (*result.cast::<UField>()).next = local.cast();
        (*array.cast::<UStruct>()).properties_size = (4 * w) as i32;
        (*array).num_parms = 2;
        (*array).parms_size = (2 * w) as u16;
        (*array).return_value_offset = w as u16;
        let mut code = vec![generated::EX_Let as u8];
        struct_element(&mut code, local, member);
        operand(&mut code, generated::EX_LocalVariable as u8, input.cast());
        code.push(generated::EX_Let as u8);
        operand(&mut code, generated::EX_LocalVariable as u8, input.cast());
        code.push(generated::EX_NoObject as u8);
        invoke(&mut code, hop);
        code.push(hp2_core::expression_archive::token::RETURN);
        struct_element(&mut code, local, member);
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut hop_code = Vec::new();
        invoke(&mut hop_code, check);
        hop_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let hashes = [hash(&code), hash(&hop_code)];
        fs::write(root.join("struct-array-source-bytecode.bin"), &code).unwrap();
        fs::write(root.join("struct-array-hop-source-bytecode.bin"), &hop_code).unwrap();
        let mut scripts = Scripts(vec![
            (array, code),
            (hop, hop_code),
            (check, vec![hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]),
        ]);
        for (f, code) in &mut scripts.0 {
            (*(*f).cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedStructGc.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        hashes
    }
}

fn struct_signature(f: *mut UFunction) -> ScriptSignature {
    // SAFETY: metadata is postloaded and stable for the lifetime of this owner.
    unsafe {
        let mut p = (*f.cast::<UStruct>()).children.cast::<UProperty>();
        let mut fields = Vec::new();
        for (id, kind, ty) in [
            ("SavedStructGc.Suite.Array.Input", "Core.ObjectProperty", "Core.Object"),
            ("SavedStructGc.Suite.Array.ReturnValue", "Core.ObjectProperty", "Core.Object"),
            ("SavedStructGc.Suite.Array.Objects", "Core.StructProperty", "SavedStructGc.Payload"),
        ] {
            assert!(!p.is_null());
            fields.push(ScriptFieldDescriptor {
                identity: id,
                kind,
                offset: (*p).offset as usize,
                element_size: (*p).element_size as usize,
                array_dim: (*p).array_dim as usize,
                property_flags: (*p).property_flags.into(),
                bit_mask: 0,
                type_identity: Some(ty),
                inner: None,
                fixed_count: None,
            });
            if kind == "Core.StructProperty" {
                STRUCT_PROPERTY.set(p);
            }
            p = (*p.cast::<UField>()).next.cast();
        }
        assert!(p.is_null());
        if let Some(existing) = STRUCT_FIELDS.get() {
            assert_eq!(*existing, fields);
        }
        let fields = STRUCT_FIELDS.get_or_init(|| fields);
        ScriptSignature {
            properties_size: (*f.cast::<UStruct>()).properties_size as usize,
            properties_align: (*f.cast::<UStruct>()).properties_align as usize,
            parms_size: (*f).parms_size,
            num_parms: (*f).num_parms,
            return_value_offset: (*f).return_value_offset,
            function_flags: (*f).function_flags,
            fields,
        }
    }
}

unsafe fn struct_body(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    NATIVE.set(NATIVE.get() + 1);
    let mut value = call.object(CallValue::Argument(0), 0)?;
    let slot = call.value_address(CallValue::Local(2), 1)?.address;
    // SAFETY: this struct's single reflected object member has pointer-sized storage.
    unsafe {
        access.property_value(
            hp2_core::property_value::Hp2ValueOperation::ValueCopySingle,
            STRUCT_PROPERTY.get(),
            slot.cast(),
            (&raw mut value).cast(),
            0,
            None,
        )?;
        call.set_object(CallValue::Argument(0), 0, ptr::null_mut())?;
    }
    let sig = HOP_SIG.get().unwrap();
    let mut nested =
        unsafe { NativeCall::new(&sig, CallStorage { address: ptr::null_mut(), len: 0 }, None, &[], &[]) }?;
    unsafe {
        access.execute_script_function(receiver, HOP.get(), &mut nested)?;
    }
    let value = unsafe { slot.cast::<*mut UObject>().read_unaligned() };
    assert_eq!(value, TARGET.get());
    assert_eq!(access.object_at(TARGET_INDEX.get()), value);
    EFFECTS.set(EFFECTS.get() + 1);
    unsafe { call.set_object(CallValue::Return, 0, value) }
}

#[test]
fn struct_array_object_member_survives_both_mixed_directions_and_unwinds() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("saved-struct-array-gc-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let hashes = save_struct(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedStructGc.u")).unwrap());
    for native_array in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let load = |name: &str| unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(&format!("SavedStructGc.Suite.{name}")),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        let array = load("Array");
        let hop = load("Hop");
        let check = load("Check");
        let a = struct_signature(array);
        let empty_signature = |f: *mut UFunction| unsafe {
            assert!((*f.cast::<UStruct>()).children.is_null());
            ScriptSignature {
                properties_size: (*f.cast::<UStruct>()).properties_size as usize,
                properties_align: (*f.cast::<UStruct>()).properties_align as usize,
                parms_size: (*f).parms_size,
                num_parms: (*f).num_parms,
                return_value_offset: (*f).return_value_offset,
                function_flags: (*f).function_flags,
                fields: STRUCT_EMPTY_FIELDS.get_or_init(Vec::new),
            }
        };
        let h = empty_signature(hop);
        let c = empty_signature(check);
        assert_eq!((a.properties_size, a.properties_align), (32, 4));
        assert_eq!((h.properties_size, h.properties_align), (0, 4));
        HOP.set(hop);
        CHECK.set(check);
        HOP_SIG.set(Some(h));
        CHECK_SIG.set(Some(c));
        let descriptor = if native_array {
            ScriptBindingDescriptor {
                identity: "SavedStructGc.Suite.Array",
                package_sha256: package_sha,
                body_sha256: hashes[0],
                signature: a,
                receiver_fields: &[],
                body: struct_body,
                entry: hp2_core::script_runtime::local_entry::<32, 4>,
            }
        } else {
            ScriptBindingDescriptor {
                identity: "SavedStructGc.Suite.Hop",
                package_sha256: package_sha,
                body_sha256: hashes[1],
                signature: h,
                receiver_fields: &[],
                body: hop_body,
                entry: hp2_core::script_runtime::local_entry::<0, 4>,
            }
        };
        let catalog = if native_array {
            STRUCT_ARRAY_CATALOG.get_or_init(|| [descriptor])
        } else {
            STRUCT_HOP_CATALOG.get_or_init(|| [descriptor])
        };
        access.install_compiled_scripts(catalog).unwrap();
        for f in [array, hop, check] {
            unsafe {
                access.add_root(f.cast());
            }
        }
        let receiver = unsafe {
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
            access.add_root(receiver);
        }
        let guard = unsafe {
            access.install_script_pre_observer("struct-array-gc-checkpoint", &[check], checkpoint).unwrap()
        };
        for fail in [false, true] {
            let target = unsafe {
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
            TARGET.set(target);
            TARGET_INDEX.set(unsafe { (*target).index });
            SENTINEL.set(unsafe { (*sentinel).index });
            FAIL.set(fail);
            COLLECTED.set(0);
            EFFECTS.set(0);
            NATIVE.set(0);
            let mut params = [target, ptr::null_mut()];
            let mut result = ptr::null_mut::<UObject>();
            let mut call = unsafe {
                NativeCall::new(
                    &a,
                    CallStorage { address: params.as_mut_ptr().cast(), len: 16 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 8 }),
                    &[true],
                    &[],
                )
            }
            .unwrap();
            let outcome = unsafe { access.execute_script_function(receiver, array, &mut call) };
            assert_eq!(outcome.is_err(), fail);
            assert_eq!(COLLECTED.get(), 1);
            assert_eq!(NATIVE.get(), 1);
            if !fail {
                assert_eq!(result, target, "struct array member used after collection");
            }
            if native_array && !fail {
                assert_eq!(EFFECTS.get(), 1);
            }
            result = ptr::null_mut();
            let _ = result;
            access.collect_garbage(0, 0, &|_| Ok(())).unwrap();
            assert!(
                access.object_at(TARGET_INDEX.get()).is_null(),
                "struct-array root released on success and error"
            );
        }
        drop(guard);
        access.remove_root(receiver);
        for f in [array, hop, check] {
            access.remove_root(f.cast());
        }
        HOP.set(ptr::null_mut());
        CHECK.set(ptr::null_mut());
        HOP_SIG.set(None);
        CHECK_SIG.set(None);
        STRUCT_PROPERTY.set(ptr::null_mut());
        owner.shutdown().unwrap();
    }
}
