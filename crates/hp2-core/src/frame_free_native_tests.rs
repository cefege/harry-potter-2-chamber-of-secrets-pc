//! Frame-free native registration, precedence and bridge contracts.
//!
//! Synthetic natives are reflected `UFunction`s whose bindings are installed through the
//! production binder; callers are real interpreted bytecode (the bridge) and real
//! `execute_script_function` calls (the compiled path). The retail test reuses Core's actual
//! `Object.GetEnum` declaration and compares it with the retained frame adapter.
use crate::canonical_vm_native::{FrameFreeNativeSpec, FrameFreeReference, VmNativeSpec};
use crate::core_access::{CoreAccess, CoreOptions, CoreOwner, CoreProcessMode, RuntimeError, RuntimeResult};
use crate::core_frame_free_natives::CORE_FRAME_FREE_NATIVES;
use crate::core_native_catalog;
use crate::name_owner::FindName;
use crate::object_owner::{CanonicalNativeBinding, OwnedFunctionRecord};
use crate::script_call::{CallStorage, CallValue, NativeCall, OutDestination};
use hp2_abi::engine::generated::{
    self, FFrame, TArrayRaw, UBoolProperty, UEnum, UField, UFunction, UObject, UProperty, UStruct,
};
use std::{
    cell::RefCell,
    ffi::c_void,
    fs,
    mem::MaybeUninit,
    path::{Path, PathBuf},
    ptr,
};

#[path = "frame_free_native_tests/core_natives.rs"]
mod core_natives;
#[path = "frame_free_native_tests/registry_reconciliation.rs"]
mod registry_reconciliation;

const FUNC_NATIVE_FINAL: u32 = crate::class_metadata::METADATA_FUNC_NATIVE | 1;
const CPF_PARM: u32 = 0x80;
const CPF_OUT: u32 = 0x100;
const CPF_OPTIONAL: u32 = 0x10;
const CPF_RETURN: u32 = 0x400;
const CPF_CTOR_LINK: u32 = 0x40_0000;
const RETAIL_CORE_SHA: [u8; 32] = [
    0xc4, 0x80, 0xe9, 0xa6, 0xd7, 0xaf, 0xb8, 0xf3, 0x00, 0xc5, 0x81, 0xe7, 0x94, 0x59, 0xe2, 0x8d, 0x86,
    0x11, 0x68, 0x5b, 0x83, 0x27, 0x84, 0x88, 0x98, 0x24, 0x6b, 0x05, 0x6d, 0x33, 0x3d, 0x9b,
];

thread_local! { static CALLER: std::cell::Cell<Option<(usize, u32)>> = const { std::cell::Cell::new(None) }; }
thread_local! { static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }
fn record(entry: String) {
    LOG.with(|log| log.borrow_mut().push(entry));
}
fn take_log() -> Vec<String> {
    LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

thread_local! { static OUTPUT: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) }; }
/// Records each Core output line as (category, text) for tests that assert emitted diagnostics.
fn output(access: CoreAccess<'_>, category: i32, message: &[u32]) -> RuntimeResult<()> {
    let utf8 = |units: Vec<u32>| {
        units.into_iter().take_while(|&unit| unit != 0).filter_map(char::from_u32).collect::<String>()
    };
    let entry = (utf8(access.name_text(category)?), utf8(message.to_vec()));
    OUTPUT.with(|lines| lines.borrow_mut().push(entry));
    Ok(())
}
fn take_output() -> Vec<(String, String)> {
    OUTPUT.with(|lines| std::mem::take(&mut *lines.borrow_mut()))
}
fn text(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).collect()
}
fn scratch_root() -> PathBuf {
    std::env::var_os("HP2_ARTIFACT_DIR").map_or_else(std::env::temp_dir, PathBuf::from)
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut context = MaybeUninit::<crate::sha256::Sha256Context>::uninit();
    let mut digest = [0; 32];
    // SAFETY: init initializes the context and the fixture is far below u32::MAX bytes.
    unsafe {
        crate::sha256::init(context.as_mut_ptr());
        crate::sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        crate::sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest
}

/// A fixture Core owner with detached scripts and rooted metadata.
struct Fixture {
    owner: Option<CoreOwner>,
    scripts: RefCell<Vec<(*mut UFunction, Vec<u8>)>>,
    roots: RefCell<Vec<*mut UObject>>,
}

impl Fixture {
    fn open(root: &Path, system_ini: PathBuf, user_ini: PathBuf) -> Self {
        Self::open_with(root, system_ini, user_ini, Vec::new())
    }

    fn open_with(root: &Path, system_ini: PathBuf, user_ini: PathBuf, command_line: Vec<u32>) -> Self {
        // SAFETY: the fixture constructs trusted function metadata and bytecode.
        let owner = unsafe {
            CoreOwner::new_for_script_fixtures(
                CoreOptions {
                    content_profile: None,
                    data_root: root.to_owned(),
                    system_ini,
                    user_ini,
                    command_line,
                    output,
                    log_file: None,
                },
                &[],
                None,
            )
        }
        .unwrap();
        owner.access().set_process_mode(CoreProcessMode {
            is_client: true,
            is_scriptable: true,
            ..CoreProcessMode::default()
        });
        Self { owner: Some(owner), scripts: RefCell::new(Vec::new()), roots: RefCell::new(Vec::new()) }
    }

    fn synthetic(tag: &str) -> Self {
        let root = scratch_root();
        Self::open(
            &root,
            root.join(format!("frame-free-{tag}-system.ini")),
            root.join(format!("frame-free-{tag}-user.ini")),
        )
    }

    fn access(&self) -> CoreAccess<'_> {
        self.owner.as_ref().unwrap().access()
    }

    fn detach(&self) {
        let access = self.owner.as_ref().map(CoreOwner::access);
        for (function, _) in self.scripts.borrow_mut().drain(..) {
            // SAFETY: the function is rooted and its script points into the Vec dropped with this entry.
            unsafe {
                (*function.cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            }
        }
        if let Some(access) = access {
            for root in self.roots.borrow_mut().drain(..) {
                access.remove_root(root);
            }
        }
    }

    fn finish(mut self) {
        self.detach();
        self.owner.take().unwrap().shutdown().unwrap();
    }

    fn root(&self, object: *mut UObject) {
        // SAFETY: object is a live canonical record of this owner.
        unsafe {
            self.access().add_root(object);
        }
        self.roots.borrow_mut().push(object);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.detach();
    }
}

#[derive(Clone, Copy)]
struct Prop {
    kind: &'static str,
    name: &'static str,
    flags: u32,
    size: i32,
    mask: u32,
}
const fn int(name: &'static str, flags: u32) -> Prop {
    Prop { kind: "IntProperty", name, flags, size: 4, mask: 0 }
}
const fn name_prop(name: &'static str, flags: u32) -> Prop {
    Prop { kind: "NameProperty", name, flags, size: 4, mask: 0 }
}
const fn string(name: &'static str, flags: u32) -> Prop {
    Prop { kind: "StrProperty", name, flags: flags | CPF_CTOR_LINK, size: 16, mask: 0 }
}
const fn boolean(name: &'static str, flags: u32, mask: u32) -> Prop {
    Prop { kind: "BoolProperty", name, flags, size: 4, mask }
}

/// Constructs a function with the reflected parameter layout the loader would produce.
fn make_function(
    fixture: &Fixture,
    outer: *mut UObject,
    name: &str,
    i_native: u16,
    flags: u32,
    props: &[Prop],
) -> *mut UFunction {
    let access = fixture.access();
    // SAFETY: all records are canonical and owned by this fixture's Core owner.
    unsafe {
        let function = access
            .construct_object(
                access.native_class("Function").unwrap(),
                outer,
                access.intern_str(name, FindName::Add).unwrap(),
                0x4000,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        fixture.root(function.cast());
        let (mut previous, mut offset, mut parms, mut count, mut result) =
            (ptr::null_mut::<UProperty>(), 0_i32, 0_i32, 0_i32, u16::MAX);
        for prop in props {
            let property = access
                .construct_object(
                    access.native_class(prop.kind).unwrap(),
                    function.cast(),
                    access.intern_str(prop.name, FindName::Add).unwrap(),
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).array_dim = 1;
            (*property).element_size = prop.size;
            (*property).offset = offset;
            (*property).property_flags = prop.flags;
            if prop.mask != 0 {
                assert_eq!(prop.kind, "BoolProperty", "only Boolean records contain a bit-mask field");
                (*property.cast::<UBoolProperty>()).bit_mask = prop.mask;
            }
            if previous.is_null() {
                (*function.cast::<UStruct>()).children = property.cast();
                (*function.cast::<UStruct>()).constructor_link = property.cast();
            } else {
                (*previous.cast::<UField>()).next = property.cast();
                (*previous).constructor_link_next = property.cast();
            }
            if prop.flags & CPF_PARM != 0 {
                parms = offset + prop.size;
                count += 1;
            }
            if prop.flags & CPF_RETURN != 0 {
                result = u16::try_from(offset).unwrap();
            }
            offset += prop.size;
            previous = property;
        }
        (*function).function_flags = flags;
        (*function).i_native = i_native;
        (*function).num_parms = count.try_into().unwrap();
        (*function).parms_size = parms.try_into().unwrap();
        (*function).return_value_offset = result;
        (*function.cast::<UStruct>()).properties_size = offset;
        (*function.cast::<UStruct>()).properties_align = 4;
        function
    }
}

fn nth_property(function: *mut UFunction, index: usize) -> *mut UProperty {
    // SAFETY: the function's children chain was built by `make_function`.
    let mut field = unsafe { (*function.cast::<UStruct>()).children.cast::<UField>() };
    for _ in 0..index {
        field = unsafe { (*field).next.cast() };
    }
    field.cast()
}

#[derive(Clone, Copy)]
enum Arg {
    Local(usize),
    BoolLocal(usize),
    Omitted,
    Int(i32),
    Object(*mut UObject),
    NoObject,
}
fn push_local(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_LocalVariable as u8);
    // SAFETY: the property belongs to the live fixture function.
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}

/// Builds a caller whose body calls `target` with `args`, optionally returning its value.
fn make_caller(
    fixture: &Fixture,
    outer: *mut UObject,
    name: &str,
    props: &[Prop],
    target: *mut UFunction,
    args: &[Arg],
    returns: bool,
) -> *mut UFunction {
    let caller = make_function(fixture, outer, name, 0, 2, props);
    let mut code = Vec::new();
    if returns {
        code.push(crate::expression_archive::token::RETURN);
    }
    code.push(generated::EX_FinalFunction as u8);
    // SAFETY: the target is a live canonical function.
    code.extend(unsafe { (*target.cast::<UObject>()).index }.to_le_bytes());
    for arg in args {
        match *arg {
            Arg::Local(index) => push_local(&mut code, nth_property(caller, index)),
            Arg::BoolLocal(index) => {
                code.push(generated::EX_BoolVariable as u8);
                push_local(&mut code, nth_property(caller, index));
            }
            Arg::Omitted => code.push(generated::EX_Nothing as u8),
            Arg::Int(value) => {
                code.push(generated::EX_IntConst as u8);
                code.extend(value.to_le_bytes());
            }
            Arg::Object(object) => {
                code.push(generated::EX_ObjectConst as u8);
                code.extend(unsafe { (*object).index }.to_le_bytes());
            }
            Arg::NoObject => code.push(generated::EX_NoObject as u8),
        }
    }
    code.extend([
        generated::EX_EndFunctionParms as u8,
        crate::expression_archive::token::RETURN,
        generated::EX_Nothing as u8,
    ]);
    attach_script(fixture, caller, code);
    caller
}

fn attach_script(fixture: &Fixture, function: *mut UFunction, mut code: Vec<u8>) {
    // SAFETY: the Vec's heap buffer is retained by the fixture until `detach`.
    unsafe {
        (*function.cast::<UStruct>()).script = TArrayRaw {
            data: code.as_mut_ptr().cast(),
            num: code.len().try_into().unwrap(),
            max: code.len().try_into().unwrap(),
        };
    }
    fixture.scripts.borrow_mut().push((function, code));
}

unsafe fn noop(_: CoreAccess<'_>, _: *mut UObject, _: &mut NativeCall<'_>) -> RuntimeResult<()> {
    Ok(())
}
unsafe fn frame_noop(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut FFrame,
    _: *mut c_void,
) -> RuntimeResult<()> {
    Ok(())
}
const fn spec(class: &'static str, function: &'static str, index: Option<u16>) -> FrameFreeNativeSpec {
    FrameFreeNativeSpec {
        class_name: class,
        function_name: function,
        native_index: index,
        handler: noop,
        default_for: None,
    }
}

#[test]
fn registration_is_additive_and_refuses_duplicates() {
    static A: [FrameFreeNativeSpec; 2] =
        [spec("Object", "Alpha", Some(7101)), spec("Package", "Alpha", Some(7101))];
    static B: [FrameFreeNativeSpec; 1] = [spec("Object", "Beta", None)];
    static CASE_DUPLICATE: [FrameFreeNativeSpec; 1] = [spec("object", "ALPHA", Some(7101))];
    static CORE_DUPLICATE: [FrameFreeNativeSpec; 1] = [spec("Object", "GetEnum", None)];
    static SELF_DUPLICATE: [FrameFreeNativeSpec; 2] =
        [spec("Object", "Gamma", None), spec("Object", "Gamma", None)];
    let fixture = Fixture::synthetic("registration");
    let access = fixture.access();
    access.register_frame_free_natives(&[]).unwrap();
    access.register_frame_free_natives(&A).unwrap();
    access.register_frame_free_natives(&B).unwrap();
    for (label, catalog) in [
        ("same catalog", &A[..]),
        ("case-insensitive identity", &CASE_DUPLICATE[..]),
        ("Core-owned identity", &CORE_DUPLICATE[..]),
        ("duplicate within a catalog", &SELF_DUPLICATE[..]),
    ] {
        assert!(access.register_frame_free_natives(catalog).is_err(), "{label} must be refused");
    }
    assert_eq!(access.frame_free_catalogs().len(), 2, "refused catalogs leave no partial registration");
    assert!(
        access.frame_free_native_by_index(7101).is_some_and(|found| ptr::eq(found, &A[0])),
        "one index may be declared by several classes; the first registration answers the numeric lookup"
    );
    assert!(access.frame_free_native_by_index(7102).is_none());
    assert!(access.core_frame_free_native_by_index(7101).is_none());
    fixture.finish();
}

#[test]
fn binding_precedence_matches_the_frame_catalog() {
    static FRAME: [VmNativeSpec; 2] = [
        VmNativeSpec {
            class_name: "Package",
            function_name: "Tie",
            native_index: Some(7111),
            handler: frame_noop,
            result: crate::canonical_vm_native::VmNativeResult::Void,
        },
        VmNativeSpec {
            class_name: "Package",
            function_name: "Near",
            native_index: Some(7112),
            handler: frame_noop,
            result: crate::canonical_vm_native::VmNativeResult::Void,
        },
    ];
    static FREE: [FrameFreeNativeSpec; 5] = [
        spec("Object", "Probe", Some(7110)),
        spec("Package", "Probe", Some(7110)),
        spec("Package", "Tie", Some(7111)),
        spec("Object", "Near", Some(7112)),
        spec("Object", "Named", None),
    ];
    let core_opcode = core_native_catalog::iter().find(|candidate| candidate.opcode.is_some()).unwrap();
    let shadow: &'static [FrameFreeNativeSpec; 1] = Box::leak(Box::new([spec(
        "Package",
        "CoreShadow",
        Some(u16::try_from(core_opcode.opcode.unwrap()).unwrap()),
    )]));
    let fixture = Fixture::synthetic("precedence");
    let access = fixture.access();
    // SAFETY: both frame handlers write no result, as their descriptors declare.
    unsafe {
        access.register_vm_natives(&FRAME).unwrap();
    }
    access.register_frame_free_natives(&FREE).unwrap();
    access.register_frame_free_natives(shadow).unwrap();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let object = access.native_class("Object").unwrap().cast::<UObject>();
    let bind =
        |outer: *mut UObject, name: &str, index: u16| -> RuntimeResult<Option<CanonicalNativeBinding>> {
            let function = make_function(&fixture, outer, name, index, FUNC_NATIVE_FINAL, &[]);
            // SAFETY: the function was just constructed with its native index and flags.
            unsafe {
                access.bind_function(function)?;
                OwnedFunctionRecord::binding(function.cast())
            }
        };
    let free = |binding: Option<CanonicalNativeBinding>, expected: &'static FrameFreeNativeSpec| matches!(binding, Some(CanonicalNativeBinding::FrameFree(found)) if ptr::eq(found, expected));
    assert!(
        free(bind(package, "Probe", 7110).unwrap(), &FREE[1]),
        "the nearest declaring ancestor wins over registration order"
    );
    assert!(
        free(bind(object, "Probe", 7110).unwrap(), &FREE[0]),
        "an ancestor-declared native binds its own declaration"
    );
    assert!(
        free(bind(package, "Tie", 7111).unwrap(), &FREE[2]),
        "a frame-free entry wins an equal-distance tie"
    );
    assert!(
        matches!(bind(package, "Near", 7112).unwrap(), Some(CanonicalNativeBinding::External(_))),
        "a nearer frame entry outranks an ancestor's frame-free entry"
    );
    assert!(
        free(bind(package, "Named", 0).unwrap(), &FREE[4]),
        "name-resolved natives bind through the nearest ancestor"
    );
    let normalize = CORE_FRAME_FREE_NATIVES.iter().find(|core| core.function_name == "Normalize").unwrap();
    assert!(
        free(bind(package, "Normalize", 0).unwrap(), normalize),
        "the Core zero-index Normalize entry binds before any registered name"
    );
    let shadowed = bind(package, "CoreShadow", u16::try_from(core_opcode.opcode.unwrap()).unwrap()).unwrap();
    assert!(
        matches!(shadowed, Some(CanonicalNativeBinding::Core(native)) if std::mem::discriminant(&native) == std::mem::discriminant(&core_opcode.native)),
        "a Core opcode is resolved by the Core catalog before any registered external"
    );
    assert!(
        free(bind(package, "GetEnum", 0).unwrap(), &CORE_FRAME_FREE_NATIVES[0]),
        "Core's own frame-free entry outranks its frame catalog"
    );
    assert!(bind(package, "NoSuchNative", 0).unwrap().is_none(), "an unmatched named native stays unbound");
    let error = bind(package, "NoSuchIndexed", 7999).unwrap_err();
    assert!(error.to_string().contains("Unrecognized Core native function"), "{error}");
    fixture.finish();
}

// ---- bridge: Sum(int A, optional int B, out int C) -> int -----------------------------------

unsafe fn sum(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let presence = (0..3).map(|argument| call.is_present(argument)).collect::<RuntimeResult<Vec<_>>>()?;
    record(format!("sum presence {presence:?}"));
    CALLER.with(|slot| slot.set(call.caller().map(|caller| (caller.node as usize, caller.offset))));
    let a = call.int(CallValue::Argument(0), 0)?;
    if a == 99 {
        return Err(RuntimeError::new("sum before out"));
    }
    let b = if presence[1] { call.int(CallValue::Argument(1), 0)? } else { 100 };
    call.set_int(CallValue::Argument(2), 0, a + b)?;
    if a < 0 {
        return Err(RuntimeError::new("sum after out"));
    }
    call.set_int(CallValue::Return, 0, a * 1000 + b)
}
unsafe fn flip(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let value = call.boolean(CallValue::Argument(0), 0)?;
    call.set_boolean(CallValue::Argument(1), 0, !value)
}
unsafe fn shout(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let value = call.string(CallValue::Argument(0), 0)?;
    call.set_string(CallValue::Argument(1), 0, &value)?;
    if value.len() > 100 { Err(RuntimeError::new("shout failure")) } else { Ok(()) }
}
static BRIDGE: [FrameFreeNativeSpec; 3] = [
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "Sum",
        native_index: Some(7001),
        handler: sum,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "Flip",
        native_index: Some(7002),
        handler: flip,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "Shout",
        native_index: Some(7003),
        handler: shout,
        default_for: None,
    },
];
const SUM_PROPS: [Prop; 4] = [
    int("A", CPF_PARM),
    int("B", CPF_PARM | CPF_OPTIONAL),
    int("C", CPF_PARM | CPF_OUT),
    int("ReturnValue", CPF_PARM | CPF_RETURN),
];
const CALLER_PROPS: [Prop; 4] =
    [int("A", CPF_PARM), int("B", CPF_PARM), int("C", CPF_PARM), int("ReturnValue", CPF_PARM | CPF_RETURN)];

#[derive(Debug, PartialEq)]
struct Outcome {
    error: Option<(Vec<u32>, Vec<u32>)>,
    c: i32,
    ret: Option<i32>,
    log: Vec<String>,
}

fn error_pair(error: &RuntimeError) -> (Vec<u32>, Vec<u32>) {
    (error.diagnostic().to_vec(), error.context().first().cloned().unwrap_or_default())
}

#[test]
fn sum_matches_through_interpreted_and_compiled_callers() {
    let fixture = Fixture::synthetic("sum");
    let access = fixture.access();
    access.register_frame_free_natives(&BRIDGE).unwrap();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let native = make_function(&fixture, package, "Sum", 7001, FUNC_NATIVE_FINAL, &SUM_PROPS);
    // SAFETY: the native function is complete; rebinding publishes the registered entry.
    unsafe {
        access.bind_function(native).unwrap();
    }
    assert!(matches!(unsafe { OwnedFunctionRecord::binding(native.cast()) }.unwrap(),
        Some(CanonicalNativeBinding::FrameFree(found)) if ptr::eq(found, &BRIDGE[0])));
    let with_b = make_caller(
        &fixture,
        package,
        "RunSum",
        &CALLER_PROPS,
        native,
        &[Arg::Local(0), Arg::Local(1), Arg::Local(2)],
        true,
    );
    let without_b = make_caller(
        &fixture,
        package,
        "RunSumNoB",
        &CALLER_PROPS,
        native,
        &[Arg::Local(0), Arg::Omitted, Arg::Local(2)],
        true,
    );
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    let signature = access.reflected_script_signature(native).unwrap();
    assert!(
        ptr::eq(signature, access.reflected_script_signature(native).unwrap()),
        "signatures are interned and cached"
    );
    assert_eq!((signature.parms_size, signature.num_parms, signature.return_value_offset), (16, 4, 12));

    let interpreted = |caller: *mut UFunction, a: i32, b: i32, c: i32| {
        let mut parameters = [a, b, c, -1];
        let mut result = -1_i32;
        take_log();
        // SAFETY: the caller's parameter prefix and result are initialized IntProperty slots.
        let outcome = unsafe {
            access.execute_event(receiver, caller, parameters.as_mut_ptr().cast(), (&raw mut result).cast())
        };
        Outcome {
            error: outcome.as_ref().err().map(error_pair),
            c: parameters[2],
            ret: outcome.is_ok().then_some(result),
            log: take_log(),
        }
    };
    let compiled = |present_b: bool, a: i32, b: i32, c: i32| {
        let mut parameters = [a, b, c, 0];
        let mut copyback = c;
        let presence = [true, present_b, true];
        let destinations = [OutDestination {
            argument: 2,
            storage: CallStorage { address: (&raw mut copyback).cast(), len: 4 },
            bit_mask: 0,
        }];
        take_log();
        // SAFETY: storage outlives the synchronous call and matches the reflected signature.
        let outcome = unsafe {
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 16 },
                None,
                &presence,
                &destinations,
            )
            .unwrap();
            access.execute_script_function(receiver, native, &mut call)
        };
        Outcome {
            error: outcome.as_ref().err().map(error_pair),
            c: copyback,
            ret: outcome.is_ok().then_some(parameters[3]),
            log: take_log(),
        }
    };
    let context = text("Core native FrameFree(Package.Sum) (7001)");
    let cases: [(&str, bool, i32, i32, Outcome); 5] = [
        (
            "explicit B",
            true,
            5,
            7,
            Outcome {
                error: None,
                c: 12,
                ret: Some(5007),
                log: vec!["sum presence [true, true, true]".into()],
            },
        ),
        (
            "explicit zero B is present",
            true,
            5,
            0,
            Outcome {
                error: None,
                c: 5,
                ret: Some(5000),
                log: vec!["sum presence [true, true, true]".into()],
            },
        ),
        (
            "omitted B takes the native default",
            false,
            5,
            7,
            Outcome {
                error: None,
                c: 105,
                ret: Some(5100),
                log: vec!["sum presence [true, false, true]".into()],
            },
        ),
        (
            "error after the out write keeps it visible",
            true,
            -1,
            7,
            Outcome {
                error: Some((text("sum after out"), context.clone())),
                c: 6,
                ret: None,
                log: vec!["sum presence [true, true, true]".into()],
            },
        ),
        (
            "error before the out write leaves the copy-in value",
            true,
            99,
            7,
            Outcome {
                error: Some((text("sum before out"), context.clone())),
                c: 77,
                ret: None,
                log: vec!["sum presence [true, true, true]".into()],
            },
        ),
    ];
    for (label, present_b, a, b, expected) in cases {
        let caller = if present_b { with_b } else { without_b };
        CALLER.with(|slot| slot.set(None));
        let via_bytecode = interpreted(caller, a, b, 77);
        let recorded = CALLER.with(|slot| slot.get()).expect("interpreted bridge records its caller");
        assert_eq!(recorded.0, caller as usize, "interpreted caller function: {label}");
        assert!(recorded.1 > 0, "interpreted caller offset follows the consumed arguments: {label}");
        CALLER.with(|slot| slot.set(Some((1, 1))));
        let via_compiled = compiled(present_b, a, if present_b { b } else { 0 }, 77);
        assert_eq!(
            CALLER.with(|slot| slot.get()),
            None,
            "a compiled caller records none unless it sets one: {label}"
        );
        assert_eq!(via_bytecode, expected, "interpreted bridge: {label}");
        assert_eq!(via_compiled, expected, "compiled caller: {label}");
    }
    fixture.finish();
}

unsafe fn named_plus_one(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let a = call.int(CallValue::Argument(0), 0)?;
    record(format!("named {a}"));
    if a < 0 {
        return Err(RuntimeError::new("named failure"));
    }
    call.set_int(CallValue::Return, 0, a + 1)
}
static NAMED: [FrameFreeNativeSpec; 1] = [FrameFreeNativeSpec {
    class_name: "Package",
    function_name: "NamedPlusOne",
    native_index: None,
    handler: named_plus_one,
    default_for: None,
}];

/// A name-bound native (index 0) must run through event dispatch, interpreted bytecode and a
/// compiled caller; there is no numeric declaration to look it up by.
#[test]
fn named_native_runs_through_event_bytecode_and_compiled_callers() {
    let fixture = Fixture::synthetic("named");
    let access = fixture.access();
    access.register_frame_free_natives(&NAMED).unwrap();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let props = [int("A", CPF_PARM), int("ReturnValue", CPF_PARM | CPF_RETURN)];
    let native = make_function(&fixture, package, "NamedPlusOne", 0, FUNC_NATIVE_FINAL, &props);
    unsafe {
        access.bind_function(native).unwrap();
    }
    assert!(matches!(unsafe { OwnedFunctionRecord::binding(native.cast()) }.unwrap(),
        Some(CanonicalNativeBinding::FrameFree(found)) if ptr::eq(found, &NAMED[0])));
    let caller = make_caller(&fixture, package, "RunNamed", &props, native, &[Arg::Local(0)], true);
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    let signature = access.reflected_script_signature(native).unwrap();
    let context = text("Core native FrameFree(Package.NamedPlusOne) (0)");
    for (a, expected) in [(4, Some(5)), (-1, None)] {
        let run = |function: *mut UFunction| {
            let mut parameters = [a, -9];
            let mut result = -9_i32;
            take_log();
            let outcome = unsafe {
                access.execute_event(
                    receiver,
                    function,
                    parameters.as_mut_ptr().cast(),
                    (&raw mut result).cast(),
                )
            };
            (outcome.as_ref().err().map(error_pair), outcome.is_ok().then_some(result), take_log())
        };
        let want_error = expected.is_none().then(|| (text("named failure"), context.clone()));
        let log = vec![format!("named {a}")];
        assert_eq!(
            run(native),
            (want_error.clone(), expected, log.clone()),
            "event dispatch of the named native (a={a})"
        );
        assert_eq!(
            run(caller),
            (want_error.clone(), expected, log.clone()),
            "interpreted bytecode call (a={a})"
        );
        let mut parameters = [a, 0];
        take_log();
        let outcome = unsafe {
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 8 },
                None,
                &[true],
                &[],
            )
            .unwrap();
            access.execute_script_function(receiver, native, &mut call)
        };
        assert_eq!(
            (outcome.as_ref().err().map(error_pair), outcome.is_ok().then_some(parameters[1]), take_log()),
            (want_error, expected, log),
            "compiled caller (a={a})"
        );
    }
    fixture.finish();
}

unsafe fn poke(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let a = call.int(CallValue::Argument(0), 0)?;
    let before = call.int(CallValue::Argument(1), 0)?;
    record(format!("poke {a} sees {before}"));
    call.set_int(CallValue::Argument(1), 0, a * 2)?;
    if a < 0 { Err(RuntimeError::new("poke after write")) } else { Ok(()) }
}
static POKE: [FrameFreeNativeSpec; 1] = [FrameFreeNativeSpec {
    class_name: "Package",
    function_name: "Poke",
    native_index: Some(7004),
    handler: poke,
    default_for: None,
}];
static POKE_REFERENCES: [FrameFreeReference; 1] = [FrameFreeReference { spec: &POKE[0], arguments: 0b10 }];

/// `Poke(int A, int B)` declares B as a plain parameter but writes through the caller's variable,
/// as the original by-reference struct natives did.
#[test]
fn undeclared_reference_argument_writes_through_the_caller_variable() {
    let fixture = Fixture::synthetic("poke");
    let access = fixture.access();
    access.register_frame_free_natives(&POKE).unwrap();
    assert!(
        access.register_frame_free_references(&NOT_REGISTERED_REFERENCES).is_err(),
        "an unregistered spec is refused"
    );
    access.register_frame_free_references(&POKE_REFERENCES).unwrap();
    assert!(access.register_frame_free_references(&POKE_REFERENCES).is_err(), "a table registers once");
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let props = [int("A", CPF_PARM), int("B", CPF_PARM)];
    let native = make_function(&fixture, package, "Poke", 7004, FUNC_NATIVE_FINAL, &props);
    unsafe {
        access.bind_function(native).unwrap();
    }
    let caller =
        make_caller(&fixture, package, "RunPoke", &props, native, &[Arg::Local(0), Arg::Local(1)], false);
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    let signature = access.reflected_script_signature(native).unwrap();
    let context = text("Core native FrameFree(Package.Poke) (7004)");
    for (a, error) in [(21, false), (-3, true)] {
        let expected_error = error.then(|| (text("poke after write"), context.clone()));
        let log = vec![format!("poke {a} sees 5")];
        let mut parameters = [a, 5];
        take_log();
        let outcome = unsafe {
            access.execute_event(receiver, caller, parameters.as_mut_ptr().cast(), ptr::null_mut())
        };
        assert_eq!(outcome.as_ref().err().map(error_pair), expected_error, "interpreted error (a={a})");
        assert_eq!(
            (parameters[1], take_log()),
            (a * 2, log.clone()),
            "interpreted: the caller's local holds the write (a={a})"
        );

        let mut storage = [a, 5];
        let mut variable = 5_i32;
        let destinations = [OutDestination {
            argument: 1,
            storage: CallStorage { address: (&raw mut variable).cast(), len: 4 },
            bit_mask: 0,
        }];
        // The caller's variable is the copy-in source, as for an out argument.
        storage[1] = variable;
        let outcome = unsafe {
            let mut call = NativeCall::new_with_references(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: 8 },
                None,
                &[true, true],
                &destinations,
                0b10,
            )
            .unwrap();
            access.execute_script_function(receiver, native, &mut call)
        };
        assert_eq!(outcome.as_ref().err().map(error_pair), expected_error, "compiled error (a={a})");
        assert_eq!((variable, take_log()), (a * 2, log), "compiled: the destination holds the write (a={a})");
    }
    let mut storage = [1, 5];
    let mut variable = 0_i32;
    let destinations = [OutDestination {
        argument: 1,
        storage: CallStorage { address: (&raw mut variable).cast(), len: 4 },
        bit_mask: 0,
    }];
    assert!(
        unsafe {
            NativeCall::new(
                signature,
                CallStorage { address: storage.as_mut_ptr().cast(), len: 8 },
                None,
                &[true, true],
                &destinations,
            )
        }
        .is_err(),
        "a destination on an argument that is neither out nor a registered reference is refused"
    );
    let mut call = unsafe {
        NativeCall::new_with_references(
            signature,
            CallStorage { address: storage.as_mut_ptr().cast(), len: 8 },
            None,
            &[true, true],
            &[],
            0b1,
        )
        .unwrap()
    };
    let error = unsafe { access.execute_script_function(receiver, native, &mut call) }.unwrap_err();
    assert!(error.to_string().contains("does not take by reference"), "{error}");
    fixture.finish();
}
static NOT_REGISTERED_REFERENCES: [FrameFreeReference; 1] =
    [FrameFreeReference { spec: &BRIDGE_NOT_REGISTERED, arguments: 1 }];
static BRIDGE_NOT_REGISTERED: FrameFreeNativeSpec = FrameFreeNativeSpec {
    class_name: "Package",
    function_name: "Nope",
    native_index: Some(7099),
    handler: poke,
    default_for: None,
};

/// A native reached through a lowered call and through a script callback must equal the
/// interpreted bridge: same prefix/result writes, error diagnostic and first context, and the
/// callback's calling frame is the diagnostic caller.
#[test]
fn natives_run_through_lowered_calls_and_script_callbacks() {
    let fixture = Fixture::synthetic("lowered");
    let access = fixture.access();
    access.register_frame_free_natives(&BRIDGE).unwrap();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let native = make_function(&fixture, package, "Sum", 7001, FUNC_NATIVE_FINAL, &SUM_PROPS);
    unsafe {
        access.bind_function(native).unwrap();
    }
    let caller = make_caller(
        &fixture,
        package,
        "RunSum",
        &CALLER_PROPS,
        native,
        &[Arg::Local(0), Arg::Local(1), Arg::Local(2)],
        true,
    );
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    let context = text("Core native FrameFree(Package.Sum) (7001)");
    let log = vec!["sum presence [true, true, true]".to_string()];
    let cases = [
        (5, 7, Outcome { error: None, c: 12, ret: Some(5007), log: log.clone() }),
        (
            -1,
            7,
            Outcome {
                error: Some((text("sum after out"), context.clone())),
                c: 6,
                ret: None,
                log: log.clone(),
            },
        ),
        (
            99,
            7,
            Outcome {
                error: Some((text("sum before out"), context.clone())),
                c: 77,
                ret: None,
                log: log.clone(),
            },
        ),
    ];
    for (a, b, expected) in cases {
        let mut parameters = [a, b, 77, -1];
        let mut result = -1_i32;
        take_log();
        let outcome = unsafe {
            access.execute_event(receiver, caller, parameters.as_mut_ptr().cast(), (&raw mut result).cast())
        };
        let interpreted = Outcome {
            error: outcome.as_ref().err().map(error_pair),
            c: parameters[2],
            ret: outcome.is_ok().then_some(result),
            log: take_log(),
        };
        assert_eq!(interpreted, expected, "interpreted bridge (a={a})");

        let mut parameters = [a, b, 77, -1];
        let mut result = -1_i32;
        take_log();
        CALLER.with(|slot| slot.set(Some((1, 1))));
        let outcome = unsafe {
            access.execute_lowered_script_function(
                receiver,
                native,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 16 },
                (&raw mut result).cast(),
                || panic!("a native has no source body"),
            )
        };
        let lowered = Outcome {
            error: outcome.as_ref().err().map(error_pair),
            c: parameters[2],
            ret: outcome.is_ok().then_some(result),
            log: take_log(),
        };
        assert_eq!(lowered, expected, "lowered call (a={a})");
        assert_eq!(CALLER.with(|slot| slot.get()), None, "a lowered caller supplies no calling frame");

        let mut parameters = [a, b, 77, -1];
        let mut result = -1_i32;
        // SAFETY: only node/object/code are read; the code pointer sits inside the caller's script.
        let mut frame: FFrame = unsafe { std::mem::zeroed() };
        frame.node = caller.cast();
        frame.object = receiver.cast();
        frame.code = unsafe { (*caller.cast::<UStruct>()).script.data.cast::<u8>().add(3) };
        take_log();
        let outcome = unsafe {
            access.execute_script_callback(
                &raw mut frame,
                receiver,
                native,
                parameters.as_mut_ptr().cast(),
                (&raw mut result).cast(),
            )
        };
        let callback = Outcome {
            error: outcome.as_ref().err().map(error_pair),
            c: parameters[2],
            ret: outcome.is_ok().then_some(result),
            log: take_log(),
        };
        assert_eq!(callback, expected, "script callback (a={a})");
        assert_eq!(
            CALLER.with(|slot| slot.get()),
            Some((caller as usize, 3)),
            "the callback's frame is the diagnostic caller"
        );
    }
    fixture.finish();
}

#[test]
fn packed_bool_out_copyback_uses_the_destination_mask() {
    let fixture = Fixture::synthetic("flip");
    let access = fixture.access();
    access.register_frame_free_natives(&BRIDGE).unwrap();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let native = make_function(
        &fixture,
        package,
        "Flip",
        7002,
        FUNC_NATIVE_FINAL,
        &[boolean("In", CPF_PARM, 1), boolean("Out", CPF_PARM | CPF_OUT, 1)],
    );
    unsafe {
        access.bind_function(native).unwrap();
    }
    let caller = make_caller(
        &fixture,
        package,
        "RunFlip",
        &[boolean("In", CPF_PARM, 2), boolean("Out", CPF_PARM, 4)],
        native,
        &[Arg::BoolLocal(0), Arg::BoolLocal(1)],
        false,
    );
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    let signature = access.reflected_script_signature(native).unwrap();
    for (input, expected) in [(true, 0x8000_0001_u32), (false, 0x8000_0005)] {
        let mut parameters = [if input { 2_u32 } else { 0 }, 0x8000_0001];
        unsafe {
            access.execute_event(receiver, caller, parameters.as_mut_ptr().cast(), ptr::null_mut()).unwrap();
        }
        assert_eq!(parameters[1], expected, "interpreted bridge flips only the caller's bit (input {input})");
        let mut prefix = [u32::from(input), 0];
        let mut copyback = 0x8000_0001_u32;
        let destinations = [OutDestination {
            argument: 1,
            storage: CallStorage { address: (&raw mut copyback).cast(), len: 4 },
            bit_mask: 4,
        }];
        let mut call = unsafe {
            NativeCall::new(
                signature,
                CallStorage { address: prefix.as_mut_ptr().cast(), len: 8 },
                None,
                &[true, true],
                &destinations,
            )
            .unwrap()
        };
        unsafe {
            access.execute_script_function(receiver, native, &mut call).unwrap();
        }
        assert_eq!(copyback, expected, "compiled caller flips only the destination bit (input {input})");
    }
    fixture.finish();
}

fn string_words(array: &TArrayRaw) -> Vec<u32> {
    if array.data.is_null() || array.num <= 0 {
        return Vec::new();
    }
    // SAFETY: a non-empty canonical FString owns `num` units including its terminator.
    unsafe { std::slice::from_raw_parts(array.data.cast::<u32>(), array.num as usize) }
        .iter()
        .copied()
        .take_while(|&unit| unit != 0)
        .collect()
}

#[cfg(target_os = "macos")]
fn heap_bytes_in_use() -> usize {
    #[repr(C)]
    #[derive(Default)]
    struct MallocStatistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut c_void, statistics: *mut MallocStatistics);
    }
    let mut statistics = MallocStatistics::default();
    // SAFETY: a null zone aggregates every zone into the caller's structure.
    unsafe {
        malloc_zone_statistics(ptr::null_mut(), &raw mut statistics);
    }
    statistics.size_in_use
}

#[test]
fn string_arguments_are_released_on_success_and_error() {
    let fixture = Fixture::synthetic("shout");
    let access = fixture.access();
    access.register_frame_free_natives(&BRIDGE).unwrap();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let native = make_function(
        &fixture,
        package,
        "Shout",
        7003,
        FUNC_NATIVE_FINAL,
        &[string("S", CPF_PARM), string("T", CPF_PARM | CPF_OUT)],
    );
    unsafe {
        access.bind_function(native).unwrap();
    }
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    // The string argument is a bytecode literal; T is the caller's local lvalue.
    let make = |fixture: &Fixture, name: &str, value: &str| {
        let caller = make_function(fixture, package, name, 0, 2, &[string("T", CPF_PARM)]);
        let mut code = vec![generated::EX_FinalFunction as u8];
        code.extend(unsafe { (*native.cast::<UObject>()).index }.to_le_bytes());
        code.push(generated::EX_StringConst as u8);
        code.extend(value.bytes());
        code.push(0);
        push_local(&mut code, nth_property(caller, 0));
        code.extend([
            generated::EX_EndFunctionParms as u8,
            crate::expression_archive::token::RETURN,
            generated::EX_Nothing as u8,
        ]);
        attach_script(fixture, caller, code);
        caller
    };
    let short = make(&fixture, "RunShort", "hello");
    let long_text = "x".repeat(32 * 1024);
    let long = make(&fixture, "RunLong", &long_text);
    let run = |caller: *mut UFunction| {
        let mut parameters = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
        let outcome =
            unsafe { access.execute_event(receiver, caller, (&raw mut parameters).cast(), ptr::null_mut()) };
        let value = string_words(&parameters);
        // SAFETY: the copied-back FString storage came from Core's libc-backed array allocator.
        unsafe {
            libc::free(parameters.data.cast());
        }
        (outcome, value)
    };
    let (outcome, value) = run(short);
    outcome.unwrap();
    assert_eq!(value, text("hello"), "an out string is copied back on success");
    let (outcome, value) = run(long);
    let error = outcome.unwrap_err();
    assert_eq!(error.diagnostic(), text("shout failure"));
    assert_eq!(
        error.context().first().cloned().unwrap_or_default(),
        text("Core native FrameFree(Package.Shout) (7003)")
    );
    // A bytecode string literal is evaluated into the VM's 1024-TCHAR scratch (vm_frame.rs), so the bridge sees 1023 units.
    assert_eq!(value.len(), 1023, "an out string written before the error remains visible");
    #[cfg(target_os = "macos")]
    {
        let before = heap_bytes_in_use();
        for _ in 0..256 {
            let _ = run(long);
        }
        let growth = heap_bytes_in_use().saturating_sub(before);
        assert!(
            growth < 2 * 1024 * 1024,
            "256 failing calls retained {growth} bytes; the marshalled 32 KiB string must be released"
        );
    }
    fixture.finish();
}

// ---- retail: Core's actual Object.GetEnum --------------------------------------------------

/// Verbatim copy of the retired `Object.GetEnum` frame arm (`core_vm.rs`, `VmSystemOp::GetEnum`).
unsafe fn frozen_get_enum_frame_arm(
    access: CoreAccess<'_>,
    _: *mut UObject,
    frame: *mut FFrame,
    result: *mut c_void,
) -> RuntimeResult<()> {
    unsafe {
        result.cast::<i32>().write(0);
    }
    let mut enumeration = ptr::null_mut::<UObject>();
    let mut index = 0_i32;
    // SAFETY: the bridge's frame is live and the destinations are typed locals.
    unsafe {
        crate::canonical_vm_native::step_argument(access, frame, (&raw mut enumeration).cast())?;
        crate::canonical_vm_native::step_argument(access, frame, (&raw mut index).cast())?;
        crate::canonical_vm_native::finish_arguments(access, frame)?;
    }
    let enum_class = access.native_class("Enum")?;
    if !enumeration.is_null()
        && unsafe { crate::object_model::is_a(enumeration.cast(), enum_class.cast()) }
        && index >= 0
    {
        let names = unsafe { &(*enumeration.cast::<UEnum>()).names };
        let (count, data) = { (names.num, names.data.cast::<i32>()) };
        if index < count && !data.is_null() {
            unsafe {
                result.cast::<i32>().write(data.add(index as usize).read_unaligned());
            }
        }
    }
    Ok(())
}

static FROZEN_GET_ENUM: VmNativeSpec = VmNativeSpec {
    class_name: "Object",
    function_name: "GetEnum",
    native_index: None,
    handler: frozen_get_enum_frame_arm,
    result: crate::canonical_vm_native::VmNativeResult::Plain { size: 4, align: 4 },
};

#[derive(Debug, PartialEq)]
struct EnumOutcome {
    error: Option<Vec<u32>>,
    name: i32,
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn get_enum_frame_free_matches_the_frame_adapter_for_interpreted_and_compiled_callers() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail data root"));
    let root = scratch_root().join(format!("frame-free-native-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!((core.len(), sha256(&core)), (61684, RETAIL_CORE_SHA), "retail Core.u identity");
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let fixture = Fixture::open(&root, root.join("System/System.ini"), root.join("System/User.ini"));
    let access = fixture.access();
    // SAFETY: the copied retail Core package is complete; this loads its real class metadata.
    let function = unsafe {
        access
            .static_load_class(
                access.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                1,
            )
            .unwrap();
        let function = access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text("Core.Object.GetEnum"),
                1,
            )
            .unwrap();
        function.cast::<UFunction>()
    };
    assert!(!function.is_null(), "retail Core declares Object.GetEnum");
    let spec = &CORE_FRAME_FREE_NATIVES[0];
    assert!(
        matches!(unsafe { OwnedFunctionRecord::binding(function.cast()) }.unwrap(),
        Some(CanonicalNativeBinding::FrameFree(found)) if ptr::eq(found, spec)),
        "the loaded retail function binds Core's frame-free entry"
    );

    let enumeration = unsafe {
        access.construct_object(
            access.native_class("Enum").unwrap(),
            access.native_class("Object").unwrap().cast(),
            access.intern_str("FrameFreeProbeEnum", FindName::Add).unwrap(),
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(enumeration);
    let names = ["Alpha", "Beta", "Gamma"].map(|name| access.intern_str(name, FindName::Add).unwrap());
    // SAFETY: Core releases enum name arrays through its libc-backed array allocator.
    unsafe {
        let data = libc::malloc(12).cast::<i32>();
        for (index, name) in names.iter().enumerate() {
            data.add(index).write(*name);
        }
        (*enumeration.cast::<UEnum>()).names = TArrayRaw { data: data.cast(), num: 3, max: 3 };
    }
    let receiver = unsafe {
        access.construct_object(
            access.native_class("Package").unwrap(),
            access.transient_package(),
            0,
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap();
    fixture.root(receiver);
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let signature = access.reflected_script_signature(function).unwrap();
    assert_eq!(signature.fields.len(), 3, "GetEnum(Object, int) -> Name");

    let cases: [(&str, Arg, i32, i32); 6] = [
        ("first entry", Arg::Object(enumeration), 0, names[0]),
        ("last entry", Arg::Object(enumeration), 2, names[2]),
        ("index past the end", Arg::Object(enumeration), 3, 0),
        ("negative index", Arg::Object(enumeration), -1, 0),
        ("null enum", Arg::NoObject, 1, 0),
        ("non-enum object", Arg::Object(receiver), 1, 0),
    ];
    let mut callers = Vec::new();
    for (position, (label, object, index, _)) in cases.iter().enumerate() {
        let caller = make_caller(
            &fixture,
            package,
            &format!("RunGetEnum{position}"),
            &[name_prop("ReturnValue", CPF_PARM | CPF_RETURN)],
            function,
            &[*object, Arg::Int(*index)],
            true,
        );
        callers.push((*label, caller));
    }
    let interpreted = |caller: *mut UFunction| {
        let mut parameters = 0_i32;
        let mut result = -7_i32;
        let outcome = unsafe {
            access.execute_event(receiver, caller, (&raw mut parameters).cast(), (&raw mut result).cast())
        };
        EnumOutcome { error: outcome.err().map(|error| error.diagnostic().to_vec()), name: result }
    };
    let compiled = |object: *mut UObject, index: i32| {
        let mut prefix = [0_u64; 4];
        let base = prefix.as_mut_ptr().cast::<u8>();
        let offsets = signature.fields.iter().map(|field| field.offset).collect::<Vec<_>>();
        unsafe {
            base.add(offsets[0]).cast::<*mut UObject>().write_unaligned(object);
            base.add(offsets[1]).cast::<i32>().write_unaligned(index);
        }
        let outcome = unsafe {
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: base, len: signature.properties_size },
                None,
                &[true, true],
                &[],
            )
            .unwrap();
            access.execute_script_function(receiver, function, &mut call)
        };
        EnumOutcome {
            error: outcome.err().map(|error| error.diagnostic().to_vec()),
            name: unsafe {
                base.add(usize::from(signature.return_value_offset)).cast::<i32>().read_unaligned()
            },
        }
    };
    let compiled_inputs = [enumeration, enumeration, enumeration, enumeration, ptr::null_mut(), receiver];
    let mut free = Vec::new();
    for (position, (label, caller)) in callers.iter().enumerate() {
        let expected = EnumOutcome { error: None, name: cases[position].3 };
        let outcome = interpreted(*caller);
        assert_eq!(outcome, expected, "interpreted frame-free GetEnum: {label}");
        assert_eq!(
            compiled(compiled_inputs[position], cases[position].2),
            expected,
            "compiled frame-free GetEnum: {label}"
        );
        free.push(outcome);
    }
    // The frozen frame adapter is the reference: Core's own frame arm is gone, so the same
    // retail function is rebound to a test-local copy of the original arm.
    // SAFETY: the function remains canonical; the external handler is the original frame adapter.
    unsafe {
        OwnedFunctionRecord::bind(function.cast(), Some(CanonicalNativeBinding::External(&FROZEN_GET_ENUM)));
    }
    for (position, (label, caller)) in callers.iter().enumerate() {
        assert_eq!(interpreted(*caller), free[position], "frame adapter reference: {label}");
    }
    let rejected = unsafe {
        let mut prefix = [0_u64; 4];
        let mut call = NativeCall::new(
            signature,
            CallStorage { address: prefix.as_mut_ptr().cast(), len: signature.properties_size },
            None,
            &[true, true],
            &[],
        )
        .unwrap();
        access.execute_script_function(receiver, function, &mut call)
    };
    assert!(
        rejected.unwrap_err().to_string().contains("frame-free native adapter"),
        "frame adapters stay unreachable from compiled callers"
    );
    // SAFETY: restore the production binding.
    unsafe {
        OwnedFunctionRecord::bind(function.cast(), Some(CanonicalNativeBinding::FrameFree(spec)));
    }
    fixture.finish();
}

// Synthetic state programs exercise the shared call ABI, not retail state acceptance.
thread_local! { static STATE_SCOPE_CASE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
const STATE_SCOPE_ENTRY: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.state-sum",
        legacy_offset: 0,
        body: state_scope_sum,
    };
const STATE_SCOPE_STOP: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.state-stop",
        legacy_offset: 1,
        body: state_scope_stop,
    };

unsafe fn state_scope_stop(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: &crate::script_state_runtime::StateContext,
) -> RuntimeResult<crate::script_state_runtime::StateStep> {
    Ok(crate::script_state_runtime::StateStep::Stopped)
}

unsafe fn state_scope_sum(
    access: CoreAccess<'_>,
    object: *mut UObject,
    context: &crate::script_state_runtime::StateContext,
) -> RuntimeResult<crate::script_state_runtime::StateStep> {
    use crate::script_aot::{Frame, Slot};
    // SAFETY: the native state owner retains the actual state frame, receiver and lvalue scope.
    unsafe {
        let frame = Frame::enter_state(access, object, context);
        let callee = frame.resolve_native(7001)?;
        let mode = STATE_SCOPE_CASE.get();
        let mut out = 77_i32;
        let result = frame.invoke::<i32, 16, 4>(
            callee,
            object,
            &STATE_SCOPE_ENTRY,
            &STATE_SCOPE_STOP,
            None,
            |args| {
                args.int(5)?;
                if mode == 1 {
                    args.omit()?;
                } else {
                    args.int(7)?;
                }
                args.out(Slot::Int, frame.lv((&raw mut out).cast(), "StateOut", 0))?;
                if mode == 2 {
                    access.goto_label(object, 0)?;
                }
                Ok(())
            },
            |address, _| crate::script_aot::rd::<i32>(address),
        )?;
        let b = if mode == 1 { 100 } else { 7 };
        assert_eq!((result, out), (5000 + b, 5 + b), "state-native return and ordered out copyback");
        let state = (*object).state_frame.cast::<hp2_abi::engine::generated::FStateFrame>();
        assert_eq!(
            CALLER.with(|slot| slot.get()),
            Some(((*state).node as usize, STATE_SCOPE_STOP.legacy_offset as u32)),
            "native diagnostics retain the original statement node and after-argument position"
        );
        if mode == 2 {
            assert!((*state).code.is_null(), "argument reentry must not restore the old continuation");
        }
        Ok(context.step_result())
    }
}

#[test]
fn state_scope_native_calls_preserve_results_outs_and_preempted_caller_context() {
    for mode in 0..3 {
        let fixture = Fixture::synthetic(&format!("state-scope-{mode}"));
        let access = fixture.access();
        access.register_frame_free_natives(&BRIDGE).unwrap();
        let package = access.native_class("Package").unwrap().cast::<UObject>();
        let native = make_function(&fixture, package, "Sum", 7001, FUNC_NATIVE_FINAL, &SUM_PROPS);
        // SAFETY: all metadata and the compatibility cursor storage belong to this trusted
        // fixture; the state uses the real allocation/lease/epoch owner, not an FFrame mirror.
        unsafe {
            (*native.cast::<UField>()).next = (*package.cast::<UStruct>()).children;
            (*package.cast::<UStruct>()).children = native.cast();
            access.bind_function(native).unwrap();
            let receiver = access
                .construct_object(
                    access.native_class("Package").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(receiver);
            let node = access
                .construct_object(
                    access.native_class("State").unwrap(),
                    package,
                    access.intern_str("StateScope", FindName::Add).unwrap(),
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(node);
            let script = &raw mut (*node.cast::<UStruct>()).script;
            crate::array_storage::set(
                crate::array_storage::Hp2ArraySlots {
                    data: &raw mut (*script).data,
                    num: &raw mut (*script).num,
                    max: &raw mut (*script).max,
                },
                2,
                1,
                ptr::null(),
                crate::array_storage::system_allocator(),
            )
            .unwrap();
            (*script).data.cast::<u8>().write(0x0b);
            (*script).data.cast::<u8>().add(1).write(0x08);
            access.initialize_execution(receiver).unwrap();
            let state = (*receiver).state_frame.cast::<hp2_abi::engine::generated::FStateFrame>();
            (*state).node = node.cast();
            (*state).state_node = node.cast();
            (*state).code = (*script).data.cast();
            (*crate::script_state::execution(state)).backend =
                crate::script_state_runtime::StateBackend::Native(Some(&STATE_SCOPE_ENTRY));
            STATE_SCOPE_CASE.set(mode);
            CALLER.with(|slot| slot.set(None));
            take_log();
            assert!(access.execute_script_state_step(state, ptr::null_mut()).unwrap());
            if mode != 2 {
                assert_eq!(
                    (*state).code,
                    (*script).data.cast::<u8>().add(1),
                    "unarmed native call continues at Stop"
                );
                assert!(access.execute_script_state_step(state, ptr::null_mut()).unwrap());
            }
            assert!((*state).code.is_null(), "Stop or reentrant label clearing remains authoritative");
        }
        take_log();
        CALLER.with(|slot| slot.set(None));
        STATE_SCOPE_CASE.set(0);
        fixture.finish();
    }
}

thread_local! {
    static PREEMPT_LABEL: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

unsafe fn preempt_argument(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    record("early".into());
    let caller = call.caller().expect("state argument records its original caller");
    // SAFETY: this synchronous native is running on the receiver's attached state frame.
    unsafe {
        let state = (*object).state_frame.cast::<hp2_abi::engine::generated::FStateFrame>();
        assert_eq!(caller.offset, 11, "the early call has consumed its original arguments");
        assert_eq!((*state).node.cast::<UStruct>(), caller.node, "persistent node before transition");
        assert_eq!(
            (*state).code,
            (*caller.node).script.data.cast::<u8>().add(caller.offset as usize),
            "persistent cursor before transition must expose the original call site"
        );
    }
    assert_eq!(access.goto_label(object, PREEMPT_LABEL.get())?, 1);
    call.set_int(CallValue::Return, 0, 5)
}

unsafe fn later_argument(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    record("later".into());
    call.set_int(CallValue::Return, 0, 7)
}

unsafe fn replacement_marker(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    record("replacement".into());
    Ok(())
}

static PREEMPT_NATIVES: [FrameFreeNativeSpec; 3] = [
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "PreemptArgument",
        native_index: Some(7120),
        handler: preempt_argument,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "LaterArgument",
        native_index: Some(7121),
        handler: later_argument,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "ReplacementMarker",
        native_index: Some(7122),
        handler: replacement_marker,
        default_for: None,
    },
];

fn emit_call(code: &mut Vec<u8>, function: *mut UFunction) {
    code.push(generated::EX_FinalFunction as u8);
    code.extend(unsafe { (*function.cast::<UObject>()).index }.to_le_bytes());
}

// These offsets are the bytecode positions immediately after the corresponding calls.
const PREEMPT_ENTRY: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.preempt.entry",
        legacy_offset: 0,
        body: native_preempt_sum,
    };
const PREEMPT_EARLY: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.preempt.early",
        legacy_offset: 11,
        body: state_scope_stop,
    };
const PREEMPT_LATER: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.preempt.later",
        legacy_offset: 17,
        body: state_scope_stop,
    };
const PREEMPT_SUM: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.preempt.sum",
        legacy_offset: 23,
        body: state_scope_stop,
    };

unsafe fn native_preempt_sum(
    access: CoreAccess<'_>,
    object: *mut UObject,
    context: &crate::script_state_runtime::StateContext,
) -> RuntimeResult<crate::script_state_runtime::StateStep> {
    use crate::script_aot::{Frame, Slot};
    unsafe {
        let frame = Frame::enter_state(access, object, context);
        let sum = frame.resolve_native(7001)?;
        let early = frame.resolve_native(7120)?;
        let later = frame.resolve_native(7121)?;
        let state = (*object).state_frame.cast::<hp2_abi::engine::generated::FStateFrame>();
        let out = (*state).locals.cast::<i32>();
        let result = frame.invoke::<i32, 16, 4>(
            sum,
            object,
            &PREEMPT_ENTRY,
            &PREEMPT_SUM,
            None,
            |args| {
                let a = frame.invoke::<i32, 4, 4>(
                    early,
                    object,
                    &PREEMPT_ENTRY,
                    &PREEMPT_EARLY,
                    None,
                    |_| Ok(()),
                    |address, _| crate::script_aot::rd::<i32>(address),
                )?;
                args.int(a)?;
                let b = frame.invoke::<i32, 4, 4>(
                    later,
                    object,
                    &PREEMPT_ENTRY,
                    &PREEMPT_LATER,
                    None,
                    |_| Ok(()),
                    |address, _| crate::script_aot::rd::<i32>(address),
                )?;
                args.int(b)?;
                args.out(Slot::Int, frame.lv(out.cast(), "StateOut", 0))
            },
            |address, _| crate::script_aot::rd::<i32>(address),
        )?;
        assert_eq!(result, 5007);
        Ok(context.step_result())
    }
}

#[test]
fn state_preemption_finishes_original_arguments_and_out_before_replacement() {
    for native_mode in [false, true] {
        let fixture = Fixture::synthetic(if native_mode { "preempt-native" } else { "preempt-vm" });
        let access = fixture.access();
        access.register_frame_free_natives(&BRIDGE).unwrap();
        access.register_frame_free_natives(&PREEMPT_NATIVES).unwrap();
        let package = access.native_class("Package").unwrap().cast::<UObject>();
        let sum_fn = make_function(&fixture, package, "Sum", 7001, FUNC_NATIVE_FINAL, &SUM_PROPS);
        let return_int = [int("ReturnValue", CPF_PARM | CPF_RETURN)];
        let early = make_function(&fixture, package, "PreemptArgument", 7120, FUNC_NATIVE_FINAL, &return_int);
        let later = make_function(&fixture, package, "LaterArgument", 7121, FUNC_NATIVE_FINAL, &return_int);
        let marker = make_function(&fixture, package, "ReplacementMarker", 7122, FUNC_NATIVE_FINAL, &[]);
        let locals = make_function(&fixture, package, "PreemptLocals", 0, 2, &[int("StateOut", 0)]);
        unsafe {
            for function in [sum_fn, early, later, marker] {
                (*function.cast::<UField>()).next = (*package.cast::<UStruct>()).children;
                (*package.cast::<UStruct>()).children = function.cast();
                access.bind_function(function).unwrap();
            }
            let receiver = access
                .construct_object(
                    access.native_class("Package").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(receiver);
            let node = access
                .construct_object(
                    access.native_class("State").unwrap(),
                    package,
                    access.intern_str("PreemptState", FindName::Add).unwrap(),
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(node);
            let label = access.intern_str("Replacement", FindName::Add).unwrap();
            PREEMPT_LABEL.set(label);
            let mut code = Vec::new();
            emit_call(&mut code, sum_fn);
            emit_call(&mut code, early);
            code.push(generated::EX_EndFunctionParms as u8);
            emit_call(&mut code, later);
            code.push(generated::EX_EndFunctionParms as u8);
            push_local(&mut code, nth_property(locals, 0));
            code.push(generated::EX_EndFunctionParms as u8);
            assert_eq!(code.len(), 23);
            code.push(generated::EX_Stop as u8);
            let replacement = code.len();
            emit_call(&mut code, marker);
            code.extend([generated::EX_EndFunctionParms as u8, generated::EX_Stop as u8]);
            (*node.cast::<hp2_abi::engine::generated::UState>()).label_table_offset =
                code.len().try_into().unwrap();
            code.extend(label.to_le_bytes());
            code.extend((replacement as i32).to_le_bytes());
            code.extend([0; 8]);
            let script = &raw mut (*node.cast::<UStruct>()).script;
            crate::array_storage::set(
                crate::array_storage::Hp2ArraySlots {
                    data: &raw mut (*script).data,
                    num: &raw mut (*script).num,
                    max: &raw mut (*script).max,
                },
                code.len() as i32,
                1,
                ptr::null(),
                crate::array_storage::system_allocator(),
            )
            .unwrap();
            ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast::<u8>(), code.len());
            access.initialize_execution(receiver).unwrap();
            let state = (*receiver).state_frame.cast::<hp2_abi::engine::generated::FStateFrame>();
            let mut out = 77_i32;
            (*state).node = node.cast();
            (*state).state_node = node.cast();
            (*state).code = (*script).data.cast();
            (*state).locals = (&raw mut out).cast();
            if native_mode {
                (*crate::script_state::execution(state)).backend =
                    crate::script_state_runtime::StateBackend::Native(Some(&PREEMPT_ENTRY));
            }
            take_log();
            CALLER.with(|slot| slot.set(None));
            let mut result = -1_i32;
            assert!(access.execute_script_state_step(state, (&raw mut result).cast()).unwrap());
            if !native_mode {
                assert_eq!(result, 5007);
            }
            assert_eq!(out, 12);
            assert_eq!(take_log(), ["early", "later", "sum presence [true, true, true]"]);
            assert_eq!(CALLER.with(|slot| slot.get()), Some((node as usize, 23)));
            assert_eq!((*state).code, (*script).data.cast::<u8>().add(replacement));
            assert!(access.execute_script_state_step(state, ptr::null_mut()).unwrap());
            assert_eq!(take_log(), ["replacement"]);
            (*state).locals = ptr::null_mut();
        }
        PREEMPT_LABEL.set(0);
        CALLER.with(|slot| slot.set(None));
        fixture.finish();
    }
}

unsafe fn preempt_false(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    record("condition".into());
    assert_eq!(access.goto_label(object, PREEMPT_LABEL.get())?, 1);
    call.set_int(CallValue::Return, 0, 0)
}

unsafe fn preempt_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    record("body-first".into());
    assert_eq!(access.goto_label(object, PREEMPT_LABEL.get())?, 1);
    Ok(())
}

unsafe fn old_body(_: CoreAccess<'_>, _: *mut UObject, _: &mut NativeCall<'_>) -> RuntimeResult<()> {
    record("body-second".into());
    Ok(())
}

unsafe fn test_iterator(_: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    let host = call.iteration_host().expect("interpreted iterator host");
    let mut selections = 0;
    host(&mut || {
        selections += 1;
        record(format!("select {selections}"));
        Ok(selections <= 2)
    })
}

static FLOW_NATIVES: [FrameFreeNativeSpec; 4] = [
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "PreemptFalse",
        native_index: Some(7130),
        handler: preempt_false,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "PreemptBody",
        native_index: Some(7131),
        handler: preempt_body,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "OldBody",
        native_index: Some(7132),
        handler: old_body,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Package",
        function_name: "TestIterator",
        native_index: Some(7133),
        handler: test_iterator,
        default_for: None,
    },
];

thread_local! { static FLOW_FOREACH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
const FLOW_ENTRY: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.flow.entry",
        legacy_offset: 0,
        body: native_preempt_flow,
    };
const FLOW_BRANCH_AFTER: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.flow.branch",
        legacy_offset: 9,
        body: state_scope_stop,
    };
const FLOW_BODY_AFTER: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.flow.body",
        legacy_offset: 15,
        body: state_scope_stop,
    };

unsafe fn native_preempt_flow(
    access: CoreAccess<'_>,
    object: *mut UObject,
    context: &crate::script_state_runtime::StateContext,
) -> RuntimeResult<crate::script_state_runtime::StateStep> {
    unsafe {
        let frame = crate::script_aot::Frame::enter_state(access, object, context);
        if FLOW_FOREACH.get() {
            record("select 1".into());
            let first = frame.resolve_native(7131)?;
            frame.invoke::<(), 0, 0>(
                first,
                object,
                &FLOW_ENTRY,
                &FLOW_BODY_AFTER,
                None,
                |_| Ok(()),
                |_, _| (),
            )?;
            if context.publish_next(&FLOW_BODY_AFTER)? {
                let second = frame.resolve_native(7132)?;
                frame.invoke::<(), 0, 0>(
                    second,
                    object,
                    &FLOW_BODY_AFTER,
                    &FLOW_BODY_AFTER,
                    None,
                    |_| Ok(()),
                    |_, _| (),
                )?;
                record("select 2".into());
            }
        } else {
            let condition = frame.resolve_native(7130)?;
            let value = frame.invoke::<i32, 4, 4>(
                condition,
                object,
                &FLOW_ENTRY,
                &FLOW_BRANCH_AFTER,
                None,
                |_| Ok(()),
                |address, _| crate::script_aot::rd::<i32>(address),
            )?;
            assert_eq!(value, 0);
        }
        Ok(context.step_result())
    }
}

#[test]
fn state_preemption_does_not_reuse_old_branch_or_iterator_targets() {
    for (foreach, native_mode) in [(false, false), (false, true), (true, false), (true, true)] {
        let fixture = Fixture::synthetic(&format!("preempt-flow-{foreach}-{native_mode}"));
        let access = fixture.access();
        access.register_frame_free_natives(&PREEMPT_NATIVES).unwrap();
        access.register_frame_free_natives(&FLOW_NATIVES).unwrap();
        let package = access.native_class("Package").unwrap().cast::<UObject>();
        let condition = make_function(
            &fixture,
            package,
            "PreemptFalse",
            7130,
            FUNC_NATIVE_FINAL,
            &[int("ReturnValue", CPF_PARM | CPF_RETURN)],
        );
        let first = make_function(&fixture, package, "PreemptBody", 7131, FUNC_NATIVE_FINAL, &[]);
        let second = make_function(&fixture, package, "OldBody", 7132, FUNC_NATIVE_FINAL, &[]);
        let iterator = make_function(&fixture, package, "TestIterator", 7133, FUNC_NATIVE_FINAL, &[]);
        let marker = make_function(&fixture, package, "ReplacementMarker", 7122, FUNC_NATIVE_FINAL, &[]);
        unsafe {
            for function in [condition, first, second, iterator, marker] {
                (*function.cast::<UField>()).next = (*package.cast::<UStruct>()).children;
                (*package.cast::<UStruct>()).children = function.cast();
                access.bind_function(function).unwrap();
            }
            let receiver = access
                .construct_object(
                    access.native_class("Package").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(receiver);
            let node = access
                .construct_object(
                    access.native_class("State").unwrap(),
                    package,
                    access.intern_str("FlowPreemptState", FindName::Add).unwrap(),
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(node);
            let label = access.intern_str("FlowReplacement", FindName::Add).unwrap();
            PREEMPT_LABEL.set(label);
            let mut code = Vec::new();
            if foreach {
                code.push(generated::EX_Iterator as u8);
                emit_call(&mut code, iterator);
                code.push(generated::EX_EndFunctionParms as u8);
                let end_word = code.len();
                code.extend([0, 0]);
                emit_call(&mut code, first);
                code.push(generated::EX_EndFunctionParms as u8);
                emit_call(&mut code, second);
                code.push(generated::EX_EndFunctionParms as u8);
                code.push(0x31); // IteratorNext
                let end = code.len() as u16;
                code[end_word..end_word + 2].copy_from_slice(&end.to_le_bytes());
                code.push(0x30); // IteratorPop
            } else {
                code.push(generated::EX_JumpIfNot as u8);
                let target_word = code.len();
                code.extend([0, 0]);
                emit_call(&mut code, condition);
                code.push(generated::EX_EndFunctionParms as u8);
                emit_call(&mut code, second);
                code.push(generated::EX_EndFunctionParms as u8);
                let target = code.len() as u16;
                code[target_word..target_word + 2].copy_from_slice(&target.to_le_bytes());
            }
            code.push(generated::EX_Stop as u8);
            let replacement = code.len();
            emit_call(&mut code, marker);
            code.extend([generated::EX_EndFunctionParms as u8, generated::EX_Stop as u8]);
            (*node.cast::<hp2_abi::engine::generated::UState>()).label_table_offset =
                code.len().try_into().unwrap();
            code.extend(label.to_le_bytes());
            code.extend((replacement as i32).to_le_bytes());
            code.extend([0; 8]);
            let script = &raw mut (*node.cast::<UStruct>()).script;
            crate::array_storage::set(
                crate::array_storage::Hp2ArraySlots {
                    data: &raw mut (*script).data,
                    num: &raw mut (*script).num,
                    max: &raw mut (*script).max,
                },
                code.len() as i32,
                1,
                ptr::null(),
                crate::array_storage::system_allocator(),
            )
            .unwrap();
            ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast::<u8>(), code.len());
            access.initialize_execution(receiver).unwrap();
            let state = (*receiver).state_frame.cast::<hp2_abi::engine::generated::FStateFrame>();
            (*state).node = node.cast();
            (*state).state_node = node.cast();
            (*state).code = (*script).data.cast();
            FLOW_FOREACH.set(foreach);
            if native_mode {
                (*crate::script_state::execution(state)).backend =
                    crate::script_state_runtime::StateBackend::Native(Some(&FLOW_ENTRY));
            }
            take_log();
            if foreach && !native_mode {
                assert!(access.execute_script_state_step(state, ptr::null_mut()).unwrap());
            }
            assert!(access.execute_script_state_step(state, ptr::null_mut()).unwrap());
            let expected = if foreach { vec!["select 1", "body-first"] } else { vec!["condition"] };
            assert_eq!(take_log(), expected);
            assert_eq!((*state).code, (*script).data.cast::<u8>().add(replacement));
            assert!(access.execute_script_state_step(state, ptr::null_mut()).unwrap());
            assert_eq!(take_log(), ["replacement"]);
        }
        PREEMPT_LABEL.set(0);
        FLOW_FOREACH.set(false);
        fixture.finish();
    }
}

// These are expressions in a real owned state frame, rather than fabricated
// function activations. The native bodies mirror the values a lowered state
// expression owns and drops; the VM evaluates the original bytecode.
#[derive(Clone, Copy)]
enum DiscardValue {
    Literal,
    StringProperty,
    ManagedStruct,
}

thread_local! {
    static DISCARD_VALUE: std::cell::Cell<DiscardValue> = const { std::cell::Cell::new(DiscardValue::Literal) };
    static DISCARD_CASE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

const DISCARD_ENTRY: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.discard.entry",
        legacy_offset: 0,
        body: native_discard_value,
    };
const DISCARD_PROPERTY_END: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.discard.property.end",
        legacy_offset: 5,
        body: state_scope_stop,
    };
const DISCARD_LITERAL_END: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.discard.literal.end",
        legacy_offset: 9,
        body: state_scope_stop,
    };
const DISCARD_CASE_PROPERTY_END: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.discard.case.property.end",
        legacy_offset: 8,
        body: state_scope_stop,
    };
const DISCARD_CASE_LITERAL_END: crate::script_state_runtime::NativeStateContinuation =
    crate::script_state_runtime::NativeStateContinuation {
        name: "fixture.discard.case.literal.end",
        legacy_offset: 12,
        body: state_scope_stop,
    };

unsafe fn native_discard_value(
    access: CoreAccess<'_>,
    object: *mut UObject,
    context: &crate::script_state_runtime::StateContext,
) -> RuntimeResult<crate::script_state_runtime::StateStep> {
    // SAFETY: locals are the live storage installed on this owned state frame.
    unsafe {
        let frame = crate::script_aot::Frame::enter_state(access, object, context);
        let state = (*object).state_frame.cast::<generated::FStateFrame>();
        let next = match DISCARD_VALUE.get() {
            DiscardValue::Literal => {
                let value = text("literal").into_iter().chain([0]).collect::<Vec<_>>();
                assert_eq!(crate::script_aot::text_of(&value), text("literal"));
                DISCARD_LITERAL_END
            }
            DiscardValue::StringProperty => {
                let local = frame.lv((*state).locals, "DiscardString", 0);
                let value = crate::script_aot::rd_str(local.addr);
                assert_eq!(crate::script_aot::text_of(&value), text("original string"));
                DISCARD_PROPERTY_END
            }
            DiscardValue::ManagedStruct => {
                let local = frame.lv((*state).locals, "DiscardStruct", 0);
                let first = crate::script_aot::rd_str(local.addr.add(64));
                let second = crate::script_aot::rd_str(local.addr.add(80));
                assert_eq!(crate::script_aot::text_of(&first), text("first member"));
                assert_eq!(crate::script_aot::text_of(&second), text("second member"));
                DISCARD_PROPERTY_END
            }
        };
        context.publish_next(match (DISCARD_CASE.get(), next.legacy_offset) {
            (true, 9) => &DISCARD_CASE_LITERAL_END,
            (true, _) => &DISCARD_CASE_PROPERTY_END,
            (false, 9) => &DISCARD_LITERAL_END,
            (false, _) => &DISCARD_PROPERTY_END,
        })?;
        Ok(context.step_result())
    }
}

fn discard_member(fixture: &Fixture, structure: *mut UObject, name: &str, offset: i32) -> *mut UProperty {
    let access = fixture.access();
    // SAFETY: the property and its declaring struct are canonical fixture records.
    unsafe {
        let property = access
            .construct_object(
                access.native_class("StrProperty").unwrap(),
                structure,
                access.intern_str(name, FindName::Add).unwrap(),
                0x4000,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*property).array_dim = 1;
        (*property).element_size = 16;
        (*property).offset = offset;
        (*property).property_flags = CPF_CTOR_LINK;
        property
    }
}

fn assert_discarded_allocation_released(events: &[crate::array_storage::AllocationEvent], bytes: usize) {
    use crate::array_storage::AllocationEvent;
    let allocations: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match *event {
            AllocationEvent::Realloc { old: 0, new, bytes: size, succeeded: true }
                if size == bytes && new != 0 =>
            {
                Some((index, new))
            }
            _ => None,
        })
        .collect();
    assert_eq!(allocations.len(), 1, "one result allocation of {bytes} bytes: {events:?}");
    let (allocated_at, pointer) = allocations[0];
    let releases = events[allocated_at + 1..]
        .iter()
        .filter(|event| match **event {
            AllocationEvent::Free { pointer: freed } => freed == pointer,
            AllocationEvent::Realloc { old, bytes: 0, succeeded: true, .. } => old == pointer,
            _ => false,
        })
        .count();
    assert_eq!(releases, 1, "the exact result allocation {pointer:#x} must be released once: {events:?}");
}

fn check_discarded_state_managed_values(standalone_case: bool) {
    for value in [DiscardValue::Literal, DiscardValue::StringProperty, DiscardValue::ManagedStruct] {
        for native_mode in [false, true] {
            let fixture = Fixture::synthetic("discard-managed");
            let access = fixture.access();
            let package = access.native_class("Package").unwrap().cast::<UObject>();
            // The local declaration is authentic reflected metadata even though
            // the backing storage is fixture-owned, as in the preemption fixture.
            let local = match value {
                DiscardValue::Literal | DiscardValue::StringProperty => {
                    make_function(&fixture, package, "DiscardLocals", 0, 2, &[string("DiscardString", 0)])
                }
                DiscardValue::ManagedStruct => make_function(
                    &fixture,
                    package,
                    "DiscardLocals",
                    0,
                    2,
                    &[Prop {
                        kind: "StructProperty",
                        name: "DiscardStruct",
                        flags: CPF_CTOR_LINK,
                        size: 96,
                        mask: 0,
                    }],
                ),
            };
            // SAFETY: every object is owned/rooted by the fixture; state code is
            // allocated by the same Core allocator that owns state metadata.
            unsafe {
                if matches!(value, DiscardValue::ManagedStruct) {
                    let structure = access
                        .construct_object(
                            access.native_class("Struct").unwrap(),
                            package,
                            access.intern_str("DiscardManagedStruct", FindName::Add).unwrap(),
                            0x4000,
                            ptr::null_mut(),
                        )
                        .unwrap();
                    fixture.root(structure);
                    let first = discard_member(&fixture, structure, "First", 64);
                    let second = discard_member(&fixture, structure, "Second", 80);
                    (*structure.cast::<UStruct>()).properties_size = 96;
                    (*structure.cast::<UStruct>()).properties_align = 4;
                    (*structure.cast::<UStruct>()).children = first.cast();
                    (*structure.cast::<UStruct>()).constructor_link = first.cast();
                    (*first.cast::<UField>()).next = second.cast();
                    (*first).constructor_link_next = second.cast();
                    (*nth_property(local, 0).cast::<generated::UStructProperty>()).r#struct =
                        structure.cast();
                }
                let receiver = access
                    .construct_object(
                        access.native_class("Package").unwrap(),
                        access.transient_package(),
                        0,
                        0x4000,
                        ptr::null_mut(),
                    )
                    .unwrap();
                fixture.root(receiver);
                let node = access
                    .construct_object(
                        access.native_class("State").unwrap(),
                        package,
                        access.intern_str("DiscardState", FindName::Add).unwrap(),
                        0x4000,
                        ptr::null_mut(),
                    )
                    .unwrap();
                fixture.root(node);
                let mut code = Vec::new();
                if standalone_case {
                    code.extend([generated::EX_Case as u8, 0, 0]);
                }
                match value {
                    DiscardValue::Literal => code.extend([
                        generated::EX_StringConst as u8,
                        b'l',
                        b'i',
                        b't',
                        b'e',
                        b'r',
                        b'a',
                        b'l',
                        0,
                    ]),
                    _ => push_local(&mut code, nth_property(local, 0)),
                }
                let end = code.len();
                code.push(generated::EX_Stop as u8);
                let script = &raw mut (*node.cast::<UStruct>()).script;
                crate::array_storage::set(
                    crate::array_storage::Hp2ArraySlots {
                        data: &raw mut (*script).data,
                        num: &raw mut (*script).num,
                        max: &raw mut (*script).max,
                    },
                    code.len() as i32,
                    1,
                    ptr::null(),
                    crate::array_storage::system_allocator(),
                )
                .unwrap();
                ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast::<u8>(), code.len());
                access.initialize_execution(receiver).unwrap();
                let state = (*receiver).state_frame.cast::<generated::FStateFrame>();
                (*state).node = node.cast();
                (*state).state_node = node.cast();
                (*state).code = (*script).data.cast();
                let mut storage = [0_u64; 12];
                (*state).locals = storage.as_mut_ptr().cast();
                let address = storage.as_mut_ptr().cast::<u8>();
                let assign = |offset: usize, s: &str| {
                    let image = text(s).into_iter().chain([0]).collect::<Vec<_>>();
                    crate::script_aot::wr_str(address.add(offset), &image).unwrap();
                };
                match value {
                    DiscardValue::Literal => {}
                    DiscardValue::StringProperty => assign(0, "original string"),
                    DiscardValue::ManagedStruct => {
                        assign(64, "first member");
                        assign(80, "second member");
                    }
                }
                DISCARD_VALUE.set(value);
                DISCARD_CASE.set(standalone_case);
                if native_mode {
                    (*crate::script_state::execution(state)).backend =
                        crate::script_state_runtime::StateBackend::Native(Some(&DISCARD_ENTRY));
                }
                let (step, events) = crate::array_storage::with_allocation_events(|| {
                    access.execute_discarded_script_state_step(state)
                });
                assert!(step.unwrap());
                if !native_mode {
                    match value {
                        DiscardValue::Literal => {
                            assert_discarded_allocation_released(events.entries(), 8 * 4)
                        }
                        DiscardValue::StringProperty => {
                            assert_discarded_allocation_released(events.entries(), 16 * 4)
                        }
                        DiscardValue::ManagedStruct => {
                            assert_discarded_allocation_released(events.entries(), 13 * 4);
                            assert_discarded_allocation_released(events.entries(), 14 * 4);
                        }
                    }
                }
                assert_eq!(
                    (*state).code,
                    (*script).data.cast::<u8>().add(end),
                    "the original bytecode cursor is retained"
                );
                match value {
                    DiscardValue::Literal => {}
                    DiscardValue::StringProperty => assert_eq!(
                        crate::script_aot::text_of(&crate::script_aot::rd_str(address)),
                        text("original string")
                    ),
                    DiscardValue::ManagedStruct => {
                        assert_eq!(
                            crate::script_aot::text_of(&crate::script_aot::rd_str(address.add(64))),
                            text("first member")
                        );
                        assert_eq!(
                            crate::script_aot::text_of(&crate::script_aot::rd_str(address.add(80))),
                            text("second member")
                        );
                    }
                }
                (*state).locals = ptr::null_mut();
                match value {
                    DiscardValue::Literal => {}
                    DiscardValue::StringProperty => {
                        crate::core_vm::release_string(access, address.cast()).unwrap()
                    }
                    DiscardValue::ManagedStruct => {
                        crate::core_vm::release_string(access, address.add(64).cast()).unwrap();
                        crate::core_vm::release_string(access, address.add(80).cast()).unwrap();
                    }
                }
            }
            fixture.finish();
        }
    }
}

#[test]
fn discarded_state_managed_values_preserve_sources_and_original_cursors() {
    check_discarded_state_managed_values(false);
}

#[test]
fn discarded_state_case_managed_values_preserve_sources_and_original_cursors() {
    check_discarded_state_managed_values(true);
}

unsafe fn iterator_body_failure(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    record("body-error".into());
    Err(RuntimeError::new("iterator body failure"))
}

static ITERATOR_FAILURE_NATIVE: [FrameFreeNativeSpec; 1] = [FrameFreeNativeSpec {
    class_name: "Package",
    function_name: "IteratorBodyFailure",
    native_index: Some(7134),
    handler: iterator_body_failure,
    default_for: None,
}];

#[test]
fn state_iterator_discards_managed_body_results_on_success_error_and_preemption() {
    for ending in ["success", "error", "preempt"] {
        for explicit_result in [false, true] {
            let fixture = Fixture::synthetic("iterator-discard-managed");
            let access = fixture.access();
            access.register_frame_free_natives(&FLOW_NATIVES).unwrap();
            access.register_frame_free_natives(&ITERATOR_FAILURE_NATIVE).unwrap();
            let package = access.native_class("Package").unwrap().cast::<UObject>();
            let iterator = make_function(&fixture, package, "TestIterator", 7133, FUNC_NATIVE_FINAL, &[]);
            let failure =
                make_function(&fixture, package, "IteratorBodyFailure", 7134, FUNC_NATIVE_FINAL, &[]);
            let preempt = make_function(&fixture, package, "PreemptBody", 7131, FUNC_NATIVE_FINAL, &[]);
            let local = make_function(
                &fixture,
                package,
                "IteratorDiscardLocals",
                0,
                2,
                &[Prop {
                    kind: "StructProperty",
                    name: "DiscardStruct",
                    flags: CPF_CTOR_LINK,
                    size: 96,
                    mask: 0,
                }],
            );
            // SAFETY: the fixture owns the reflected metadata, script, receiver and state.
            unsafe {
                for function in [iterator, failure, preempt] {
                    (*function.cast::<UField>()).next = (*package.cast::<UStruct>()).children;
                    (*package.cast::<UStruct>()).children = function.cast();
                    access.bind_function(function).unwrap();
                }
                let structure = access
                    .construct_object(
                        access.native_class("Struct").unwrap(),
                        package,
                        access.intern_str("IteratorDiscardStruct", FindName::Add).unwrap(),
                        0x4000,
                        ptr::null_mut(),
                    )
                    .unwrap();
                fixture.root(structure);
                let first = discard_member(&fixture, structure, "First", 64);
                let second = discard_member(&fixture, structure, "Second", 80);
                (*structure.cast::<UStruct>()).properties_size = 96;
                (*structure.cast::<UStruct>()).properties_align = 4;
                (*structure.cast::<UStruct>()).children = first.cast();
                (*structure.cast::<UStruct>()).constructor_link = first.cast();
                (*first.cast::<UField>()).next = second.cast();
                (*first).constructor_link_next = second.cast();
                (*nth_property(local, 0).cast::<generated::UStructProperty>()).r#struct = structure.cast();
                let receiver = access
                    .construct_object(
                        access.native_class("Package").unwrap(),
                        access.transient_package(),
                        0,
                        0x4000,
                        ptr::null_mut(),
                    )
                    .unwrap();
                fixture.root(receiver);
                let node = access
                    .construct_object(
                        access.native_class("State").unwrap(),
                        package,
                        access.intern_str("IteratorDiscardState", FindName::Add).unwrap(),
                        0x4000,
                        ptr::null_mut(),
                    )
                    .unwrap();
                fixture.root(node);
                let label = access.intern_str("IteratorReplacement", FindName::Add).unwrap();
                PREEMPT_LABEL.set(label);
                let mut code = vec![generated::EX_Iterator as u8];
                emit_call(&mut code, iterator);
                code.push(generated::EX_EndFunctionParms as u8);
                let end_word = code.len();
                code.extend([0, 0]);
                code.extend([generated::EX_StringConst as u8, b'l', b'i', b't', b'e', b'r', b'a', b'l', 0]);
                push_local(&mut code, nth_property(local, 0));
                if ending != "success" {
                    emit_call(&mut code, if ending == "error" { failure } else { preempt });
                    code.push(generated::EX_EndFunctionParms as u8);
                }
                let after_body = code.len();
                let end = code.len() as u16;
                code[end_word..end_word + 2].copy_from_slice(&end.to_le_bytes());
                code.push(0x30); // IteratorPop: break after the first selection.
                let after_pop = code.len();
                code.push(generated::EX_Stop as u8);
                let replacement = code.len();
                code.push(generated::EX_Stop as u8);
                (*node.cast::<generated::UState>()).label_table_offset = code.len().try_into().unwrap();
                code.extend(label.to_le_bytes());
                code.extend((replacement as i32).to_le_bytes());
                code.extend([0; 8]);
                let script = &raw mut (*node.cast::<UStruct>()).script;
                crate::array_storage::set(
                    crate::array_storage::Hp2ArraySlots {
                        data: &raw mut (*script).data,
                        num: &raw mut (*script).num,
                        max: &raw mut (*script).max,
                    },
                    code.len() as i32,
                    1,
                    ptr::null(),
                    crate::array_storage::system_allocator(),
                )
                .unwrap();
                ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast::<u8>(), code.len());
                access.initialize_execution(receiver).unwrap();
                let state = (*receiver).state_frame.cast::<generated::FStateFrame>();
                (*state).node = node.cast();
                (*state).state_node = node.cast();
                (*state).code = (*script).data.cast();
                let mut storage = [0_u64; 12];
                let address = storage.as_mut_ptr().cast::<u8>();
                (*state).locals = address.cast();
                for (offset, value) in [(64, "first member"), (80, "second member")] {
                    let image = text(value).into_iter().chain([0]).collect::<Vec<_>>();
                    crate::script_aot::wr_str(address.add(offset), &image).unwrap();
                }
                take_log();
                assert!(access.execute_discarded_script_state_step(state).unwrap());
                let mut result = 0x12345678_i32;
                let (outcome, events) = crate::array_storage::with_allocation_events(|| {
                    if explicit_result {
                        access.execute_script_state_step(state, (&raw mut result).cast())
                    } else {
                        access.execute_discarded_script_state_step(state)
                    }
                });
                if ending == "error" {
                    assert!(outcome.is_err());
                } else {
                    assert!(outcome.unwrap());
                }
                assert_discarded_allocation_released(events.entries(), 8 * 4);
                assert_discarded_allocation_released(events.entries(), 13 * 4);
                assert_discarded_allocation_released(events.entries(), 14 * 4);
                assert_eq!(result, 0x12345678);
                let expected_cursor = match ending {
                    "success" => after_pop,
                    "error" => after_body,
                    _ => replacement,
                };
                assert_eq!((*state).code, (*script).data.cast::<u8>().add(expected_cursor));
                let expected_log = match ending {
                    "error" => vec!["select 1", "body-error"],
                    "preempt" => vec!["select 1", "body-first"],
                    _ => vec!["select 1"],
                };
                assert_eq!(take_log(), expected_log);
                assert_eq!(
                    crate::script_aot::text_of(&crate::script_aot::rd_str(address.add(64))),
                    text("first member")
                );
                assert_eq!(
                    crate::script_aot::text_of(&crate::script_aot::rd_str(address.add(80))),
                    text("second member")
                );
                (*state).locals = ptr::null_mut();
                crate::core_vm::release_string(access, address.add(64).cast()).unwrap();
                crate::core_vm::release_string(access, address.add(80).cast()).unwrap();
            }
            PREEMPT_LABEL.set(0);
            fixture.finish();
        }
    }
}

#[test]
fn discarded_state_preemption_keeps_argument_order_and_replacement_cursor() {
    for native_mode in [false, true] {
        let fixture = Fixture::synthetic("discard-preemption");
        let access = fixture.access();
        access.register_frame_free_natives(&BRIDGE).unwrap();
        access.register_frame_free_natives(&PREEMPT_NATIVES).unwrap();
        let package = access.native_class("Package").unwrap().cast::<UObject>();
        let sum = make_function(&fixture, package, "Sum", 7001, FUNC_NATIVE_FINAL, &SUM_PROPS);
        let result = [int("ReturnValue", CPF_PARM | CPF_RETURN)];
        let early = make_function(&fixture, package, "PreemptArgument", 7120, FUNC_NATIVE_FINAL, &result);
        let later = make_function(&fixture, package, "LaterArgument", 7121, FUNC_NATIVE_FINAL, &result);
        let marker = make_function(&fixture, package, "ReplacementMarker", 7122, FUNC_NATIVE_FINAL, &[]);
        let locals = make_function(&fixture, package, "DiscardPreemptLocals", 0, 2, &[int("StateOut", 0)]);
        // SAFETY: these canonical records and the attached state frame remain
        // owned by the fixture through both synchronous steps.
        unsafe {
            for function in [sum, early, later, marker] {
                (*function.cast::<UField>()).next = (*package.cast::<UStruct>()).children;
                (*package.cast::<UStruct>()).children = function.cast();
                access.bind_function(function).unwrap();
            }
            let receiver = access
                .construct_object(
                    access.native_class("Package").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(receiver);
            let node = access
                .construct_object(
                    access.native_class("State").unwrap(),
                    package,
                    access.intern_str("DiscardPreemptState", FindName::Add).unwrap(),
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            fixture.root(node);
            let label = access.intern_str("DiscardReplacement", FindName::Add).unwrap();
            PREEMPT_LABEL.set(label);
            let mut code = Vec::new();
            emit_call(&mut code, sum);
            emit_call(&mut code, early);
            code.push(generated::EX_EndFunctionParms as u8);
            emit_call(&mut code, later);
            code.push(generated::EX_EndFunctionParms as u8);
            push_local(&mut code, nth_property(locals, 0));
            code.push(generated::EX_EndFunctionParms as u8);
            assert_eq!(code.len(), 23);
            code.push(generated::EX_Stop as u8);
            let replacement = code.len();
            emit_call(&mut code, marker);
            code.extend([generated::EX_EndFunctionParms as u8, generated::EX_Stop as u8]);
            (*node.cast::<generated::UState>()).label_table_offset = code.len().try_into().unwrap();
            code.extend(label.to_le_bytes());
            code.extend((replacement as i32).to_le_bytes());
            code.extend([0; 8]);
            let script = &raw mut (*node.cast::<UStruct>()).script;
            crate::array_storage::set(
                crate::array_storage::Hp2ArraySlots {
                    data: &raw mut (*script).data,
                    num: &raw mut (*script).num,
                    max: &raw mut (*script).max,
                },
                code.len() as i32,
                1,
                ptr::null(),
                crate::array_storage::system_allocator(),
            )
            .unwrap();
            ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast::<u8>(), code.len());
            access.initialize_execution(receiver).unwrap();
            let state = (*receiver).state_frame.cast::<generated::FStateFrame>();
            let mut out = 77_i32;
            (*state).node = node.cast();
            (*state).state_node = node.cast();
            (*state).code = (*script).data.cast();
            (*state).locals = (&raw mut out).cast();
            if native_mode {
                (*crate::script_state::execution(state)).backend =
                    crate::script_state_runtime::StateBackend::Native(Some(&PREEMPT_ENTRY));
            }
            take_log();
            CALLER.with(|slot| slot.set(None));
            assert!(access.execute_discarded_script_state_step(state).unwrap());
            assert_eq!(out, 12, "the old statement completes out-copyback");
            assert_eq!(take_log(), ["early", "later", "sum presence [true, true, true]"]);
            assert_eq!(CALLER.with(|slot| slot.get()), Some((node as usize, 23)));
            assert_eq!((*state).code, (*script).data.cast::<u8>().add(replacement));
            assert!(access.execute_discarded_script_state_step(state).unwrap());
            assert_eq!(take_log(), ["replacement"]);
            (*state).locals = ptr::null_mut();
        }
        PREEMPT_LABEL.set(0);
        CALLER.with(|slot| slot.set(None));
        fixture.finish();
    }
}

#[test]
fn scoped_array_allocation_observation_restores_nested_and_unwound_scopes() {
    use crate::array_storage::{self, AllocationEvent as E};
    let allocator = array_storage::system_allocator();
    let (outer_pointer, outer) = array_storage::with_allocation_events(|| {
        let mut pointer = ptr::null_mut();
        // SAFETY: the allocator owns each live pointer and the out slots are writable.
        unsafe {
            assert_eq!(
                (allocator.realloc)(
                    allocator.context,
                    ptr::null_mut(),
                    16,
                    ptr::null(),
                    1,
                    ptr::null(),
                    &raw mut pointer
                ),
                0
            );
            let outer_pointer = pointer as usize;
            let (inner_pointer, inner) = array_storage::with_allocation_events(|| {
                let mut inner = ptr::null_mut();
                assert_eq!(
                    (allocator.realloc)(
                        allocator.context,
                        ptr::null_mut(),
                        24,
                        ptr::null(),
                        1,
                        ptr::null(),
                        &raw mut inner
                    ),
                    0
                );
                let inner_pointer = inner as usize;
                assert_eq!(
                    (allocator.realloc)(
                        allocator.context,
                        inner,
                        0,
                        ptr::null(),
                        1,
                        ptr::null(),
                        &raw mut inner
                    ),
                    0
                );
                assert!(inner.is_null());
                inner_pointer
            });
            assert_eq!(
                inner.entries(),
                &[
                    E::Realloc { old: 0, new: inner_pointer, bytes: 24, succeeded: true },
                    E::Realloc { old: inner_pointer, new: 0, bytes: 0, succeeded: true },
                ]
            );
            let unwind = std::panic::catch_unwind(|| {
                array_storage::with_allocation_events(|| panic!("test observer restoration"));
            });
            assert!(unwind.is_err());
            let mut unchanged = pointer;
            assert_eq!(
                (allocator.realloc)(
                    allocator.context,
                    pointer,
                    usize::MAX,
                    ptr::null(),
                    1,
                    ptr::null(),
                    &raw mut unchanged
                ),
                1
            );
            assert_eq!(unchanged, pointer, "failed realloc preserves the old allocation and output");
            assert_eq!((allocator.free)(allocator.context, pointer), 0);
            outer_pointer
        }
    });
    assert_eq!(
        outer.entries(),
        &[
            E::Realloc { old: 0, new: outer_pointer, bytes: 16, succeeded: true },
            E::Realloc { old: outer_pointer, new: 0, bytes: usize::MAX, succeeded: false },
            E::Free { pointer: outer_pointer },
        ]
    );
}
