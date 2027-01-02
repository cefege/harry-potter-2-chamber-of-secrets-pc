//! Core's own frame-free natives against the frozen retail `Core.u` declarations.
//!
//! Each case calls the real declared function twice: once from interpreted bytecode (S1's
//! marshalling bridge) and once from a compiled caller (`execute_script_function` over typed
//! storage). Both outcomes must equal the expected value, which is stated independently of the
//! handlers: values the retired frame kernels produced and the original engine formulas.
//! Retail `Core.u` is required (`HP2_CORE_DATA_ROOT`), so these tests are `#[ignore]` and run in
//! `native_script_frame_free_native_contracts` under `--include-ignored`.
use super::*;
use crate::script_binding::{ScriptFieldDescriptor, ScriptSignature};
use crate::script_call::NativeCaller;

#[derive(Clone, Debug)]
enum V {
    Int(i32),
    Float(f32),
    Bool(bool),
    Byte(u8),
    Name(i32),
    Str(String),
    Obj(*mut UObject),
    Vec([f32; 3]),
    Rot([i32; 3]),
}

/// An observed value; floats compare by bit pattern.
#[derive(Clone, Debug, PartialEq)]
enum R {
    Void,
    Int(i32),
    Float(u32),
    Bool(bool),
    Byte(u8),
    Name(i32),
    Str(Vec<u32>),
    Vec([u32; 3]),
    Rot([i32; 3]),
    Obj(usize),
}

#[derive(Clone)]
/// `Alias(k)` passes the `k`th out lvalue's own variable as a by-value argument.
enum In {
    Val(V),
    Out(V),
    Omit,
    Alias(usize),
}

#[derive(Debug, PartialEq)]
struct Out {
    error: Option<Vec<u32>>,
    ret: R,
    outs: Vec<R>,
}

fn f(value: f32) -> In {
    In::Val(V::Float(value))
}
fn i(value: i32) -> In {
    In::Val(V::Int(value))
}
fn s(value: &str) -> In {
    In::Val(V::Str(value.to_owned()))
}
fn bits(values: [f32; 3]) -> R {
    R::Vec(values.map(f32::to_bits))
}

struct Native {
    function: *mut UFunction,
    signature: &'static ScriptSignature,
}

impl Native {
    fn params(&self) -> Vec<&'static ScriptFieldDescriptor> {
        self.signature
            .fields
            .iter()
            .filter(|field| {
                field.property_flags & u64::from(CPF_PARM) != 0
                    && field.property_flags & u64::from(CPF_RETURN) == 0
            })
            .collect()
    }
    fn result(&self) -> Option<&'static ScriptFieldDescriptor> {
        self.signature.fields.iter().find(|field| field.property_flags & u64::from(CPF_RETURN) != 0)
    }
}

fn short_kind(field: &ScriptFieldDescriptor) -> &'static str {
    match field.kind {
        "Core.IntProperty" => "IntProperty",
        "Core.FloatProperty" => "FloatProperty",
        "Core.BoolProperty" => "BoolProperty",
        "Core.ByteProperty" => "ByteProperty",
        "Core.NameProperty" => "NameProperty",
        "Core.StrProperty" => "StrProperty",
        "Core.StructProperty" => "StructProperty",
        "Core.ObjectProperty" => "ObjectProperty",
        "Core.ClassProperty" => "ClassProperty",
        other => panic!("unexpected property kind {other}"),
    }
}

fn open_retail(tag: &str) -> Fixture {
    open_retail_with(tag, &[], Vec::new())
}

/// Opens the retail Core fixture, also copying the named retail `System` files.
fn unloaded_retail_with(tag: &str, system_files: &[&str], command_line: Vec<u32>) -> Fixture {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail data root"));
    let root = scratch_root().join(format!("frame-free-core-{tag}-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!((core.len(), sha256(&core)), (61684, RETAIL_CORE_SHA), "retail Core.u identity");
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    for file in system_files {
        fs::copy(retail.join("System").join(file), root.join("System").join(file)).unwrap();
    }
    Fixture::open_with(&root, root.join("System/System.ini"), root.join("System/User.ini"), command_line)
}

fn open_retail_with(tag: &str, system_files: &[&str], command_line: Vec<u32>) -> Fixture {
    let fixture = unloaded_retail_with(tag, system_files, command_line);
    let access = fixture.access();
    // SAFETY: the copied retail Core package is complete; this loads its real class metadata.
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
    fixture
}

fn load(access: CoreAccess<'_>, name: &str) -> Native {
    // SAFETY: the retail package is loaded; the result is a canonical function record or null.
    let function = unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("Core.Object.{name}")),
                1,
            )
            .unwrap()
    }
    .cast::<UFunction>();
    assert!(!function.is_null(), "retail Core declares Object.{name}");
    // SAFETY: the function is canonical and loaded.
    let binding = unsafe { OwnedFunctionRecord::binding(function.cast()) }.unwrap();
    let core_owned = CORE_FRAME_FREE_NATIVES.as_ptr_range();
    assert!(
        matches!(binding, Some(CanonicalNativeBinding::FrameFree(found)) if core_owned.contains(&ptr::from_ref(found))),
        "Object.{name} binds Core's frame-free entry"
    );
    Native { function, signature: access.reflected_script_signature(function).unwrap() }
}

/// Writes `value` into a parameter slot, allocating FString storage like Core's arrays.
unsafe fn write_value(field: &ScriptFieldDescriptor, base: *mut u8, value: &V) {
    // SAFETY: callers pass a slot of at least the field's extent.
    unsafe {
        let at = base.add(field.offset);
        match (short_kind(field), value) {
            ("IntProperty", V::Int(v)) => at.cast::<i32>().write_unaligned(*v),
            ("FloatProperty", V::Float(v)) => at.cast::<f32>().write_unaligned(*v),
            ("ByteProperty", V::Byte(v)) => at.write(*v),
            ("NameProperty", V::Name(v)) => at.cast::<i32>().write_unaligned(*v),
            ("BoolProperty", V::Bool(v)) => {
                let word = at.cast::<u32>().read_unaligned();
                at.cast::<u32>().write_unaligned(if *v {
                    word | field.bit_mask
                } else {
                    word & !field.bit_mask
                });
            }
            ("ObjectProperty" | "ClassProperty", V::Obj(v)) => at.cast::<*mut UObject>().write_unaligned(*v),
            ("StructProperty", V::Vec(v)) => {
                for (n, part) in v.iter().enumerate() {
                    at.cast::<f32>().add(n).write_unaligned(*part)
                }
            }
            ("StructProperty", V::Rot(v)) => {
                for (n, part) in v.iter().enumerate() {
                    at.cast::<i32>().add(n).write_unaligned(*part)
                }
            }
            ("StrProperty", V::Str(v)) => {
                let units = v.chars().map(u32::from).chain([0]).collect::<Vec<_>>();
                let data = libc::malloc(units.len() * 4).cast::<u32>();
                ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
                at.cast::<TArrayRaw>().write_unaligned(TArrayRaw {
                    data: data.cast(),
                    num: units.len() as i32,
                    max: units.len() as i32,
                });
            }
            (kind, value) => panic!("{kind} cannot hold {value:?}"),
        }
    }
}

/// Reads one slot; a bool is `mask` set for typed storage and any set bit for caller frames.
unsafe fn read_value(field: &ScriptFieldDescriptor, base: *const u8, whole_word: bool) -> R {
    // SAFETY: callers pass a slot of at least the field's extent.
    unsafe {
        let at = base.add(field.offset);
        match short_kind(field) {
            "IntProperty" => R::Int(at.cast::<i32>().read_unaligned()),
            "FloatProperty" => R::Float(at.cast::<f32>().read_unaligned().to_bits()),
            "ByteProperty" => R::Byte(at.read()),
            "NameProperty" => R::Name(at.cast::<i32>().read_unaligned()),
            "BoolProperty" => {
                let word = at.cast::<u32>().read_unaligned();
                R::Bool(if whole_word { word != 0 } else { word & field.bit_mask != 0 })
            }
            "ObjectProperty" | "ClassProperty" => R::Obj(at.cast::<usize>().read_unaligned()),
            "StructProperty" if field.type_identity == Some("Core.Object.Vector") => {
                R::Vec([0, 1, 2].map(|n| at.cast::<f32>().add(n).read_unaligned().to_bits()))
            }
            "StructProperty" => R::Rot([0, 1, 2].map(|n| at.cast::<i32>().add(n).read_unaligned())),
            "StrProperty" => R::Str(string_words(&at.cast::<TArrayRaw>().read_unaligned())),
            _ => unreachable!(),
        }
    }
}

unsafe fn free_string(field: &ScriptFieldDescriptor, base: *mut u8) {
    if short_kind(field) == "StrProperty" {
        // SAFETY: FString storage came from `write_value` or the native's libc-backed allocator.
        unsafe {
            libc::free(base.add(field.offset).cast::<TArrayRaw>().read_unaligned().data.cast());
        }
    }
}

fn error_text(outcome: &RuntimeResult<()>) -> Option<Vec<u32>> {
    outcome.as_ref().err().map(|error| error.diagnostic().to_vec())
}

fn run_compiled(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    native: &Native,
    inputs: &[In],
    caller: Option<NativeCaller>,
) -> Out {
    let params = native.params();
    assert_eq!(params.len(), inputs.len(), "argument count of {}", short_name(native));
    let mut storage = vec![0_u64; native.signature.properties_size / 8 + 2];
    let base = storage.as_mut_ptr().cast::<u8>();
    let mut presence = Vec::new();
    let mut copyback: Vec<(usize, Vec<u64>)> = Vec::new();
    for (position, (field, input)) in params.iter().zip(inputs).enumerate() {
        presence.push(!matches!(input, In::Omit));
        match input {
            In::Val(value) => unsafe { write_value(field, base, value) },
            In::Out(value) => {
                unsafe { write_value(field, base, value) };
                let mut destination = vec![0_u64; field.element_size / 8 + 2];
                unsafe {
                    write_value(
                        &ScriptFieldDescriptor { offset: 0, ..**field },
                        destination.as_mut_ptr().cast(),
                        value,
                    )
                };
                copyback.push((position, destination));
            }
            In::Omit => {}
            In::Alias(k) => {
                let value = inputs
                    .iter()
                    .filter_map(|input| if let In::Out(value) = input { Some(value) } else { None })
                    .nth(*k)
                    .unwrap();
                unsafe { write_value(field, base, value) };
            }
        }
    }
    let destinations = copyback
        .iter_mut()
        .map(|(position, buffer)| OutDestination {
            argument: *position,
            storage: CallStorage { address: buffer.as_mut_ptr().cast(), len: params[*position].element_size },
            bit_mask: params[*position].bit_mask,
        })
        .collect::<Vec<_>>();
    // SAFETY: storage and destinations outlive the synchronous call and match the reflected signature.
    let outcome = unsafe {
        let mut call = NativeCall::new(
            native.signature,
            CallStorage { address: base, len: native.signature.properties_size },
            None,
            &presence,
            &destinations,
        )
        .unwrap();
        if let Some(caller) = caller {
            call.set_caller(caller);
        }
        access.execute_script_function(receiver, native.function, &mut call)
    };
    let ret = native.result().map_or(R::Void, |field| unsafe { read_value(field, base, false) });
    let outs = copyback
        .iter_mut()
        .map(|(position, buffer)| unsafe {
            read_value(
                &ScriptFieldDescriptor { offset: 0, ..*params[*position] },
                buffer.as_ptr().cast(),
                false,
            )
        })
        .collect();
    for (field, input) in params.iter().zip(inputs) {
        if matches!(input, In::Val(V::Str(_)) | In::Out(V::Str(_))) {
            unsafe { free_string(field, base) }
        }
    }
    if let Some(field) = native.result() {
        unsafe { free_string(field, base) }
    }
    Out { error: error_text(&outcome), ret, outs }
}

fn short_name(native: &Native) -> String {
    // SAFETY: the function record is live.
    format!("{:?}", unsafe { (*native.function.cast::<UObject>()).name })
}

fn emit(code: &mut Vec<u8>, value: &V) {
    match value {
        V::Int(v) => {
            code.push(generated::EX_IntConst as u8);
            code.extend(v.to_le_bytes());
        }
        V::Float(v) => {
            code.push(generated::EX_FloatConst as u8);
            code.extend(v.to_le_bytes());
        }
        V::Bool(v) => code.push(if *v { generated::EX_True as u8 } else { generated::EX_False as u8 }),
        V::Byte(v) => code.extend([generated::EX_ByteConst as u8, *v]),
        V::Name(v) => {
            code.push(crate::expression_archive::token::NAME_CONST);
            code.extend(v.to_le_bytes());
        }
        V::Str(v) => {
            code.push(generated::EX_StringConst as u8);
            code.extend(v.bytes());
            code.push(0);
        }
        V::Obj(v) if v.is_null() => code.push(generated::EX_NoObject as u8),
        V::Obj(v) => {
            code.push(generated::EX_ObjectConst as u8);
            // SAFETY: the object is a live canonical record.
            code.extend(unsafe { (**v).index }.to_le_bytes());
        }
        V::Vec(v) => {
            code.push(crate::expression_archive::token::VECTOR_CONST);
            for part in v {
                code.extend(part.to_le_bytes());
            }
        }
        V::Rot(v) => {
            code.push(crate::expression_archive::token::ROTATION_CONST);
            for part in v {
                code.extend(part.to_le_bytes());
            }
        }
    }
}

const LOCAL_NAMES: [&str; 4] = ["L0", "L1", "L2", "L3"];

/// Calls through interpreted bytecode: constants for values, caller locals for out arguments.
fn run_interpreted(
    fixture: &Fixture,
    receiver: *mut UObject,
    native: &Native,
    inputs: &[In],
    label: &str,
) -> (Out, *mut UFunction) {
    let access = fixture.access();
    let params = native.params();
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let mut props = Vec::new();
    let mut locals = Vec::new();
    for (field, input) in params.iter().zip(inputs) {
        if let In::Out(_) = input {
            let name = LOCAL_NAMES[props.len()];
            props.push(Prop {
                kind: short_kind(field),
                name,
                flags: CPF_PARM,
                size: field.element_size as i32,
                mask: field.bit_mask,
            });
            locals.push(props.len() - 1);
        }
    }
    let result = native.result();
    if let Some(field) = result {
        let flags =
            CPF_PARM | CPF_RETURN | if short_kind(field) == "StrProperty" { CPF_CTOR_LINK } else { 0 };
        props.push(Prop {
            kind: short_kind(field),
            name: "ReturnValue",
            flags,
            size: field.element_size as i32,
            mask: field.bit_mask,
        });
    }
    let caller = make_function(fixture, package, &format!("Run{label}"), 0, 2, &props);
    let mut code = Vec::new();
    if result.is_some() {
        code.push(crate::expression_archive::token::RETURN);
    }
    code.push(generated::EX_FinalFunction as u8);
    // SAFETY: the target is a live canonical function.
    code.extend(unsafe { (*native.function.cast::<UObject>()).index }.to_le_bytes());
    let mut offsets = Vec::new();
    let mut next_local = 0;
    let mut offset = 0_usize;
    for prop in &props {
        offsets.push(offset);
        offset += prop.size as usize;
    }
    let mut parameters = vec![0_u64; offset / 8 + 2];
    let parameter_base = parameters.as_mut_ptr().cast::<u8>();
    for (field, input) in params.iter().zip(inputs) {
        match input {
            In::Val(value) => emit(&mut code, value),
            In::Omit => code.push(generated::EX_Nothing as u8),
            In::Alias(k) => push_local(&mut code, nth_property(caller, locals[*k])),
            In::Out(value) => {
                push_local(&mut code, nth_property(caller, locals[next_local]));
                // SAFETY: the local's slot lies inside the parameter prefix built above.
                unsafe {
                    write_value(
                        &ScriptFieldDescriptor { offset: offsets[locals[next_local]], ..**field },
                        parameter_base,
                        value,
                    )
                };
                next_local += 1;
            }
        }
    }
    code.extend([
        generated::EX_EndFunctionParms as u8,
        crate::expression_archive::token::RETURN,
        generated::EX_Nothing as u8,
    ]);
    attach_script(fixture, caller, code);
    let mut result_buffer = [0_u64; 4];
    // SAFETY: the parameter prefix and result are zero-initialized, correctly sized slots.
    let outcome = unsafe {
        access.execute_event(receiver, caller, parameter_base.cast(), result_buffer.as_mut_ptr().cast())
    };
    let ret = result.map_or(R::Void, |field| unsafe {
        read_value(&ScriptFieldDescriptor { offset: 0, ..*field }, result_buffer.as_ptr().cast(), true)
    });
    let mut next_local = 0;
    let mut outs = Vec::new();
    for (field, input) in params.iter().zip(inputs) {
        if let In::Out(_) = input {
            // SAFETY: the same local slot written above.
            outs.push(unsafe {
                read_value(
                    &ScriptFieldDescriptor { offset: offsets[locals[next_local]], ..**field },
                    parameter_base,
                    true,
                )
            });
            next_local += 1;
        }
    }
    if let Some(field) = result {
        // SAFETY: the VM wrote an FString into the result buffer (or left it empty).
        unsafe {
            free_string(&ScriptFieldDescriptor { offset: 0, ..*field }, result_buffer.as_mut_ptr().cast());
        }
    }
    (Out { error: error_text(&outcome), ret, outs }, caller)
}

struct Harness {
    fixture: Fixture,
    receiver: *mut UObject,
    serial: std::cell::Cell<usize>,
}

impl Harness {
    fn new(tag: &str) -> Self {
        let fixture = open_retail(tag);
        let access = fixture.access();
        // SAFETY: a rooted, plain Package instance serves as the receiver.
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
        Self { fixture, receiver, serial: std::cell::Cell::new(0) }
    }

    fn interpreted(&self, native: &Native, inputs: &[In]) -> Out {
        self.serial.set(self.serial.get() + 1);
        let label = format!("{}", self.serial.get());
        run_interpreted(&self.fixture, self.receiver, native, inputs, &label).0
    }

    fn compiled(&self, native: &Native, inputs: &[In]) -> Out {
        run_compiled(self.fixture.access(), self.receiver, native, inputs, None)
    }

    /// Both callers must produce `expected` for `inputs`.
    fn check(&self, label: &str, native: &Native, inputs: &[In], expected: Out) {
        let via_bytecode = self.interpreted(native, inputs);
        assert_eq!(via_bytecode, expected, "interpreted bridge: {label}");
        let via_compiled = self.compiled(native, inputs);
        assert_eq!(via_compiled, expected, "compiled caller: {label}");
    }

    /// Both callers must agree; the shared outcome is returned for further assertions.
    fn same(&self, label: &str, native: &Native, inputs: &[In]) -> Out {
        let via_bytecode = self.interpreted(native, inputs);
        let via_compiled = self.compiled(native, inputs);
        assert_eq!(via_bytecode, via_compiled, "interpreted and compiled callers differ: {label}");
        via_bytecode
    }
}

fn ok(ret: R) -> Out {
    Out { error: None, ret, outs: Vec::new() }
}
fn ok_outs(ret: R, outs: Vec<R>) -> Out {
    Out { error: None, ret, outs }
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn scalar_natives_match_between_interpreted_and_compiled_callers() {
    let harness = Harness::new("scalar");
    let access = harness.fixture.access();
    let add = load(access, "Add_IntInt");
    harness.check("int add wraps", &add, &[i(i32::MAX), i(1)], ok(R::Int(i32::MIN)));
    harness.check("int add", &add, &[i(40), i(2)], ok(R::Int(42)));
    let less = load(access, "Less_IntInt");
    harness.check("int less", &less, &[i(-1), i(0)], ok(R::Bool(true)));
    harness.check("int not less", &less, &[i(3), i(3)], ok(R::Bool(false)));
    let and = load(access, "And_IntInt");
    harness.check("int and", &and, &[i(0b1100), i(0b1010)], ok(R::Int(0b1000)));
    let xor = load(access, "XorXor_BoolBool");
    harness.check("bool xor", &xor, &[In::Val(V::Bool(true)), In::Val(V::Bool(false))], ok(R::Bool(true)));
    harness.check(
        "bool xor same",
        &xor,
        &[In::Val(V::Bool(true)), In::Val(V::Bool(true))],
        ok(R::Bool(false)),
    );
    let cos = load(access, "Cos");
    let sqrt = load(access, "Sqrt");
    harness.check("cos 0", &cos, &[f(0.0)], ok(R::Float(1.0_f32.to_bits())));
    let negative = harness.same("sqrt of a negative", &sqrt, &[f(-1.0)]);
    assert!(matches!(negative.ret, R::Float(b) if f32::from_bits(b).is_nan()), "{negative:?}");
    harness.check("sqrt", &sqrt, &[f(9.0)], ok(R::Float(3.0_f32.to_bits())));
    // Assignments write the out lvalue and the result.
    let multiply_byte = load(access, "MultiplyEqual_ByteByte");
    harness.check(
        "byte multiply narrows",
        &multiply_byte,
        &[In::Out(V::Byte(200)), In::Val(V::Byte(2))],
        ok_outs(R::Byte(144), vec![R::Byte(144)]),
    );
    let multiply_int = load(access, "MultiplyEqual_IntFloat");
    harness.check(
        "int multiply by float truncates",
        &multiply_int,
        &[In::Out(V::Int(7)), f(2.5)],
        ok_outs(R::Int(17), vec![R::Int(17)]),
    );
    // The frame arm captured the lvalue first, evaluated the remaining operands (which may
    // mutate it), and only then read it: `A *= (A *= 2)` multiplies the mutated value.
    // Byte form with A = 5: the inner call leaves A = 10, so the outer computes 10 * 10.
    let nested = {
        let access = harness.fixture.access();
        let package = access.native_class("Package").unwrap().cast::<UObject>();
        let props = [
            Prop { kind: "ByteProperty", name: "A", flags: CPF_PARM, size: 1, mask: 0 },
            Prop {
                kind: "ByteProperty",
                name: "ReturnValue",
                flags: CPF_PARM | CPF_RETURN,
                size: 1,
                mask: 0,
            },
        ];
        let caller = make_function(&harness.fixture, package, "RunNestedAssign", 0, 2, &props);
        let mut code = vec![crate::expression_archive::token::RETURN, generated::EX_FinalFunction as u8];
        code.extend(unsafe { (*multiply_byte.function.cast::<UObject>()).index }.to_le_bytes());
        push_local(&mut code, nth_property(caller, 0));
        code.push(generated::EX_FinalFunction as u8);
        code.extend(unsafe { (*multiply_byte.function.cast::<UObject>()).index }.to_le_bytes());
        push_local(&mut code, nth_property(caller, 0));
        code.extend([
            generated::EX_ByteConst as u8,
            2,
            generated::EX_EndFunctionParms as u8,
            generated::EX_EndFunctionParms as u8,
            crate::expression_archive::token::RETURN,
            generated::EX_Nothing as u8,
        ]);
        attach_script(&harness.fixture, caller, code);
        let mut parameters = [5_u8, 0];
        let mut result = 0_u8;
        // SAFETY: the parameter prefix and result are initialized byte slots.
        unsafe {
            access.execute_event(
                harness.receiver,
                caller,
                parameters.as_mut_ptr().cast(),
                (&raw mut result).cast(),
            )
        }
        .unwrap();
        (parameters[0], result)
    };
    assert_eq!(
        nested,
        (100, 100),
        "the outer assignment reads the lvalue after the nested one mutated it (a stale copy-in would give 50)"
    );
    harness.fixture.finish();
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn vector_and_rotator_natives_match_between_interpreted_and_compiled_callers() {
    let harness = Harness::new("vector");
    let access = harness.fixture.access();
    let v = |x: f32, y: f32, z: f32| In::Val(V::Vec([x, y, z]));
    let r = |p: i32, y: i32, roll: i32| In::Val(V::Rot([p, y, roll]));
    let dot = load(access, "Dot_VectorVector");
    harness.check("dot", &dot, &[v(1.0, 2.0, 3.0), v(4.0, 5.0, 6.0)], ok(R::Float(32.0_f32.to_bits())));
    let cross = load(access, "Cross_VectorVector");
    harness.check("cross", &cross, &[v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0)], ok(bits([0.0, 0.0, 1.0])));
    let size = load(access, "VSize");
    harness.check("vsize", &size, &[v(3.0, 4.0, 0.0)], ok(R::Float(5.0_f32.to_bits())));
    let normal = load(access, "Normal");
    harness.check("normal", &normal, &[v(0.0, 0.0, 2.0)], ok(bits([0.0, 0.0, 1.0])));
    let add_equal = load(access, "AddEqual_VectorVector");
    harness.check(
        "vector assign writes the lvalue and the result",
        &add_equal,
        &[In::Out(V::Vec([1.0, 2.0, 3.0])), v(1.0, 1.0, 1.0)],
        ok_outs(bits([2.0, 3.0, 4.0]), vec![bits([2.0, 3.0, 4.0])]),
    );
    let multiply_equal = load(access, "MultiplyEqual_VectorFloat");
    harness.check(
        "vector scale assign",
        &multiply_equal,
        &[In::Out(V::Vec([1.0, -2.0, 4.0])), f(0.5)],
        ok_outs(bits([0.5, -1.0, 2.0]), vec![bits([0.5, -1.0, 2.0])]),
    );
    let rotate = load(access, "LessLess_VectorRotator");
    let unrotate = load(access, "GreaterGreater_VectorRotator");
    let rotated = harness.same("vector << rotator", &rotate, &[v(1.0, 0.0, 0.0), r(0, 16384, 0)]);
    let unrotated = harness.same("vector >> rotator", &unrotate, &[v(1.0, 0.0, 0.0), r(0, 16384, 0)]);
    assert_ne!(rotated.ret, unrotated.ret, "<< and >> are opposite rotations");
    let invert = load(access, "Invert");
    let inverted = harness.same(
        "invert",
        &invert,
        &[
            In::Out(V::Vec([1.0, 0.0, 0.0])),
            In::Out(V::Vec([0.0, 1.0, 0.0])),
            In::Out(V::Vec([0.0, 0.0, 1.0])),
        ],
    );
    assert_eq!(
        inverted.outs,
        [bits([1.0, 0.0, 0.0]), bits([0.0, 1.0, 0.0]), bits([0.0, 0.0, 1.0])],
        "inverting the identity basis"
    );
    let axes = load(access, "GetAxes");
    let unaxes = load(access, "GetUnAxes");
    let outs = || [In::Out(V::Vec([9.0; 3])), In::Out(V::Vec([9.0; 3])), In::Out(V::Vec([9.0; 3]))];
    let identity = [r(0, 0, 0)].into_iter().chain(outs()).collect::<Vec<_>>();
    harness.check(
        "axes of a zero rotator",
        &axes,
        &identity,
        ok_outs(R::Void, vec![bits([1.0, 0.0, 0.0]), bits([0.0, 1.0, 0.0]), bits([0.0, 0.0, 1.0])]),
    );
    harness.check(
        "unaxes of a zero rotator",
        &unaxes,
        &identity,
        ok_outs(R::Void, vec![bits([1.0, 0.0, 0.0]), bits([0.0, 1.0, 0.0]), bits([0.0, 0.0, 1.0])]),
    );
    let turned = [r(0, 16384, 0)].into_iter().chain(outs()).collect::<Vec<_>>();
    let forward = harness.same("axes of a quarter turn", &axes, &turned);
    let back = harness.same("unaxes of a quarter turn", &unaxes, &turned);
    assert_ne!(forward.outs, back.outs, "GetAxes and GetUnAxes use opposite orientations");
    let equal = load(access, "EqualEqual_RotatorRotator");
    harness.check("rotator equality", &equal, &[r(1, 2, 3), r(1, 2, 3)], ok(R::Bool(true)));
    harness.check("rotator inequality", &equal, &[r(1, 2, 3), r(1, 2, 4)], ok(R::Bool(false)));
    let add = load(access, "Add_RotatorRotator");
    harness.check("rotator add", &add, &[r(1, 2, 3), r(10, 20, 30)], ok(R::Rot([11, 22, 33])));
    let scale = load(access, "Multiply_RotatorFloat");
    harness.check("rotator scale", &scale, &[r(10, -20, 30), f(2.0)], ok(R::Rot([20, -40, 60])));
    // Normalize is name-resolved (retail declares native index 0).
    let normalize = load(access, "Normalize");
    harness.check(
        "normalize narrows to signed 16 bits",
        &normalize,
        &[r(65536 + 5, -1, 70000)],
        ok(R::Rot([5, -1, 4464])),
    );
    harness.fixture.finish();
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn string_natives_match_between_interpreted_and_compiled_callers() {
    let harness = Harness::new("string");
    let access = harness.fixture.access();
    let text_of = |value: &str| R::Str(text(value));
    let concat = load(access, "Concat_StrStr");
    harness.check("concat", &concat, &[s("ab"), s("cd")], ok(text_of("abcd")));
    harness.check("concat with an empty operand", &concat, &[s(""), s("cd")], ok(text_of("cd")));
    let at = load(access, "At_StrStr");
    harness.check("at inserts a space", &at, &[s("ab"), s("cd")], ok(text_of("ab cd")));
    let mid = load(access, "Mid");
    harness.check("mid with a count", &mid, &[s("hello"), i(1), i(3)], ok(text_of("ell")));
    harness.check(
        "mid omitting the count takes the rest",
        &mid,
        &[s("hello"), i(1), In::Omit],
        ok(text_of("ello")),
    );
    let left = load(access, "Left");
    harness.check("left", &left, &[s("hello"), i(2)], ok(text_of("he")));
    let right = load(access, "Right");
    harness.check("right", &right, &[s("hello"), i(2)], ok(text_of("lo")));
    let caps = load(access, "Caps");
    harness.check("caps", &caps, &[s("Hello1")], ok(text_of("HELLO1")));
    let len = load(access, "Len");
    harness.check("len", &len, &[s("hello")], ok(R::Int(5)));
    let in_str = load(access, "InStr");
    harness.check("instr found", &in_str, &[s("hello"), s("ll")], ok(R::Int(2)));
    harness.check("instr missing", &in_str, &[s("hello"), s("zz")], ok(R::Int(-1)));
    let chr = load(access, "Chr");
    harness.check("chr", &chr, &[i(65)], ok(text_of("A")));
    let asc = load(access, "Asc");
    harness.check("asc", &asc, &[s("A")], ok(R::Int(65)));
    let compare = load(access, "ComplementEqual_StrStr");
    harness.check("case-insensitive equality", &compare, &[s("AbC"), s("aBc")], ok(R::Bool(true)));
    let equal = load(access, "EqualEqual_StrStr");
    harness.check("case-sensitive equality", &equal, &[s("AbC"), s("aBc")], ok(R::Bool(false)));

    // Success and error paths release every marshalled argument and result string.
    let load_object = load(access, "DynamicLoadObject");
    let object_class = In::Val(V::Obj(access.native_class("Object").unwrap().cast()));
    for name in ["Core.A03MissingOptionalObject", "", "Core."] {
        for may_fail in [In::Omit, In::Val(V::Bool(false)), In::Val(V::Bool(true))] {
            let quiet = matches!(may_fail, In::Val(V::Bool(true)));
            take_output();
            harness.check(
                "missing or empty export returns None, including quiet optional loads",
                &load_object,
                &[s(name), object_class.clone(), may_fail],
                ok(R::Obj(0)),
            );
            // DynamicLoadObject passes LOAD_NoWarn, plus LOAD_Quiet for MayFail.
            // This fixture has no Core.int, so localization misses are separate.
            let lines: Vec<_> =
                take_output().into_iter().filter(|(category, _)| category != "Localization").collect();
            assert_eq!(lines.is_empty(), quiet, "{name:?}: {lines:?}");
            assert!(lines.iter().all(|(category, _)| category == "Warning"), "{name:?}: {lines:?}");
        }
    }
    harness.check(
        "MayFail still loads an existing class",
        &load_object,
        &[
            s("Core.Object"),
            In::Val(V::Obj(access.native_class("Class").unwrap().cast())),
            In::Val(V::Bool(true)),
        ],
        ok(R::Obj(access.native_class("Object").unwrap() as usize)),
    );
    // Prior function loads created Core.Object as a package group too. With
    // Object as the requested base, exact export matching falls back to the
    // newer package object; Class above still selects the real class export.
    let group = unsafe {
        access.find_object(
            access.native_class("Package").unwrap(),
            access.core_package(),
            access.intern_str("Object", crate::name_owner::FindName::Find).unwrap(),
            true,
        )
    };
    assert!(!group.is_null());
    harness.check(
        "Object-base fallback respects the existing same-name package",
        &load_object,
        &[s("Core.Object"), object_class, In::Val(V::Bool(true))],
        ok(R::Obj(group as usize)),
    );
    let long = "x".repeat(900);
    harness.check(
        "package-less missing name is caught before name interning",
        &load_object,
        &[s(&long), In::Val(V::Obj(access.native_class("Object").unwrap().cast())), In::Val(V::Bool(false))],
        ok(R::Obj(0)),
    );
    #[cfg(target_os = "macos")]
    {
        let chunk = "y".repeat(900);
        let _ = harness.interpreted(&concat, &[s(&chunk), s(&chunk)]);
        let _ = harness.interpreted(
            &load_object,
            &[s(&long), In::Val(V::Obj(ptr::null_mut())), In::Val(V::Bool(false))],
        );
        let before = heap_bytes_in_use();
        for _ in 0..64 {
            let _ = harness.interpreted(&concat, &[s(&chunk), s(&chunk)]);
            let _ = harness.interpreted(
                &load_object,
                &[s(&long), In::Val(V::Obj(ptr::null_mut())), In::Val(V::Bool(false))],
            );
            let _ = harness.compiled(&concat, &[s(&chunk), s(&chunk)]);
        }
        // Each interpreted call also builds a fresh synthetic caller function, so only a gross
        // per-call leak (the 1800-unit strings, 7 KiB per call) is distinguishable.
        let growth = heap_bytes_in_use().saturating_sub(before);
        assert!(growth < 8 * 1024 * 1024, "192 string calls retained {growth} bytes");
    }
    harness.fixture.finish();
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn object_class_state_and_config_natives_match_between_interpreted_and_compiled_callers() {
    let harness = Harness::new("object");
    let access = harness.fixture.access();
    let receiver = harness.receiver;
    let object = |value: *mut UObject| In::Val(V::Obj(value));
    let same_object = load(access, "EqualEqual_ObjectObject");
    harness.check("object equality", &same_object, &[object(receiver), object(receiver)], ok(R::Bool(true)));
    harness.check(
        "object vs none",
        &same_object,
        &[object(receiver), object(ptr::null_mut())],
        ok(R::Bool(false)),
    );
    let different = load(access, "NotEqual_ObjectObject");
    harness.check(
        "object inequality",
        &different,
        &[object(receiver), object(ptr::null_mut())],
        ok(R::Bool(true)),
    );
    let names = load(access, "EqualEqual_NameName");
    let alpha = access.intern_str("S2Alpha", FindName::Add).unwrap();
    let beta = access.intern_str("S2Beta", FindName::Add).unwrap();
    harness.check(
        "name equality",
        &names,
        &[In::Val(V::Name(alpha)), In::Val(V::Name(alpha))],
        ok(R::Bool(true)),
    );
    harness.check(
        "name inequality",
        &names,
        &[In::Val(V::Name(alpha)), In::Val(V::Name(beta))],
        ok(R::Bool(false)),
    );
    let package = access.native_class("Package").unwrap().cast::<UObject>();
    let base = access.native_class("Object").unwrap().cast::<UObject>();
    let child_of = load(access, "ClassIsChildOf");
    harness.check(
        "class is a child of its ancestor",
        &child_of,
        &[object(package), object(base)],
        ok(R::Bool(true)),
    );
    harness.check(
        "class is not a child of its descendant",
        &child_of,
        &[object(base), object(package)],
        ok(R::Bool(false)),
    );
    harness.check(
        "none is not a child",
        &child_of,
        &[object(ptr::null_mut()), object(base)],
        ok(R::Bool(false)),
    );
    let is_a = load(access, "IsA");
    let package_name = access.intern_str("Package", FindName::Add).unwrap();
    let object_name = access.intern_str("Object", FindName::Add).unwrap();
    harness.check("IsA own class", &is_a, &[In::Val(V::Name(package_name))], ok(R::Bool(true)));
    harness.check("IsA ancestor class", &is_a, &[In::Val(V::Name(object_name))], ok(R::Bool(true)));
    harness.check("IsA unrelated name", &is_a, &[In::Val(V::Name(alpha))], ok(R::Bool(false)));

    // State: a plain object has no state, so the queries are constant and a GotoState with both
    // names omitted resolves its default (the current state) at the omission point.
    let state_name = load(access, "GetStateName");
    let in_state = load(access, "IsInState");
    let reported = harness.same("state name", &state_name, &[]);
    assert!(matches!(reported.ret, R::Name(_)) && reported.error.is_none(), "{reported:?}");
    let none_state = harness.same("in state", &in_state, &[In::Val(V::Name(alpha))]);
    assert_eq!(none_state.ret, R::Bool(false));
    let goto = load(access, "GotoState");
    let transition = harness.same("GotoState with omitted state and label", &goto, &[In::Omit, In::Omit]);
    let supplied =
        harness.same("GotoState with an explicit state", &goto, &[In::Val(V::Name(alpha)), In::Omit]);
    assert_eq!(
        (transition.error.is_none(), supplied.error.is_none()),
        (true, true),
        "{transition:?} {supplied:?}"
    );

    // Config and localization read the same retail tables through both callers.
    let language = load(access, "GetLanguage");
    let language = harness.same("language", &language, &[]);
    assert_eq!(language.ret, R::Str(text("int")), "retail defaults select the INT language");
    let localize = load(access, "Localize");
    let missing =
        harness.same("localize a missing key", &localize, &[s("NoSuchSection"), s("NoSuchKey"), s("Core")]);
    assert!(missing.error.is_none() && matches!(missing.ret, R::Str(_)), "{missing:?}");
    let get_text = load(access, "GetPropertyText");
    let missing_property =
        harness.same("property text of a missing property", &get_text, &[s("NoSuchProperty")]);
    assert!(
        missing_property.error.is_none() && missing_property.ret == R::Str(Vec::new()),
        "{missing_property:?}"
    );
    let set_text = load(access, "SetPropertyText");
    let set_missing = harness.same("set a missing property", &set_text, &[s("NoSuchProperty"), s("1")]);
    assert!(set_missing.error.is_none(), "{set_missing:?}");
    let get_object_flags = harness.same("object flags text", &get_text, &[s("ObjectFlags")]);
    assert!(matches!(get_object_flags.ret, R::Str(ref words) if !words.is_empty()), "{get_object_flags:?}");
    // Log needs no caller context; Warn is attributed to the caller's script position, so a
    // compiled caller must record one (an interpreted caller always has it).
    let log = load(access, "Log");
    let logged = harness.same("log", &log, &[s("S2 log"), In::Omit]);
    assert_eq!(logged, ok(R::Void));
    let tagged = harness.same("tagged log", &log, &[s("S2 log"), In::Val(V::Name(alpha))]);
    assert_eq!(tagged, ok(R::Void));
    let warn = load(access, "Warn");
    let (warned, caller) = run_interpreted(&harness.fixture, receiver, &warn, &[s("S2 warn")], "Warn");
    assert_eq!(warned, ok(R::Void), "interpreted Warn");
    let no_caller = harness.compiled(&warn, &[s("S2 warn")]);
    assert!(no_caller.error.is_some(), "compiled Warn without a recorded caller is refused");
    let with_caller = run_compiled(
        access,
        receiver,
        &warn,
        &[s("S2 warn")],
        Some(NativeCaller { object: receiver, node: caller.cast(), offset: 0 }),
    );
    assert_eq!(with_caller, ok(R::Void), "compiled Warn with a caller");
    harness.fixture.finish();
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn random_natives_consume_the_seeded_sequence_identically_from_both_callers() {
    let harness = Harness::new("rng");
    let access = harness.fixture.access();
    let rand = load(access, "Rand");
    let frand = load(access, "FRand");
    let range = load(access, "RandRange");
    let vrand = load(access, "VRand");
    let rotrand = load(access, "RotRand");
    const SEED: u32 = 0x5eed_1234;
    let draw = |harness: &Harness, compiled: bool| -> Vec<R> {
        crate::rng_private::srand(SEED);
        let run = |native: &Native, inputs: &[In]| {
            let outcome =
                if compiled { harness.compiled(native, inputs) } else { harness.interpreted(native, inputs) };
            assert!(outcome.error.is_none(), "{outcome:?}");
            outcome.ret
        };
        vec![
            run(&rand, &[i(100)]),
            run(&rand, &[i(0)]),
            run(&frand, &[]),
            run(&range, &[f(-2.0), f(6.0)]),
            run(&vrand, &[]),
            run(&rotrand, &[In::Omit]),
            run(&rotrand, &[In::Val(V::Bool(true))]),
            run(&rand, &[i(7)]),
        ]
    };
    let via_bytecode = draw(&harness, false);
    let via_compiled = draw(&harness, true);
    assert_eq!(via_bytecode, via_compiled, "both callers consume the same sequence");
    // Reference: replay the raw draws with the original formulas. Rand(0) consumes nothing.
    crate::rng_private::srand(SEED);
    let raw = || access.rand();
    let first = raw() % 100;
    let second = raw() as f32 / i32::MAX as f32;
    assert_eq!(via_bytecode[0], R::Int(first));
    assert_eq!(via_bytecode[1], R::Int(0), "a non-positive bound draws nothing");
    assert_eq!(via_bytecode[2], R::Float(second.to_bits()), "FRand is one raw draw over i32::MAX");
    harness.fixture.finish();
}

/// Effect assertions of the retired frame assignment/identity executors: increments, aliased
/// operands, mixed-width assignments and the non-positive `Rand` bound.
#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn assignment_aliasing_and_rng_edges_match_between_interpreted_and_compiled_callers() {
    let harness = Harness::new("assign");
    let access = harness.fixture.access();
    let byte = |value: u8| In::Out(V::Byte(value));
    let int = |value: i32| In::Out(V::Int(value));
    for (name, start, expected_result, expected_value) in [
        ("AddAdd_PreByte", 255_u8, 0_u8, 0_u8),
        ("SubtractSubtract_PreByte", 0, 255, 255),
        ("AddAdd_Byte", 255, 255, 0),
        ("SubtractSubtract_Byte", 0, 0, 255),
    ] {
        harness.check(
            name,
            &load(access, name),
            &[byte(start)],
            ok_outs(R::Byte(expected_result), vec![R::Byte(expected_value)]),
        );
    }
    for (name, start, expected_result, expected_value) in [
        ("AddAdd_PreInt", i32::MAX, i32::MIN, i32::MIN),
        ("SubtractSubtract_PreInt", 10, 9, 9),
        ("AddAdd_Int", 10, 10, 11),
        ("SubtractSubtract_Int", i32::MIN, i32::MIN, i32::MAX),
    ] {
        harness.check(
            name,
            &load(access, name),
            &[int(start)],
            ok_outs(R::Int(expected_result), vec![R::Int(expected_value)]),
        );
    }
    harness.check(
        "float assign",
        &load(access, "AddEqual_FloatFloat"),
        &[In::Out(V::Float(1.5)), f(2.25)],
        ok_outs(R::Float(3.75_f32.to_bits()), vec![R::Float(3.75_f32.to_bits())]),
    );
    harness.check(
        "float multiply assign",
        &load(access, "MultiplyEqual_FloatFloat"),
        &[In::Out(V::Float(1.5)), f(-2.0)],
        ok_outs(R::Float((-3.0_f32).to_bits()), vec![R::Float((-3.0_f32).to_bits())]),
    );
    harness.check(
        "int divide by float",
        &load(access, "DivideEqual_IntFloat"),
        &[int(7), f(2.0)],
        ok_outs(R::Int(3), vec![R::Int(3)]),
    );
    harness.check(
        "int add assign",
        &load(access, "AddEqual_IntInt"),
        &[int(40), i(2)],
        ok_outs(R::Int(42), vec![R::Int(42)]),
    );
    // An lvalue that is also its own right operand: both reads precede the single write.
    harness.check(
        "A += A",
        &load(access, "AddEqual_IntInt"),
        &[int(21), In::Alias(0)],
        ok_outs(R::Int(42), vec![R::Int(42)]),
    );
    harness.check(
        "byte A *= A narrows",
        &load(access, "MultiplyEqual_ByteByte"),
        &[byte(20), In::Alias(0)],
        ok_outs(R::Byte(144), vec![R::Byte(144)]),
    );
    // The synthetic caller's struct locals carry no struct type, so the interpreter cannot read
    // one by value; the vector alias is therefore exercised from the compiled caller only.
    assert_eq!(
        harness.compiled(
            &load(access, "AddEqual_VectorVector"),
            &[In::Out(V::Vec([1.0, 2.0, 3.0])), In::Alias(0)]
        ),
        ok_outs(bits([2.0, 4.0, 6.0]), vec![bits([2.0, 4.0, 6.0])]),
        "compiled vector V += V"
    );

    // A non-positive bound is zero and consumes no draw.
    let rand = load(access, "Rand");
    for bound in [i32::MIN, -1, 0] {
        crate::rng_private::srand(0x1357);
        assert_eq!(harness.interpreted(&rand, &[i(bound)]), ok(R::Int(0)));
        assert_eq!(harness.compiled(&rand, &[i(bound)]), ok(R::Int(0)));
        let after = access.rand();
        crate::rng_private::srand(0x1357);
        assert_eq!(after, access.rand(), "Rand({bound}) must not draw");
    }
    harness.fixture.finish();
}

/// Probe enabling and `SaveConfig` run through the state/config owners from both callers.
#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn probe_and_config_natives_agree_between_interpreted_and_compiled_callers() {
    let harness = Harness::new("probe");
    let access = harness.fixture.access();
    let alpha = access.intern_str("S2Probe", FindName::Add).unwrap();
    for name in ["Enable", "Disable"] {
        let native = load(access, name);
        let outcome = harness.same(name, &native, &[In::Val(V::Name(alpha))]);
        assert_eq!(outcome.ret, R::Void, "{outcome:?}");
    }
    for name in ["SaveConfig", "StaticSaveConfig"] {
        let native = load(access, name);
        let outcome = harness.same(name, &native, &[]);
        assert_eq!(outcome.ret, R::Void, "{outcome:?}");
    }
    harness.fixture.finish();
}

/// One `(native, slot, callsite offset)` trace consumer, in trace order.
type Consumer = (String, i32, i32);

/// Builds `target(<nested natives>)` as a caller returning the target's value and returns the
/// entry offsets (the code position right after each call token, where its arguments begin).
fn trace_caller(
    harness: &Harness,
    name: &str,
    result_kind: &'static str,
    outer: &Native,
    nested: &[&Native],
) -> (*mut UFunction, i32, Vec<i32>) {
    let package = harness.fixture.access().native_class("Package").unwrap().cast::<UObject>();
    let props =
        [Prop { kind: result_kind, name: "ReturnValue", flags: CPF_PARM | CPF_RETURN, size: 4, mask: 0 }];
    let caller = make_function(&harness.fixture, package, name, 0, 2, &props);
    let mut code = vec![crate::expression_archive::token::RETURN];
    let call = |code: &mut Vec<u8>, native: &Native| {
        code.push(generated::EX_FinalFunction as u8);
        // SAFETY: the target is a live canonical function.
        code.extend(unsafe { (*native.function.cast::<UObject>()).index }.to_le_bytes());
        i32::try_from(code.len()).unwrap()
    };
    let outer_entry = call(&mut code, outer);
    let mut entries = Vec::new();
    for native in nested {
        entries.push(call(&mut code, native));
        if native.params().is_empty() {
            code.push(generated::EX_EndFunctionParms as u8);
        } else {
            emit(&mut code, &V::Int(10));
            code.push(generated::EX_EndFunctionParms as u8);
        }
    }
    code.extend([
        generated::EX_EndFunctionParms as u8,
        crate::expression_archive::token::RETURN,
        generated::EX_Nothing as u8,
    ]);
    attach_script(&harness.fixture, caller, code);
    (caller, outer_entry, entries)
}

fn run_trace_caller(harness: &Harness, caller: *mut UFunction) {
    let mut params = [0_u64; 4];
    let mut result = [0_u64; 4];
    // SAFETY: zeroed, correctly sized parameter and result slots.
    let outcome = unsafe {
        harness.fixture.access().execute_event(
            harness.receiver,
            caller,
            params.as_mut_ptr().cast(),
            result.as_mut_ptr().cast(),
        )
    };
    assert!(outcome.is_ok(), "{:?}", error_text(&outcome));
}

/// Child process (trace enabled by the parent): runs interpreted nested RNG callers, flushes
/// the process trace and records the consumers the old frame adapter would have reported.
#[test]
#[ignore = "child of rng_trace_scopes_match_the_frame_adapter; requires HP2_RNG_TRACE"]
fn rng_trace_child() {
    if std::env::var_os("HP2_RNG_TRACE_CHILD").is_none() {
        return;
    }
    let harness = Harness::new("rng-trace");
    let access = harness.fixture.access();
    let rand = load(access, "Rand");
    let frand = load(access, "FRand");
    let range = load(access, "RandRange");
    // Case A: RandRange(FRand(), FRand()): every draw is unconditional, arguments first.
    let range_params = range.params().len();
    assert_eq!(range_params, 2);
    let (caller_a, outer_a, nested_a) =
        trace_caller(&harness, "TraceA", "FloatProperty", &range, &[&frand, &frand]);
    // Case B: Rand(Rand(10)): the outer Rand(0) draws nothing.
    let (caller_b, outer_b, nested_b) = trace_caller(&harness, "TraceB", "IntProperty", &rand, &[&rand]);
    const SEED_A: u32 = 0x1357_9bdf;
    const SEED_B: u32 = 0x2468_ace0;
    let mut expected: Vec<Consumer> = vec![
        ("Core.Object.FRand".into(), 195, nested_a[0]),
        ("Core.Object.FRand".into(), 195, nested_a[1]),
        ("Core.Object.RandRange".into(), 1033, outer_a),
    ];
    crate::rng_private::srand(SEED_B);
    let inner = access.rand() % 10;
    crate::rng_private::srand(SEED_A);
    run_trace_caller(&harness, caller_a);
    crate::rng_private::srand(SEED_B);
    run_trace_caller(&harness, caller_b);
    expected.push(("Core.Object.Rand".into(), 167, nested_b[0]));
    if inner > 0 {
        expected.push(("Core.Object.Rand".into(), 167, outer_b));
    }
    crate::ansi_trace::flush_process_state();
    harness.fixture.finish();
    let lines: Vec<String> =
        expected.iter().map(|(name, slot, offset)| format!("{name} {slot} {offset}")).collect();
    std::fs::write(std::env::var_os("HP2_RNG_TRACE_EXPECTED").expect("expected path"), lines.join("\n"))
        .unwrap();
}

fn trace_consumers(text: &str) -> Vec<Consumer> {
    const KEY: &str = "\"native\":\"";
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(KEY) {
        rest = &rest[at + KEY.len()..];
        let name = &rest[..rest.find('"').unwrap()];
        let slot_key = "\"native_slot\":";
        let slot_at = rest.find(slot_key).unwrap() + slot_key.len();
        let slot_end = rest[slot_at..].find(',').unwrap() + slot_at;
        let offset_key = "\"callsite_offset\":";
        let offset_at = rest.find(offset_key).unwrap() + offset_key.len();
        let offset_end = rest[offset_at..].find('}').unwrap() + offset_at;
        found.push((
            name.to_owned(),
            rest[slot_at..slot_end].parse().unwrap(),
            rest[offset_at..offset_end].parse().unwrap(),
        ));
    }
    found
}

/// `HP2_RNG_TRACE` is compared whole-trace between builds, so interpreted RNG natives must keep
/// the frame adapter's trace scopes: opened before the arguments, at the code offset where the
/// arguments begin, nested around the natives the arguments call. The expected consumers are
/// the entry offsets in the emitted bytecode, the frame adapter's `Stack.Code - Script(0)`.
#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn rng_trace_scopes_match_the_frame_adapter() {
    let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("HP2_ARTIFACT_DIR"));
    let root = root.join(format!("rng-trace-scope-{}", std::process::id()));
    std::fs::create_dir(&root).expect("new trace evidence directory");
    let trace = root.join("trace.json");
    let expected_path = root.join("expected.txt");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "frame_free_native::tests::core_natives::rng_trace_child",
            "--exact",
            "--ignored",
            "--test-threads=1",
        ])
        .env("HP2_RNG_TRACE_CHILD", "1")
        .env("HP2_RNG_TRACE", &trace)
        .env("HP2_RNG_TRACE_LIMIT", "64")
        .env("HP2_RNG_TRACE_EXPECTED", &expected_path)
        .env_remove("HP2_GLOBAL_TICK_TRACE")
        .env_remove("HP2_STARTUP_RNG_PHASE_TRACE")
        .env_remove("HP2_FIRE_TEXTURE_TRACE")
        .output()
        .expect("spawn trace child");
    assert!(output.status.success(), "{output:?}");
    let expected: Vec<Consumer> = std::fs::read_to_string(&expected_path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut parts = line.split(' ');
            (
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().parse().unwrap(),
                parts.next().unwrap().parse().unwrap(),
            )
        })
        .collect();
    let text = std::fs::read_to_string(&trace).expect("trace output");
    assert_eq!(trace_consumers(&text), expected, "interpreted RNG trace scopes");
    // The child's own peek at the seeded sequence is the one draw without a consumer.
    assert!(text.contains(&format!("\"count\":{},", expected.len() + 1)), "one sample per draw: {text}");
    assert!(
        text.contains("\"ordinal\":0,\"raw\":")
            && text.contains("\"consumer\":null,\"outer_consumer\":null}"),
        "{text}"
    );
}

/// Missing loads report through `UObject::SafeLoadError` (UnObj.cpp) with retail `Core.int`
/// texts: a warning unless `LOAD_Quiet`, a GWarn Log echo unless `LOAD_NoWarn`, fatal under
/// `LOAD_NoFail` or `-STRICT`. `GetPackageLinker` and `StaticLoadClass` each report the error
/// their `LOAD_Throw` load rethrew, so those failures are reported twice.
#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT"]
fn missing_loads_report_through_safe_load_error() {
    const NO_FAIL: u32 = 0x0001;
    const NO_WARN: u32 = 0x0002;
    const QUIET: u32 = 0x2000;
    let warning = |text: &str| ("Warning".to_owned(), text.to_owned());
    let log = |text: &str| ("Log".to_owned(), text.to_owned());
    let object_error = "Failed to find object 'Object Core.A03Missing'";
    let object = format!("Failed to load 'Object Core.A03Missing': {object_error}");
    let package_error = "Can't find file for package 'A03NoPackage'";
    let package_linker = format!("Failed to load 'A03NoPackage': {package_error}");
    let package = format!("Failed to load 'Object A03NoPackage.Thing': {package_error}");

    let fixture = open_retail_with("safe-load", &["Core.int"], Vec::new());
    let access = fixture.access();
    let object_class = access.native_class("Object").unwrap();
    let load = |name: &str, flags: u32| {
        let warnings = access.warning_count();
        take_output();
        // SAFETY: the class is canonical and the outer is null.
        let result = unsafe { access.static_load_object(object_class, ptr::null_mut(), &text(name), flags) };
        (result, take_output(), access.warning_count() - warnings)
    };
    for (flags, expected) in [
        (0, vec![warning(&object), log(&object)]),
        (NO_WARN, vec![warning(&object)]),
        (NO_WARN | QUIET, vec![]),
    ] {
        let (result, lines, warnings) = load("Core.A03Missing", flags);
        assert_eq!(result, Ok(ptr::null_mut()), "flags {flags:#x}");
        assert_eq!(warnings, expected.iter().filter(|(category, _)| category == "Warning").count() as i32);
        assert_eq!(lines, expected, "flags {flags:#x}");
    }
    let (result, lines, _) = load("Core.A03Missing", NO_FAIL);
    assert!(result.unwrap_err().to_string().starts_with(&object), "LOAD_NoFail is fatal");
    assert_eq!(lines, [warning(&object)]);
    for (name, error, messages) in [
        (
            "",
            "Can't resolve package name",
            vec![
                "Failed to load 'NULL': Can't resolve package name",
                "Failed to load 'Object None.': Can't resolve package name",
            ],
        ),
        (
            "Core.",
            "Failed to find object 'Object Core.'",
            vec!["Failed to load 'Object Core.': Failed to find object 'Object Core.'"],
        ),
    ] {
        for (flags, quiet) in [(NO_WARN, false), (NO_WARN | QUIET, true)] {
            let (result, lines, warnings) = load(name, flags);
            assert_eq!(result, Ok(ptr::null_mut()), "{name:?}, flags {flags:#x}");
            let expected =
                if quiet { Vec::new() } else { messages.iter().map(|message| warning(message)).collect() };
            assert_eq!(warnings as usize, expected.len(), "{name:?}, flags {flags:#x}");
            assert_eq!(lines, expected, "{name:?}, flags {flags:#x}");
        }
        let (result, lines, _) = load(name, NO_WARN | 0x0008);
        assert!(result.unwrap_err().to_string().starts_with(error), "LOAD_Throw rethrows {name:?}");
        assert_eq!(lines, messages.iter().map(|message| warning(message)).collect::<Vec<_>>());
        let (result, _, _) = load(name, NO_FAIL);
        assert!(
            result.unwrap_err().to_string().starts_with(*messages.last().unwrap()),
            "LOAD_NoFail is fatal for {name:?}"
        );
    }
    let (result, lines, _) = load("A03NoPackage.Thing", 0);
    assert_eq!(result, Ok(ptr::null_mut()));
    assert_eq!(lines, [warning(&package_linker), warning(&package), log(&package)]);
    // ResolveName creates the groups first, but StaticLoadObject then normalizes
    // its outer to the root package before GetPackageLinker and its catch.
    let (result, lines, _) = load("A03NoPackage.A03Group.Thing", 0);
    assert_eq!(result, Ok(ptr::null_mut()));
    assert_eq!(lines, [warning(&package_linker), warning(&package), log(&package)]);
    let package_class = access.native_class("Package").unwrap();
    let name = |text: &str| access.intern_str(text, crate::name_owner::FindName::Find).unwrap();
    // SAFETY: lookups only; the class and outers are canonical or null.
    let root = unsafe { access.find_object(package_class, ptr::null_mut(), name("A03NoPackage"), true) };
    assert!(!root.is_null(), "the missing package survives its failed load");
    // SAFETY: as above.
    let group = unsafe { access.find_object(package_class, root, name("A03Group"), true) };
    assert!(!group.is_null(), "the group package survives its failed load");
    let disallowed = "Failed to find object 'Object A03Disallowed.Thing'";
    let (result, lines, _) = load("A03Disallowed.A03Group.Thing", NO_WARN | 0x0040);
    assert_eq!(result, Ok(ptr::null_mut()));
    assert_eq!(lines, [warning(&format!("Failed to load 'Object A03Disallowed.Thing': {disallowed}"))]);
    // SAFETY: as above.
    let root = unsafe { access.find_object(package_class, ptr::null_mut(), name("A03Disallowed"), true) };
    assert!(!root.is_null(), "LOAD_DisallowFiles still creates the resolved package");
    let group_error = "Failed to find object 'Object Core.A03Missing'";
    let (result, lines, _) = load("Core.A03Group.A03Missing", NO_WARN);
    assert_eq!(result, Ok(ptr::null_mut()));
    assert_eq!(lines, [warning(&format!("Failed to load 'Object Core.A03Missing': {group_error}"))]);
    let configured_error = "Can't find 'ini:Engine.Engine.A03Missing' in configuration file";
    let (result, lines, _) = load("ini:Engine.Engine.A03Missing", NO_WARN);
    assert_eq!(result, Ok(ptr::null_mut()));
    assert_eq!(
        lines,
        [warning(&format!("Failed to load 'Object None.ini:Engine.Engine.A03Missing': {configured_error}"))]
    );

    let class_error = "Failed to find object 'Class Core.A03MissingClass'";
    take_output();
    // SAFETY: the base class is canonical and the outer is null.
    let class =
        unsafe { access.static_load_class(object_class, ptr::null_mut(), &text("Core.A03MissingClass"), 0) };
    assert_eq!(class, Ok(ptr::null_mut()));
    assert_eq!(
        take_output(),
        [
            warning(&format!("Failed to load 'Class Core.A03MissingClass': {class_error}")),
            warning(class_error),
            log(class_error),
        ]
    );
    fixture.finish();

    let strict = open_retail_with("safe-load-strict", &["Core.int"], text("-STRICT"));
    let access = strict.access();
    let object_class = access.native_class("Object").unwrap();
    for (name, expected) in [
        ("Core.A03Missing", object.as_str()),
        ("A03NoPackage.Thing", package_linker.as_str()),
        ("", "Failed to load 'NULL': Can't resolve package name"),
        ("Core.", "Failed to load 'Object Core.': Failed to find object 'Object Core.'"),
    ] {
        take_output();
        // SAFETY: the class is canonical and the outer is null.
        let result =
            unsafe { access.static_load_object(object_class, ptr::null_mut(), &text(name), NO_WARN | QUIET) };
        assert!(result.unwrap_err().to_string().starts_with(expected), "strict makes {name} fatal");
        assert_eq!(take_output(), [warning(expected)], "strict reports {name} before failing");
    }
    strict.finish();
}

#[test]
#[ignore = "requires the authenticated retail Core.u and Core.int"]
fn load_resolution_orders_packages_before_linker_and_preserves_fallbacks() {
    const QUIET: u32 = 0x2002;
    const DISALLOW_FILES: u32 = 0x0040;
    let fixture = unloaded_retail_with("resolve-order", &["Core.int"], Vec::new());
    let access = fixture.access();
    let object_class = access.native_class("Object").unwrap();
    let package_class = access.native_class("Package").unwrap();
    let commandlet = access.native_class("Commandlet").unwrap();
    // SAFETY: canonical classes, a null outer, and authenticated retail Core.u.
    let loaded = unsafe {
        access
            .static_load_class(commandlet, ptr::null_mut(), &text("Core.A03BeforeLinker.SimpleCommandlet"), 1)
            .unwrap()
    };
    assert!(!loaded.is_null());
    let group_name = access.intern_str("A03BeforeLinker", crate::name_owner::FindName::Find).unwrap();
    // SAFETY: lookup within the canonical Core package.
    let group = unsafe { access.find_object(package_class, access.core_package(), group_name, false) };
    assert!(
        !group.is_null(),
        "ResolveName leaves the group even though export lookup uses the top-level package"
    );
    let linker = unsafe { (*loaded.cast::<UObject>())._linker }.cast::<UObject>();
    let position = |object| (0..access.object_count()).find(|&row| access.object_at(row) == object).unwrap();
    assert!(position(group) < position(linker), "the group is published before the package linker");
    // SAFETY: ResolveName creates the prefix under Core, not at the top level.
    let relative = unsafe {
        access
            .static_load_class(
                commandlet,
                access.core_package(),
                &text("A03Relative.SimpleCommandlet"),
                QUIET,
            )
            .unwrap()
    };
    assert_eq!(relative, loaded);
    let name = access.intern_str("A03TransientOnly", crate::name_owner::FindName::Add).unwrap();
    // SAFETY: canonical class and transient package.
    let transient = unsafe {
        access.construct_object(object_class, access.transient_package(), name, 0, ptr::null_mut()).unwrap()
    };
    assert!(!transient.is_null());
    assert!(
        // SAFETY: a null outer does not mean the transient package.
        unsafe {
            access
                .static_load_object(object_class, ptr::null_mut(), &text("A03TransientOnly"), QUIET)
                .unwrap()
        }
        .is_null()
    );
    assert_eq!(
        unsafe {
            access.static_load_object(object_class, ptr::null_mut(), &text("Core"), DISALLOW_FILES).unwrap()
        },
        access.core_package(),
        "DisallowFiles falls back to lookup with the actual null outer",
    );
    // SAFETY: the package map is a canonical native object with an empty sandbox.
    let sandbox = unsafe {
        access
            .construct_object(
                access.native_class("PackageMap").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap()
    };
    take_output();
    // SAFETY: all records are live in this fixture. Sandbox rejection must still
    // permit StaticFindObject to return an already loaded class.
    let cached = unsafe {
        access
            .static_load_class_with_package_map(
                commandlet,
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                0,
                sandbox.cast(),
            )
            .unwrap()
    };
    assert_eq!(cached, loaded);
    assert_eq!(
        take_output(),
        [("Log".to_owned(), "Package 'Core' is not accessible in this sandbox".to_owned())]
    );
    // A missing package through an existing outer chain still attempts its root file.
    // SAFETY: package construction uses canonical native classes and live outers.
    let unloaded = unsafe {
        access
            .construct_object(
                package_class,
                ptr::null_mut(),
                access.intern_str("A03UnloadedOuter", crate::name_owner::FindName::Add).unwrap(),
                0,
                ptr::null_mut(),
            )
            .unwrap()
    };
    let nested = unsafe {
        access
            .construct_object(
                package_class,
                unloaded,
                access.intern_str("A03Nested", crate::name_owner::FindName::Add).unwrap(),
                0,
                ptr::null_mut(),
            )
            .unwrap()
    };
    take_output();
    assert!(unsafe { access.static_load_object(object_class, nested, &text("Thing"), 2).unwrap() }.is_null());
    let package_error = "Can't find file for package 'A03UnloadedOuter'";
    assert_eq!(
        take_output(),
        [
            ("Warning".to_owned(), format!("Failed to load 'A03UnloadedOuter': {package_error}")),
            (
                "Warning".to_owned(),
                format!("Failed to load 'Object A03UnloadedOuter.Thing': {package_error}")
            ),
        ]
    );
    // The default remap retries after the original EndLoad. NoRemap prevents it.
    let share_name = access.intern_str("UnrealShare", crate::name_owner::FindName::Add).unwrap();
    let share = unsafe {
        access.construct_object(package_class, ptr::null_mut(), share_name, 0, ptr::null_mut()).unwrap()
    };
    let target_name = access.intern_str("A03Remapped", crate::name_owner::FindName::Add).unwrap();
    let target =
        unsafe { access.construct_object(object_class, share, target_name, 0, ptr::null_mut()).unwrap() };
    assert_eq!(
        unsafe {
            access
                .static_load_object(
                    object_class,
                    ptr::null_mut(),
                    &text("UnrealI.A03Remapped"),
                    QUIET | DISALLOW_FILES,
                )
                .unwrap()
        },
        target,
    );
    assert!(
        unsafe {
            access
                .static_load_object(
                    object_class,
                    ptr::null_mut(),
                    &text("UnrealI.A03Remapped"),
                    QUIET | DISALLOW_FILES | 0x4000,
                )
                .unwrap()
        }
        .is_null()
    );
    // A wrong base is an ordinary caught load failure unless the flags demand
    // a throw or fatal result. The absent third original vararg is not emulated.
    assert!(
        unsafe {
            access
                .static_load_class(package_class, ptr::null_mut(), &text("Core.SimpleCommandlet"), QUIET)
                .unwrap()
        }
        .is_null()
    );
    assert!(
        unsafe {
            access.static_load_class(
                package_class,
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                QUIET | 8,
            )
        }
        .is_err()
    );
    fixture.finish();
}

#[test]
#[ignore = "requires the authenticated retail Core.u and Core.int"]
fn verify_load_checks_export_existence_without_creating_the_export() {
    const VERIFY: u32 = 0x0010;
    let fixture = unloaded_retail_with("verify-export", &["Core.int"], Vec::new());
    let access = fixture.access();
    let function_class = access.native_class("Function").unwrap();
    let object_class = access.native_class("Object").unwrap();
    let name = access.intern_str("DynamicLoadObject", crate::name_owner::FindName::Add).unwrap();
    // SAFETY: all records belong to this fixture; the declaration has not loaded.
    let find = || unsafe { access.find_object(function_class, object_class.cast(), name, false) };
    assert!(find().is_null());
    // SAFETY: canonical class/null outer. The verification sentinel is compared
    // by address only, never treated as a live UObject.
    let verified = unsafe {
        access
            .static_load_object(
                function_class,
                ptr::null_mut(),
                &text("Core.Object.DynamicLoadObject"),
                VERIFY | 1,
            )
            .unwrap()
    };
    assert_eq!(verified as usize, usize::MAX);
    assert!(find().is_null(), "verification must not instantiate the function export");
    // SAFETY: the ordinary load returns a live canonical function.
    let loaded = unsafe {
        access
            .static_load_object(function_class, ptr::null_mut(), &text("Core.Object.DynamicLoadObject"), 1)
            .unwrap()
    };
    assert!(!loaded.is_null());
    assert_eq!(find(), loaded);
    let cached_verified = unsafe {
        access
            .static_load_object(
                function_class,
                ptr::null_mut(),
                &text("Core.Object.DynamicLoadObject"),
                VERIFY | 1,
            )
            .unwrap()
    };
    assert_eq!(cached_verified as usize, usize::MAX, "the linker result precedes cached-object lookup");
    fixture.finish();
}
