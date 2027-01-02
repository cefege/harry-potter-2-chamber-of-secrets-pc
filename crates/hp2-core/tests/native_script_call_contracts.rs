//! Synthetic saved-package witnesses for the transitional mixed script call owner.
//! These do not qualify any retail script body for production binding.
use hp2_abi::engine::generated::{self, TArrayRaw, UField, UFunction, UObject, UProperty, UStruct};
use hp2_core::core_access::{
    CompiledCallPhase, CoreAccess, CoreOptions, CoreOwner, CoreProcessMode, RuntimeError, RuntimeResult,
    VmObservation,
};
use hp2_core::name_owner::FindName;
use hp2_core::script_binding::{self, ScriptBindingDescriptor, ScriptFieldDescriptor, ScriptSignature};
use hp2_core::script_call::{CallStorage, CallValue, NativeCall, OutDestination};
use hp2_core::sha256::{self, Sha256Context};
use hp2_core::{ScriptPreCallDecision, ScriptScopePhase};
use std::{
    cell::{Cell, RefCell},
    fs,
    mem::MaybeUninit,
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

#[path = "native_script_call_contracts/arrays.rs"]
mod arrays;

#[path = "native_script_call_contracts/managed.rs"]
mod managed;

#[path = "native_script_call_contracts/admission.rs"]
mod admission;
#[path = "native_script_call_contracts/aot_dynamic.rs"]
mod aot_dynamic;
#[path = "native_script_call_contracts/aot_none_bool.rs"]
mod aot_none_bool;
#[path = "native_script_call_contracts/assignment_forwarding.rs"]
mod assignment_forwarding;
#[path = "native_script_call_contracts/debugger.rs"]
mod debugger;
#[path = "native_script_call_contracts/default_receiver.rs"]
mod default_receiver;
#[path = "native_script_call_contracts/diagnostic_parity.rs"]
mod diagnostic_parity;
#[path = "native_script_call_contracts/lowered_owner.rs"]
mod lowered_owner;
#[path = "native_script_call_contracts/lvalue_slot.rs"]
mod lvalue_slot;
#[path = "native_script_call_contracts/native_hooks.rs"]
mod native_hooks;
#[path = "native_script_call_contracts/null_context_values.rs"]
mod null_context_values;
#[path = "native_script_call_contracts/packed_bool.rs"]
mod packed_bool;
#[path = "native_script_call_contracts/recursion_safety.rs"]
mod recursion_safety;
#[path = "native_script_call_contracts/remote_probe.rs"]
mod remote_probe;

const RETAIL_CORE_SHA: [u8; 32] = [
    0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d, 0x86,
    0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
];
static CHILD_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static MIDDLE_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static ALIAS_FIELDS: OnceLock<[ScriptFieldDescriptor; 3]> = OnceLock::new();
static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();

thread_local! {
    static CHILD: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static CHILD_SIGNATURE: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static MIDDLE: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static BODY_COUNT: Cell<usize> = const { Cell::new(0) };
    static ALIAS_BODY_COUNT: Cell<usize> = const { Cell::new(0) };
    static ALIAS_EXIT_FAIL: Cell<bool> = const { Cell::new(false) };
    static PRE_FAIL: Cell<bool> = const { Cell::new(false) };
    static PRE_CONSUME: Cell<bool> = const { Cell::new(false) };
    static ENTER_FAIL: Cell<bool> = const { Cell::new(false) };
    static EVENTS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static CALLS: RefCell<Vec<(&'static str, CompiledCallPhase)>> = const { RefCell::new(Vec::new()) };
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut context = MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0; 32];
    // SAFETY: init initializes the context, and the fixture inputs fit u32.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest
}
fn text(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).chain([0]).collect()
}
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
fn owner(root: &Path) -> CoreOwner {
    // SAFETY: this fixture constructs trusted function/state metadata and bytecode.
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
    // SAFETY: this initializes Core's real metadata before constructing the fixture.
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

// The Vec allocations remain alive until the script arrays have been detached.
struct Scripts(Vec<(*mut UFunction, Vec<u8>)>);
impl Drop for Scripts {
    fn drop(&mut self) {
        for (function, _) in &self.0 {
            // SAFETY: scripts are detached while the source owner and functions are live.
            unsafe {
                (*(*function).cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            }
        }
    }
}

unsafe fn make_function(access: CoreAccess<'_>, container: *mut UStruct, name: &str) -> *mut UFunction {
    // SAFETY: the UState outer and Core metadata classes belong to the live source owner.
    let function = unsafe {
        access
            .construct_object(
                access.native_class("Function").unwrap(),
                container.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UFunction>();
    let property = unsafe {
        access
            .construct_object(
                access.native_class("IntProperty").unwrap(),
                function.cast(),
                access.intern_str("ReturnValue", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UProperty>();
    // SAFETY: these are newly constructed canonical Function and IntProperty records.
    unsafe {
        (*property).array_dim = 1;
        (*property).element_size = 4;
        (*property).offset = 0;
        (*property).property_flags = 0x480;
        (*function).function_flags = 2;
        (*function).num_parms = 1;
        (*function).parms_size = 4;
        (*function).return_value_offset = 0;
        (*function.cast::<UStruct>()).properties_size = 4;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function.cast::<UStruct>()).children = property.cast();
    }
    function
}
unsafe fn int_out_parameter(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    name: &str,
    offset: i32,
    next: *mut UField,
) -> *mut UProperty {
    // SAFETY: all metadata and the enclosing Function belong to this source owner.
    let property = unsafe {
        access
            .construct_object(
                access.native_class("IntProperty").unwrap(),
                function.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    }
    .cast::<UProperty>();
    unsafe {
        (*property).array_dim = 1;
        (*property).element_size = 4;
        (*property).offset = offset;
        (*property).property_flags = 0x180;
        (*property.cast::<UField>()).next = next.cast();
    }
    property
}

fn call_code(target: *mut UFunction, arguments: &[u8]) -> Vec<u8> {
    let mut code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_FinalFunction as u8];
    // SAFETY: the target belongs to the live source owner throughout serialization.
    code.extend(unsafe { (*target.cast::<UObject>()).index }.to_le_bytes());
    code.extend_from_slice(arguments);
    // Canonical bodies retain a terminal return after explicit returns. The
    // expression serializer inspects it for optional post-call debug records.
    code.extend([
        generated::EX_EndFunctionParms as u8,
        hp2_core::expression_archive::token::RETURN,
        generated::EX_Nothing as u8,
    ]);
    code
}
fn save_fixture(root: &Path) -> ([u8; 32], [u8; 32]) {
    let source_owner = owner(root);
    let access = source_owner.access();
    // SAFETY: all records are created in this owner and kept alive through save.
    let package = unsafe {
        access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedCallFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
    };
    // Core's Function spec requires a State outer (Class is a State subclass).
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
    let child = unsafe { make_function(access, suite, "Child") };
    let middle = unsafe { make_function(access, suite, "Middle") };
    let outer = unsafe { make_function(access, suite, "Outer") };
    let alias = unsafe { make_function(access, suite, "Alias") };
    let alias_caller = unsafe { make_function(access, suite, "AliasCaller") };
    // Out arguments have distinct callee slots even when caller destinations alias.
    let alias_return = unsafe { (*alias.cast::<UStruct>()).children.cast::<UProperty>() };
    let second = unsafe { int_out_parameter(access, alias, "Second", 4, alias_return.cast()) };
    let first = unsafe { int_out_parameter(access, alias, "First", 0, second.cast()) };
    let caller_return = unsafe { (*alias_caller.cast::<UStruct>()).children.cast::<UProperty>() };
    let caller_value = unsafe { int_out_parameter(access, alias_caller, "Value", 0, caller_return.cast()) };
    // SAFETY: these freshly constructed sibling fields remain live through save.
    unsafe {
        (*suite).properties_align = 4;
        (*suite).children = outer.cast();
        (*outer.cast::<UField>()).next = middle.cast();
        (*middle.cast::<UField>()).next = child.cast();
        (*child.cast::<UField>()).next = alias.cast();
        (*alias.cast::<UField>()).next = alias_caller.cast();
        (*alias_return).offset = 8;
        (*alias.cast::<UStruct>()).children = first.cast();
        (*alias.cast::<UStruct>()).properties_size = 12;
        (*alias).parms_size = 12;
        (*alias).num_parms = 3;
        (*alias).return_value_offset = 8;
        (*caller_return).offset = 4;
        (*alias_caller.cast::<UStruct>()).children = caller_value.cast();
        (*alias_caller.cast::<UStruct>()).properties_size = 8;
        (*alias_caller).parms_size = 8;
        (*alias_caller).num_parms = 2;
        (*alias_caller).return_value_offset = 4;
    }
    let mut child_code = vec![hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8];
    child_code.extend(37_i32.to_le_bytes());
    child_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let middle_code = call_code(child, &[]);
    // This hashes retained pre-save in-memory bytecode (including object indices),
    // not the compact-index serialized export body and not a retail source body.
    let body_hash = hash(&middle_code);
    fs::write(root.join("middle-source-bytecode.bin"), &middle_code).unwrap();
    let mut alias_code = vec![hp2_core::expression_archive::token::DEBUG_INFO];
    alias_code.extend(100_i32.to_le_bytes());
    alias_code.extend(17_i32.to_le_bytes());
    alias_code.extend(23_i32.to_le_bytes());
    alias_code.extend([b'A', b'B', 0]);
    for (property, value) in [(first, 10_i32), (second, 20_i32)] {
        alias_code.extend([generated::EX_Let as u8, generated::EX_LocalVariable as u8]);
        alias_code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
        alias_code.push(generated::EX_IntConst as u8);
        alias_code.extend(value.to_le_bytes());
    }
    alias_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_IntConst as u8]);
    alias_code.extend(30_i32.to_le_bytes());
    alias_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
    let alias_sha = hash(&alias_code);
    fs::write(root.join("alias-source-bytecode.bin"), &alias_code).unwrap();
    let mut alias_arguments = Vec::new();
    for _ in 0..2 {
        alias_arguments.push(generated::EX_LocalVariable as u8);
        alias_arguments.extend(unsafe { (*caller_value.cast::<UObject>()).index }.to_le_bytes());
    }
    let mut scripts = Scripts(vec![
        (child, child_code),
        (middle, middle_code),
        (outer, call_code(middle, &[])),
        (alias, alias_code),
        (alias_caller, call_code(alias, &alias_arguments)),
    ]);
    for (function, code) in &mut scripts.0 {
        // SAFETY: Scripts keeps each Vec allocation pinned in place until detachment.
        unsafe {
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: code.as_mut_ptr().cast(),
                num: code.len().try_into().unwrap(),
                max: code.len().try_into().unwrap(),
            };
        }
    }
    // SAFETY: the public export graph and borrowed script buffers remain live for save.
    assert!(
        unsafe {
            access.save_package(package, suite.cast(), 4, &root.join("System/SavedCallFixture.u"), None)
        }
        .unwrap()
    );
    drop(scripts);
    source_owner.shutdown().unwrap();
    (body_hash, alias_sha)
}

fn load_function(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    // SAFETY: the fixture file is a canonical package just produced by Core's saver.
    let function = unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("SavedCallFixture.Suite.{name}")),
                1,
            )
            .unwrap()
    }
    .cast::<UFunction>();
    assert!(!function.is_null(), "missing saved fixture function {name}");
    function
}
fn signature<const N: usize>(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    name: &'static str,
    names: [&'static str; N],
    fields: &'static OnceLock<[ScriptFieldDescriptor; N]>,
) -> ScriptSignature {
    // SAFETY: function and its postloaded property chain remain owned by this Core owner.
    let (identity, mut property, size, align, parms, count, result, flags) = unsafe {
        (
            script_binding::function_identity(access, function).unwrap(),
            (*function.cast::<UStruct>()).children.cast::<UProperty>(),
            (*function.cast::<UStruct>()).properties_size,
            (*function.cast::<UStruct>()).properties_align,
            (*function).parms_size,
            (*function).num_parms,
            (*function).return_value_offset,
            (*function).function_flags,
        )
    };
    assert_eq!(identity, name);
    // Read the canonical loaded chain, not offsets inferred from source buffers.
    let descriptors = names.map(|identity| {
        assert!(!property.is_null(), "missing field {identity}");
        let descriptor = unsafe {
            ScriptFieldDescriptor {
                identity,
                kind: "Core.IntProperty",
                offset: (*property).offset.try_into().unwrap(),
                element_size: (*property).element_size.try_into().unwrap(),
                array_dim: (*property).array_dim.try_into().unwrap(),
                property_flags: (*property).property_flags.into(),
                bit_mask: 0,
                type_identity: None,
                inner: None,
                fixed_count: None,
            }
        };
        property = unsafe { (*property.cast::<UField>()).next.cast() };
        descriptor
    });
    assert!(property.is_null(), "unexpected field in {name}");
    let stored_fields = fields.get_or_init(|| descriptors);
    assert_eq!(*stored_fields, descriptors, "loaded fixture layouts must agree");
    ScriptSignature {
        properties_size: size.try_into().unwrap(),
        properties_align: align.try_into().unwrap(),
        parms_size: parms,
        num_parms: count,
        return_value_offset: result,
        function_flags: flags,
        fields: stored_fields,
    }
}
unsafe fn middle_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    BODY_COUNT.set(BODY_COUNT.get() + 1);
    let mut parameters = 0_i32;
    let mut result = 0_i32;
    let signature = CHILD_SIGNATURE.get().expect("child signature installed");
    // SAFETY: the fixture's initialized IntProperty slots live across the synchronous nested call.
    let mut nested = unsafe {
        NativeCall::new(
            &signature,
            CallStorage { address: (&raw mut parameters).cast(), len: 4 },
            Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
            &[],
            &[],
        )
    }?;
    unsafe {
        access.execute_script_function(object, CHILD.get(), &mut nested)?;
    }
    call.set_int(CallValue::Return, 0, result)
}

unsafe fn alias_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    ALIAS_BODY_COUNT.set(ALIAS_BODY_COUNT.get() + 1);
    if debugger::enabled() {
        unsafe {
            access.compiled_debug_info(object, function, call, &[65, 66], 17, 23)?;
        }
        debugger::body_continued();
    }
    call.set_int(CallValue::Argument(0), 0, 10)?;
    call.set_int(CallValue::Argument(1), 0, 20)?;
    call.set_int(CallValue::Return, 0, 30)
}

unsafe fn alias_exit(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    if matches!(phase, ScriptScopePhase::Exit { .. }) && ALIAS_EXIT_FAIL.get() {
        Err(RuntimeError::new("fixture alias exit error"))
    } else {
        Ok(())
    }
}
fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (function, phase) = match event {
        VmObservation::CompiledCall { function, phase, .. } => (function, phase),
        VmObservation::FunctionEnter { function, .. } => (function, CompiledCallPhase::FunctionEnter),
        VmObservation::FunctionExit { function, .. } => (function, CompiledCallPhase::FunctionExit),
        VmObservation::ScriptCallEnter { function, .. } => (function, CompiledCallPhase::ScriptCallEnter),
        VmObservation::ScriptCallExit { function, .. } => (function, CompiledCallPhase::ScriptCallExit),
        _ => return Ok(()),
    };
    let label = if function == MIDDLE.get() {
        "middle"
    } else if function == CHILD.get() {
        "child"
    } else {
        "outer"
    };
    CALLS.with(|calls| calls.borrow_mut().push((label, phase)));
    Ok(())
}
unsafe fn pre(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    EVENTS.with(|events| events.borrow_mut().push("pre"));
    if PRE_FAIL.get() {
        return Err(RuntimeError::new("fixture pre error"));
    }
    Ok(if PRE_CONSUME.get() { ScriptPreCallDecision::Consume } else { ScriptPreCallDecision::Continue })
}
unsafe fn scope_a(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: *const u8,
    _: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    EVENTS.with(|events| {
        events.borrow_mut().push(match phase {
            ScriptScopePhase::Enter => "a+",
            ScriptScopePhase::Exit { .. } => "a-",
        })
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
    EVENTS.with(|events| {
        events.borrow_mut().push(match phase {
            ScriptScopePhase::Enter => "b+",
            ScriptScopePhase::Exit { .. } => "b-",
        })
    });
    if matches!(phase, ScriptScopePhase::Enter) && ENTER_FAIL.get() {
        return Err(RuntimeError::new("fixture scope entry error"));
    }
    Ok(())
}

#[test]
fn null_context_clears_native_property_width_without_clobbering_neighbors() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("null-context-contract-{}", std::process::id()));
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
    // SAFETY: all fixture objects and their metadata belong to this live Core owner.
    unsafe {
        let object = access
            .construct_object(
                access.native_class("Object").unwrap(),
                access.transient_package(),
                access.intern_str("NullContextReceiver", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let function = access
            .construct_object(
                access.native_class("Function").unwrap(),
                (*object).class.cast(),
                access.intern_str("NullContextProbe", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        (*function).function_flags = 0;
        (*function).parms_size = 0;
        (*function).return_value_offset = u16::MAX;
        (*function.cast::<UStruct>()).properties_size = 0;
        (*function.cast::<UStruct>()).properties_align = 8;
        for (kind, element_size, array_dim, wire_size) in [
            ("IntProperty", 4, 1, 4),
            ("FloatProperty", 4, 1, 4),
            ("ByteProperty", 1, 1, 1),
            ("ObjectProperty", std::mem::size_of::<*mut UObject>(), 1, 4),
            ("ObjectProperty", std::mem::size_of::<*mut UObject>(), 3, 12),
            ("StrProperty", std::mem::size_of::<TArrayRaw>(), 1, 12),
            ("StrProperty", std::mem::size_of::<TArrayRaw>(), 2, 24),
        ] {
            let width = element_size * array_dim;
            let property = access
                .construct_object(
                    access.native_class(kind).unwrap(),
                    function.cast(),
                    access.intern_str(&format!("{kind}{array_dim}"), FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).array_dim = array_dim as i32;
            (*property).element_size = element_size as i32;
            (*property).offset = 0;
            for opcode in [generated::EX_Context as u8, generated::EX_ClassContext as u8] {
                let mut code =
                    vec![hp2_core::expression_archive::token::RETURN, opcode, generated::EX_NoObject as u8];
                code.extend(5_u16.to_le_bytes());
                code.push(wire_size);
                code.push(generated::EX_LocalVariable as u8);
                code.extend((*property.cast::<UObject>()).index.to_le_bytes());
                let mut scripts = Scripts(vec![(function, code)]);
                let code = &mut scripts.0[0].1;
                (*function.cast::<UStruct>()).script = TArrayRaw {
                    data: code.as_mut_ptr().cast(),
                    num: code.len() as i32,
                    max: code.len() as i32,
                };
                // Byte storage avoids constructing or dropping an invalid object pointer.
                let mut result = [0xa5_u8; 64];
                access
                    .execute_event(object, function, ptr::null_mut(), result.as_mut_ptr().add(8).cast())
                    .unwrap();
                assert!(
                    result[..8].iter().all(|byte| *byte == 0xa5),
                    "{kind} opcode {opcode:#x} leading canary"
                );
                assert!(
                    result[8..8 + width].iter().all(|byte| *byte == 0),
                    "{kind}[{array_dim}] opcode {opcode:#x} result: {:?}",
                    &result[8..8 + width]
                );
                assert!(
                    result[8 + width..].iter().all(|byte| *byte == 0xa5),
                    "{kind}[{array_dim}] opcode {opcode:#x} trailing canary"
                );
                drop(scripts);
            }
        }
    }
    owner.shutdown().unwrap();
}

#[test]
fn saved_fixture_mixed_calls_and_scope_order() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("saved-call-contract-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let (body_sha, alias_sha) = save_fixture(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedCallFixture.u")).unwrap());
    let mut baseline_calls = None;
    let mut baseline_consumed = None;
    let mut baseline_redirected = None;
    for compiled in [false, true] {
        let owner = owner(&root);
        let access = owner.access();
        let outer = load_function(access, "Outer");
        let middle = load_function(access, "Middle");
        let child = load_function(access, "Child");
        let alias = load_function(access, "Alias");
        let alias_caller = load_function(access, "AliasCaller");
        let middle_signature = signature(
            access,
            middle,
            "SavedCallFixture.Suite.Middle",
            ["SavedCallFixture.Suite.Middle.ReturnValue"],
            &MIDDLE_FIELDS,
        );
        let alias_signature = signature(
            access,
            alias,
            "SavedCallFixture.Suite.Alias",
            [
                "SavedCallFixture.Suite.Alias.First",
                "SavedCallFixture.Suite.Alias.Second",
                "SavedCallFixture.Suite.Alias.ReturnValue",
            ],
            &ALIAS_FIELDS,
        );
        CHILD.set(child);
        MIDDLE.set(middle);
        CHILD_SIGNATURE.set(Some(signature(
            access,
            child,
            "SavedCallFixture.Suite.Child",
            ["SavedCallFixture.Suite.Child.ReturnValue"],
            &CHILD_FIELDS,
        )));
        let (identity, retained_sha) = unsafe { script_binding::function_profile(access, middle).unwrap() };
        assert_eq!(retained_sha, package_sha, "binding profile is the saved package's actual digest");
        if compiled {
            assert_eq!(middle_signature.properties_size, 4);
            assert_eq!(middle_signature.properties_align, 4);
            assert_eq!(identity, "SavedCallFixture.Suite.Middle");
            assert_eq!(alias_signature.properties_size, 12);
            assert_eq!(alias_signature.properties_align, 4);
            let descriptors = [
                ScriptBindingDescriptor {
                    identity: "SavedCallFixture.Suite.Middle",
                    package_sha256: package_sha,
                    body_sha256: body_sha,
                    signature: middle_signature,
                    receiver_fields: &[],
                    body: middle_body,
                    entry: hp2_core::script_runtime::local_entry::<4, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "SavedCallFixture.Suite.Alias",
                    package_sha256: package_sha,
                    body_sha256: alias_sha,
                    signature: alias_signature,
                    receiver_fields: &[],
                    body: alias_body,
                    entry: hp2_core::script_runtime::local_entry::<12, 4>,
                },
            ];
            access.install_compiled_scripts(CATALOG.get_or_init(|| descriptors)).unwrap();
        }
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
        let pre_guard = unsafe { access.install_script_pre_observer("saved-pre", &[middle], pre).unwrap() };
        let a = unsafe { access.install_script_scope_observer("saved-a", &[middle], scope_a).unwrap() };
        let b = unsafe { access.install_script_scope_observer("saved-b", &[middle], scope_b).unwrap() };
        access.set_vm_observer(Some(observe));
        BODY_COUNT.set(0);
        PRE_FAIL.set(false);
        EVENTS.with(|events| events.borrow_mut().clear());
        CALLS.with(|calls| calls.borrow_mut().clear());
        let mut result = -1_i32;
        let mut parameters = 0_i32;
        // SAFETY: outer's loaded parameter prefix and result are initialized IntProperty slots.
        unsafe {
            access
                .execute_event(object, outer, (&raw mut parameters).cast(), (&raw mut result).cast())
                .unwrap();
        }
        assert_eq!(result, 37, "VM outer -> middle -> VM child must publish the same value");
        assert_eq!(BODY_COUNT.get(), usize::from(compiled));
        EVENTS.with(|events| assert_eq!(*events.borrow(), ["pre", "a+", "b+", "b-", "a-"]));
        let calls = CALLS.with(|calls| calls.borrow().clone());
        if compiled {
            assert_eq!(Some(calls), baseline_calls, "mixed dispatch preserves the complete call phase order");
        } else {
            baseline_calls = Some(calls);
        }
        ENTER_FAIL.set(true);
        EVENTS.with(|events| events.borrow_mut().clear());
        let mut result = -1_i32;
        let mut parameters = 0_i32;
        let error = unsafe {
            access.execute_event(object, outer, (&raw mut parameters).cast(), (&raw mut result).cast())
        }
        .unwrap_err();
        assert!(error.to_string().contains("fixture scope entry error"), "{error}");
        assert_eq!(result, -1);
        EVENTS.with(|events| assert_eq!(*events.borrow(), ["pre", "a+", "b+", "a-"]));
        assert_eq!(BODY_COUNT.get(), usize::from(compiled), "failed scope entry must prevent the body");
        ENTER_FAIL.set(false);
        PRE_FAIL.set(true);
        EVENTS.with(|events| events.borrow_mut().clear());
        let mut result = -1_i32;
        let mut parameters = 0_i32;
        let error = unsafe {
            access.execute_event(object, outer, (&raw mut parameters).cast(), (&raw mut result).cast())
        }
        .unwrap_err();
        assert!(error.to_string().contains("fixture pre error"), "{error}");
        assert_eq!(result, -1);
        EVENTS.with(|events| assert_eq!(*events.borrow(), ["pre"]));
        assert_eq!(BODY_COUNT.get(), usize::from(compiled), "pre error must prevent the body");
        PRE_FAIL.set(false);
        PRE_CONSUME.set(true);
        EVENTS.with(|events| events.borrow_mut().clear());
        CALLS.with(|calls| calls.borrow_mut().clear());
        let mut result = 91_i32;
        let error = unsafe {
            access.execute_event(object, outer, (&raw mut parameters).cast(), (&raw mut result).cast())
        }
        .unwrap_err();
        assert!(error.to_string().contains("Cannot consume a script call with a return value"));
        assert_eq!(result, 91, "rejected consumption must preserve the direct return destination");
        assert_eq!(BODY_COUNT.get(), usize::from(compiled), "consumption must prevent the selected body");
        EVENTS
            .with(|events| assert_eq!(*events.borrow(), ["pre"], "rejected consumption never enters scopes"));
        let consumed = (result, CALLS.with(|calls| calls.borrow().clone()));
        if compiled {
            assert_eq!(
                Some(consumed),
                baseline_consumed,
                "rejected consumption return and call phases match the VM"
            );
        } else {
            baseline_consumed = Some(consumed);
        }
        PRE_CONSUME.set(false);
        EVENTS.with(|events| events.borrow_mut().clear());
        CALLS.with(|calls| calls.borrow_mut().clear());
        let redirect = unsafe { access.install_script_redirect(object, middle, child).unwrap() };
        let mut result = -1_i32;
        unsafe {
            access
                .execute_event(object, outer, (&raw mut parameters).cast(), (&raw mut result).cast())
                .unwrap();
        }
        assert_eq!(result, 37);
        assert_eq!(
            BODY_COUNT.get(),
            usize::from(compiled),
            "redirected calls must not execute the original compiled body"
        );
        EVENTS.with(|events| assert!(events.borrow().is_empty(), "hooks select the resolved function"));
        let redirected = CALLS.with(|calls| calls.borrow().clone());
        if compiled {
            assert_eq!(Some(redirected), baseline_redirected, "redirected call phases match the VM");
        } else {
            baseline_redirected = Some(redirected);
        }
        drop(redirect);
        access.set_vm_observer(None);
        drop(b);
        drop(a);
        drop(pre_guard);
        ALIAS_BODY_COUNT.set(0);
        let alias_guard =
            unsafe { access.install_script_scope_observer("alias-exit", &[alias], alias_exit).unwrap() };
        for fail in [false, true] {
            ALIAS_EXIT_FAIL.set(fail);
            let mut parameters = [7_i32, 0];
            let mut result = -1_i32;
            let outcome = unsafe {
                access.execute_event(
                    object,
                    alias_caller,
                    parameters.as_mut_ptr().cast(),
                    (&raw mut result).cast(),
                )
            };
            if fail {
                assert!(outcome.unwrap_err().to_string().contains("fixture alias exit error"));
                assert_eq!(parameters[0], 7, "failed nested call must not copy either out destination");
                assert_eq!(
                    result, 30,
                    "the direct return is published before the nested exit observer fails"
                );
            } else {
                outcome.unwrap();
                assert_eq!(parameters[0], 20, "later out argument wins when VM caller destinations alias");
                assert_eq!(result, 30);
            }
            let mut parameters = [7_i32, 7, 0];
            let mut destination = 7_i32;
            let mut result = -1_i32;
            let destination_slot = CallStorage { address: (&raw mut destination).cast(), len: 4 };
            let outs = [
                OutDestination { argument: 0, storage: destination_slot, bit_mask: 0 },
                OutDestination { argument: 1, storage: destination_slot, bit_mask: 0 },
            ];
            let mut call = unsafe {
                NativeCall::new(
                    &alias_signature,
                    CallStorage { address: parameters.as_mut_ptr().cast(), len: 12 },
                    Some(CallStorage { address: (&raw mut result).cast(), len: 4 }),
                    &[true, true],
                    &outs,
                )
                .unwrap()
            };
            let outcome = unsafe { access.execute_script_function(object, alias, &mut call) };
            if fail {
                assert!(outcome.unwrap_err().to_string().contains("fixture alias exit error"));
            } else {
                outcome.unwrap();
            }
            assert_eq!(
                destination,
                if fail { 7 } else { 20 },
                "typed caller copies aliased outs forward only on success"
            );
            assert_eq!(result, 30, "callee publishes its direct return before scope-exit failure");
        }
        assert_eq!(ALIAS_BODY_COUNT.get(), if compiled { 4 } else { 0 });
        ALIAS_EXIT_FAIL.set(false);
        drop(alias_guard);
        debugger::exercise(access, object, alias, child, alias_signature, compiled);
        CHILD.set(ptr::null_mut());
        MIDDLE.set(ptr::null_mut());
        CHILD_SIGNATURE.set(None);
        owner.shutdown().unwrap();
    }
}
