//! Retail-shaped declarations of the Canvas/ScriptedTexture/Decal/Actor-audio natives that slice S5a
//! moved onto the frame-free ABI, plus helpers that call them through both callers.
//!
//! The data-none owner contracts have no Engine.u, so [`declared`] authors each declaration the
//! way the loader would produce it: a native `UFunction` linked under its declaring class whose
//! reflected parameter layout equals the retail layout recorded in [`DECLARATIONS`]. The table
//! was generated from the frozen retail declaration dump
//! `out/task-script-rust/20261114T225236Z/shipping-empty-local-runtime-01/metadata-layout/layouts.json`
//! (one entry per native S5a registers; flags, offsets, sizes and type identities verbatim).
//! Binding goes through the production postload path.
#![allow(dead_code)]

use hp2_abi::FVector;
use hp2_abi::engine::generated::TArrayRaw;
use hp2_abi::engine::generated::{
    UBoolProperty, UField, UFunction, UObject, UObjectProperty, UProperty, UStruct, UStructProperty,
};
use hp2_core::core_access::{CoreAccess, RuntimeResult};
use hp2_core::expression_archive::token;
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, CallValue, NativeCall, NativeCaller, OutDestination};
use std::ptr;

const CPF_CTOR_LINK: u32 = 0x40_0000;

#[derive(Clone, Copy, Debug)]
pub struct Prop {
    pub name: &'static str,
    pub kind: &'static str,
    pub offset: i32,
    pub size: i32,
    pub dim: i32,
    pub flags: u32,
    pub mask: u32,
    pub ty: Option<&'static str>,
    pub inner: Option<&'static Prop>,
}

#[derive(Clone, Copy, Debug)]
pub struct Decl {
    pub class: &'static str,
    pub name: &'static str,
    pub index: u16,
    pub flags: u32,
    pub parms_size: i32,
    pub num_parms: i32,
    pub return_offset: u16,
    pub size: i32,
    pub props: &'static [Prop],
}

pub fn find_decl(class: &str, name: &str) -> Option<&'static Decl> {
    DECLARATIONS.iter().find(|decl| decl.class == class && decl.name == name)
}

unsafe fn script_struct(access: CoreAccess<'_>, name: &str) -> *mut UObject {
    unsafe {
        let object = access.native_class("Core.Object").unwrap();
        let existing = access.find_field(
            object.cast(),
            access.intern_str(name, FindName::Add).unwrap(),
            access.native_class("Core.Struct").unwrap(),
        );
        if !existing.is_null() {
            return existing.cast();
        }
        let created = access
            .construct_object(
                access.native_class("Core.Struct").unwrap(),
                object.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                0,
                ptr::null_mut(),
            )
            .unwrap();
        // Retail member layouts: Vector 3 floats, Rotator 3 ints, Color 4 bytes (B, G, R, A).
        let (size, members): (i32, &[(&str, &str, i32, i32)]) = match name {
            "Vector" => (
                12,
                &[
                    ("X", "Core.FloatProperty", 0, 4),
                    ("Y", "Core.FloatProperty", 4, 4),
                    ("Z", "Core.FloatProperty", 8, 4),
                ],
            ),
            "Rotator" => (
                12,
                &[
                    ("Pitch", "Core.IntProperty", 0, 4),
                    ("Yaw", "Core.IntProperty", 4, 4),
                    ("Roll", "Core.IntProperty", 8, 4),
                ],
            ),
            "Color" => (
                4,
                &[
                    ("B", "Core.ByteProperty", 0, 1),
                    ("G", "Core.ByteProperty", 1, 1),
                    ("R", "Core.ByteProperty", 2, 1),
                    ("A", "Core.ByteProperty", 3, 1),
                ],
            ),
            other => panic!("no retail struct layout for {other}"),
        };
        (*created.cast::<UStruct>()).properties_size = size;
        (*created.cast::<UStruct>()).properties_align = 4;
        let mut previous = ptr::null_mut::<UProperty>();
        for &(component, kind, offset, width) in members {
            let property = make_property(
                access,
                created,
                &Prop {
                    name: component,
                    kind,
                    offset,
                    size: width,
                    dim: 1,
                    flags: 0,
                    mask: 0,
                    ty: None,
                    inner: None,
                },
            );
            if previous.is_null() {
                (*created.cast::<UStruct>()).children = property.cast();
            } else {
                (*previous.cast::<UField>()).next = property.cast();
            }
            previous = property;
        }
        created
    }
}

unsafe fn make_property(access: CoreAccess<'_>, outer: *mut UObject, prop: &Prop) -> *mut UProperty {
    unsafe {
        let property = access
            .construct_object(
                access.native_class(prop.kind).unwrap(),
                outer,
                access.intern_str(prop.name, FindName::Add).unwrap(),
                0x4000,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UProperty>();
        (*property).array_dim = prop.dim;
        (*property).element_size = prop.size;
        (*property).offset = prop.offset;
        (*property).property_flags = prop.flags;
        let class = |identity: &str| {
            access.native_class(identity).unwrap_or_else(|error| panic!("{identity}: {error:?}"))
        };
        match prop.kind {
            "Core.BoolProperty" => (*property.cast::<UBoolProperty>()).bit_mask = prop.mask,
            "Core.ObjectProperty" => {
                (*property.cast::<UObjectProperty>()).property_class = class(prop.ty.unwrap()).cast()
            }
            "Core.StructProperty" => {
                (*property.cast::<UStructProperty>()).r#struct =
                    script_struct(access, prop.ty.unwrap().rsplit('.').next().unwrap()).cast()
            }
            _ => {}
        }
        property
    }
}

/// Authors one native declaration under its declaring class and binds it through postload.
///
/// # Safety
/// `access` is a live owner with the Engine natives registered and the Engine classes native.
pub unsafe fn declare(access: CoreAccess<'_>, decl: &Decl) -> *mut UFunction {
    unsafe {
        let class = access.native_class(decl.class).unwrap();
        let function = access
            .construct_object(
                access.native_class("Core.Function").unwrap(),
                class.cast(),
                access.intern_str(decl.name, FindName::Add).unwrap(),
                0x4000,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let (mut previous, mut ctor_previous) = (ptr::null_mut::<UProperty>(), ptr::null_mut::<UProperty>());
        for prop in decl.props {
            let property = make_property(access, function.cast(), prop);
            if previous.is_null() {
                (*function.cast::<UStruct>()).children = property.cast();
            } else {
                (*previous.cast::<UField>()).next = property.cast();
            }
            previous = property;
            if prop.flags & CPF_CTOR_LINK != 0 {
                if ctor_previous.is_null() {
                    (*function.cast::<UStruct>()).constructor_link = property.cast();
                } else {
                    (*ctor_previous).constructor_link_next = property.cast();
                }
                ctor_previous = property;
            }
        }
        (*function).function_flags = decl.flags;
        (*function).i_native = decl.index;
        (*function).num_parms = decl.num_parms.try_into().unwrap();
        (*function).parms_size = decl.parms_size.try_into().unwrap();
        (*function).return_value_offset = decl.return_offset;
        (*function.cast::<UStruct>()).properties_size = decl.size;
        (*function.cast::<UStruct>()).properties_align = 4;
        // Link under the declaring class, ahead of its existing fields, as the declaration search walks them.
        (*function.cast::<UField>()).next = (*class.cast::<UStruct>()).children;
        (*class.cast::<UStruct>()).children = function.cast();
        (*function.cast::<UObject>()).object_flags |= hp2_core::object_lifecycle::RF_NEED_POST_LOAD;
        access.conditional_post_load(function.cast()).unwrap();
        function
    }
}

/// Returns the declaration of `class.name`, authoring and binding it on first use for this owner.
///
/// # Safety
/// As [`declare`]; `class.name` must be in [`DECLARATIONS`].
pub unsafe fn declared(access: CoreAccess<'_>, class: &str, name: &str) -> *mut UFunction {
    unsafe {
        let decl = find_decl(class, name).unwrap_or_else(|| panic!("no S5a declaration for {class}.{name}"));
        let function_class = access.native_class("Core.Function").unwrap();
        let mut field = (*access.native_class(class).unwrap().cast::<UStruct>()).children.cast::<UField>();
        while !field.is_null() {
            if (*field.cast::<UObject>()).class == function_class.cast()
                && (*field.cast::<UFunction>()).i_native == decl.index
                && i32::from_ne_bytes((*field.cast::<UObject>()).name)
                    == access.intern_str(name, FindName::Add).unwrap()
            {
                return field.cast();
            }
            field = (*field).next.cast();
        }
        declare(access, decl)
    }
}

/// One compiled-caller invocation of the declared `class.name`: `fill` writes the arguments
/// through typed setters (managed strings included), then the function runs through
/// `execute_script_function`; `read` observes the call before every string slot is destroyed.
///
/// `presence` is per declared argument (the return value is not an argument).
///
/// # Safety
/// `object` is a live canonical receiver of the declaring class.
pub unsafe fn compiled<T>(
    access: CoreAccess<'_>,
    object: *mut UObject,
    class: &str,
    name: &str,
    presence: &[bool],
    destinations: &[OutDestination],
    fill: impl FnOnce(&mut NativeCall<'_>),
    read: impl FnOnce(&NativeCall<'_>) -> T,
) -> RuntimeResult<T> {
    unsafe {
        let function = declared(access, class, name);
        let decl = find_decl(class, name).unwrap();
        let signature = access.reflected_script_signature(function)?;
        let mut storage = [0_u128; 4];
        assert!(size_of_val(&storage) >= decl.size as usize);
        let base = storage.as_mut_ptr().cast::<u8>();
        let outcome = {
            let mut call = NativeCall::new(
                signature,
                CallStorage { address: base, len: size_of_val(&storage) },
                None,
                presence,
                destinations,
            )?;
            call.set_caller(NativeCaller { object, node: function.cast(), offset: 0 });
            fill(&mut call);
            access.execute_script_function(object, function, &mut call).map(|()| read(&call))
        };
        for prop in decl.props.iter().filter(|prop| prop.kind == "Core.StrProperty") {
            access.destroy_owned_fstring(base.add(prop.offset as usize).cast()).unwrap();
        }
        outcome
    }
}

/// One argument of a native call, described once and lowered to both callers.
#[derive(Clone, Copy, Debug)]
pub enum A<'a> {
    Float(f32),
    Int(i32),
    Bool(bool),
    Byte(u8),
    Str(&'a str),
    Object(*mut UObject),
    /// FColor bytes `[r, g, b, a]`; bytecode carries them as one little-endian int constant of `[r, g, b, a]`.
    Color([u8; 4]),
    Vector(FVector),
    /// Omitted optional (`EX_Nothing` / absent presence).
    Omit,
    /// An out argument bound to output slot `n` (a caller local / a caller destination).
    Out(usize),
}

/// What the native returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ret {
    Void,
    Object,
    Int,
    Bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Caller {
    Interpreted,
    Compiled,
}

/// Observed result of one invocation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outcome {
    pub object: usize,
    pub int: i32,
    pub outs: [f32; 2],
}

// The borrowed Vec backing a script must be detached even during unwinding.
struct Script {
    function: *mut UFunction,
    _code: Vec<u8>,
}
impl Script {
    unsafe fn new(function: *mut UFunction, mut code: Vec<u8>) -> Self {
        unsafe {
            (*function.cast::<UStruct>()).script =
                TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
        }
        Self { function, _code: code }
    }
}
impl Drop for Script {
    fn drop(&mut self) {
        // SAFETY: the owner and function outlive this guard, including on unwind.
        unsafe {
            (*self.function.cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
        }
    }
}

fn units(text: &str) -> Vec<u32> {
    text.encode_utf16().map(u32::from).collect()
}

unsafe fn bytecode(arg: &A<'_>, locals: &[*mut UProperty; 2]) -> Vec<u8> {
    unsafe {
        let mut code = Vec::new();
        match *arg {
            A::Float(value) => {
                code.push(token::FLOAT_CONST);
                code.extend(value.to_le_bytes());
            }
            A::Int(value) => {
                code.push(token::INT_CONST);
                code.extend(value.to_le_bytes());
            }
            A::Bool(value) => code.push(if value { token::TRUE } else { token::FALSE }),
            A::Byte(value) => {
                code.push(token::BYTE_CONST);
                code.push(value);
            }
            A::Str(text) => {
                code.push(token::UNICODE_STRING_CONST);
                for unit in text.encode_utf16().chain([0]) {
                    code.extend(unit.to_le_bytes());
                }
            }
            A::Object(object) => {
                if object.is_null() {
                    code.push(token::NO_OBJECT);
                } else {
                    code.push(token::OBJECT_CONST);
                    code.extend((*object).index.to_le_bytes());
                }
            }
            A::Color(bytes) => {
                code.push(token::INT_CONST);
                code.extend(bytes);
            }
            A::Vector(value) => {
                code.push(token::VECTOR_CONST);
                for component in [value.x, value.y, value.z] {
                    code.extend(component.to_le_bytes());
                }
            }
            A::Omit => code.push(token::NOTHING),
            A::Out(slot) => {
                code.push(token::LOCAL_VARIABLE);
                code.extend((*locals[slot].cast::<UObject>()).index.to_le_bytes());
            }
        }
        code
    }
}

/// Authors an interpreted caller function under `class`: a zero-parameter script whose optional
/// return value sits at offset 0 and whose two float locals `Out0`/`Out1` sit at offsets 8 and 12.
unsafe fn probe(
    access: CoreAccess<'_>,
    class: *mut UObject,
    ret: Option<&'static str>,
    local_kind: &'static str,
) -> (*mut UFunction, [*mut UProperty; 2]) {
    unsafe {
        let function = access
            .construct_object(
                access.native_class("Core.Function").unwrap(),
                class,
                0,
                0x4000,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let mut chain = Vec::new();
        if let Some(kind) = ret {
            let (size, ty, mask) = match kind {
                "Core.ObjectProperty" => (8, Some("Core.Object"), 0),
                "Core.BoolProperty" => (4, None, 1),
                "Core.FloatProperty" => (4, None, 0),
                _ => (4, None, 0),
            };
            chain.push(make_property(
                access,
                function.cast(),
                &Prop {
                    name: "ReturnValue",
                    kind,
                    offset: 0,
                    size,
                    dim: 1,
                    flags: 0x580,
                    mask,
                    ty,
                    inner: None,
                },
            ));
        }
        let locals = [8, 12].map(|offset| {
            make_property(
                access,
                function.cast(),
                &Prop {
                    name: if offset == 8 { "Out0" } else { "Out1" },
                    kind: local_kind,
                    offset,
                    size: 4,
                    dim: 1,
                    flags: 0,
                    mask: 0,
                    ty: None,
                    inner: None,
                },
            )
        });
        chain.extend(locals);
        for pair in chain.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*function.cast::<UStruct>()).children = chain[0].cast();
        if ret.is_some() {
            (*function).num_parms = 1;
            (*function).parms_size = 8;
            (*function).return_value_offset = 0;
        } else {
            (*function).return_value_offset = u16::MAX;
        }
        (*function.cast::<UStruct>()).properties_size = 16;
        (*function.cast::<UStruct>()).properties_align = 8;
        (function, locals)
    }
}

/// Calls the declared `class.name` on `object` through `how` and reports its return and out slots.
///
/// The interpreted caller is a real bytecode script run through `execute_event`, so the native is
/// reached through the marshalling bridge (indexed natives by native opcode, named ones by
/// `EX_FinalFunction`). A void native with out slots is replayed once per slot, each replay
/// returning that slot's caller local, since an event's locals are not visible after it returns.
/// The compiled caller runs `execute_script_function` with a `NativeCaller` identity.
///
/// # Safety
/// `object` is a live canonical receiver of `class`.
pub unsafe fn invoke(
    access: CoreAccess<'_>,
    how: Caller,
    object: *mut UObject,
    class: &str,
    name: &str,
    args: &[A<'_>],
    ret: Ret,
) -> RuntimeResult<Outcome> {
    unsafe {
        let function = declared(access, class, name);
        let _decl = find_decl(class, name).unwrap();
        let mut outcome = Outcome::default();
        let out_slots = args
            .iter()
            .filter_map(|arg| if let A::Out(slot) = arg { Some(*slot) } else { None })
            .collect::<Vec<_>>();
        match how {
            Caller::Interpreted => {
                let call_class = (*object).class.cast::<UObject>();
                let runs: Vec<Option<usize>> = if out_slots.is_empty() {
                    vec![None]
                } else {
                    out_slots.iter().map(|slot| Some(*slot)).collect()
                };
                for run in runs {
                    let ret_kind = match (run, ret) {
                        (Some(_), _) => Some("Core.FloatProperty"),
                        (None, Ret::Void) => None,
                        (None, Ret::Object) => Some("Core.ObjectProperty"),
                        (None, Ret::Int) => Some("Core.IntProperty"),
                        (None, Ret::Bool) => Some("Core.BoolProperty"),
                    };
                    let (caller, locals) = probe(access, call_class, ret_kind, "Core.FloatProperty");
                    let mut arguments = Vec::new();
                    for arg in args {
                        arguments.extend(bytecode(arg, &locals));
                    }
                    // Trailing omissions may also be encoded by an early terminator; both are covered by Omit.
                    let mut call = if (*function).i_native != 0 {
                        let index = (*function).i_native;
                        let mut code = if index < 256 {
                            vec![index as u8]
                        } else {
                            vec![token::EXTENDED_NATIVE + (index >> 8) as u8, index as u8]
                        };
                        code.extend(&arguments);
                        code.push(token::END_FUNCTION_PARMS);
                        code
                    } else {
                        let mut code = vec![token::FINAL_FUNCTION];
                        code.extend((*function.cast::<UObject>()).index.to_le_bytes());
                        code.extend(&arguments);
                        code.push(token::END_FUNCTION_PARMS);
                        code
                    };
                    let body = match run {
                        Some(slot) => {
                            call.push(token::RETURN);
                            call.push(token::LOCAL_VARIABLE);
                            call.extend((*locals[slot].cast::<UObject>()).index.to_le_bytes());
                            call
                        }
                        None if ret == Ret::Void => {
                            call.extend([token::RETURN, token::NOTHING]);
                            call
                        }
                        None => {
                            let mut code = vec![token::RETURN];
                            code.extend(call);
                            code
                        }
                    };
                    let _script = Script::new(caller, body);
                    let (mut parameters, mut result) = ([0_u64; 2], [0_u64; 2]);
                    access.execute_event(
                        object,
                        caller,
                        parameters.as_mut_ptr().cast(),
                        result.as_mut_ptr().cast(),
                    )?;
                    match (run, ret) {
                        (Some(slot), _) => outcome.outs[slot] = f32::from_bits(result[0] as u32),
                        (None, Ret::Object) => outcome.object = result[0] as usize,
                        (None, Ret::Int) => outcome.int = result[0] as u32 as i32,
                        (None, Ret::Bool) => outcome.int = i32::from(result[0] as u32 & 1 != 0),
                        (None, Ret::Void) => {}
                    }
                }
            }
            Caller::Compiled => {
                let presence = args.iter().map(|arg| !matches!(arg, A::Omit)).collect::<Vec<_>>();
                let mut outs = [0_f32; 2];
                let destinations = args
                    .iter()
                    .enumerate()
                    .filter_map(|(argument, arg)| {
                        if let A::Out(slot) = arg {
                            Some(OutDestination {
                                argument,
                                storage: CallStorage { address: (&raw mut outs[*slot]).cast(), len: 4 },
                                bit_mask: 0,
                            })
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>();
                let (object_value, int_value) = compiled(
                    access,
                    object,
                    class,
                    name,
                    &presence,
                    &destinations,
                    |call| {
                        for (argument, arg) in args.iter().enumerate() {
                            let value = CallValue::Argument(argument);
                            match *arg {
                                A::Float(v) => call.set_float(value, 0, v).unwrap(),
                                A::Int(v) => call.set_int(value, 0, v).unwrap(),
                                A::Bool(v) => call.set_boolean(value, 0, v).unwrap(),
                                A::Byte(v) => call.set_byte(value, 0, v).unwrap(),
                                A::Str(text) => call.set_string(value, 0, &units(text)).unwrap(),
                                A::Object(v) => call.set_object(value, 0, v).unwrap(),
                                A::Color(bytes) => call
                                    .value_address(value, 0)
                                    .unwrap()
                                    .address
                                    .cast::<[u8; 4]>()
                                    .write_unaligned(bytes),
                                A::Vector(v) => call
                                    .set_vector(value, 0, hp2_abi::FVector { x: v.x, y: v.y, z: v.z })
                                    .unwrap(),
                                A::Omit => {}
                                A::Out(_) => call.set_float(value, 0, 0.0).unwrap(),
                            }
                        }
                    },
                    |call| match ret {
                        Ret::Void => (0, 0),
                        Ret::Object => (call.object(CallValue::Return, 0).unwrap() as usize, 0),
                        Ret::Int => (0, call.int(CallValue::Return, 0).unwrap()),
                        Ret::Bool => (0, i32::from(call.boolean(CallValue::Return, 0).unwrap())),
                    },
                )?;
                outcome.object = object_value;
                outcome.int = int_value;
                outcome.outs = outs;
            }
        }
        Ok(outcome)
    }
}

pub static DECLARATIONS: [Decl; 24] = [
    Decl {
        class: "Engine.Canvas",
        name: "StrLen",
        index: 464,
        flags: 0x401,
        parms_size: 24,
        num_parms: 3,
        return_offset: 65535,
        size: 24,
        props: &[
            Prop {
                name: "String",
                kind: "Core.StrProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4196480,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "XL",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YL",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawText",
        index: 465,
        flags: 0x401,
        parms_size: 28,
        num_parms: 4,
        return_offset: 65535,
        size: 28,
        props: &[
            Prop {
                name: "Text",
                kind: "Core.StrProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4196480,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "CR",
                kind: "Core.BoolProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "numChars",
                kind: "Core.IntProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "bCursor",
                kind: "Core.BoolProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawTile",
        index: 466,
        flags: 0x401,
        parms_size: 32,
        num_parms: 7,
        return_offset: 65535,
        size: 32,
        props: &[
            Prop {
                name: "Tex",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Texture"),
                inner: None,
            },
            Prop {
                name: "XL",
                kind: "Core.FloatProperty",
                offset: 8,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YL",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "U",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "V",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "UL",
                kind: "Core.FloatProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "VL",
                kind: "Core.FloatProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawActor",
        index: 467,
        flags: 0x401,
        parms_size: 16,
        num_parms: 3,
        return_offset: 65535,
        size: 16,
        props: &[
            Prop {
                name: "A",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Actor"),
                inner: None,
            },
            Prop {
                name: "WireFrame",
                kind: "Core.BoolProperty",
                offset: 8,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ClearZ",
                kind: "Core.BoolProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawTileClipped",
        index: 468,
        flags: 0x401,
        parms_size: 32,
        num_parms: 7,
        return_offset: 65535,
        size: 32,
        props: &[
            Prop {
                name: "Tex",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Texture"),
                inner: None,
            },
            Prop {
                name: "XL",
                kind: "Core.FloatProperty",
                offset: 8,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YL",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "U",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "V",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "UL",
                kind: "Core.FloatProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "VL",
                kind: "Core.FloatProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawTextClipped",
        index: 469,
        flags: 0x401,
        parms_size: 20,
        num_parms: 2,
        return_offset: 65535,
        size: 20,
        props: &[
            Prop {
                name: "Text",
                kind: "Core.StrProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4196480,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "bCheckHotKey",
                kind: "Core.BoolProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "TextSize",
        index: 470,
        flags: 0x401,
        parms_size: 24,
        num_parms: 3,
        return_offset: 65535,
        size: 24,
        props: &[
            Prop {
                name: "String",
                kind: "Core.StrProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4196480,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "XL",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YL",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawClippedActor",
        index: 471,
        flags: 0x401,
        parms_size: 32,
        num_parms: 7,
        return_offset: 65535,
        size: 32,
        props: &[
            Prop {
                name: "A",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Actor"),
                inner: None,
            },
            Prop {
                name: "WireFrame",
                kind: "Core.BoolProperty",
                offset: 8,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "X",
                kind: "Core.IntProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Y",
                kind: "Core.IntProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "XB",
                kind: "Core.IntProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YB",
                kind: "Core.IntProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ClearZ",
                kind: "Core.BoolProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Canvas",
        name: "DrawPortal",
        index: 480,
        flags: 0x401,
        parms_size: 56,
        num_parms: 9,
        return_offset: 65535,
        size: 56,
        props: &[
            Prop {
                name: "X",
                kind: "Core.IntProperty",
                offset: 0,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Y",
                kind: "Core.IntProperty",
                offset: 4,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Width",
                kind: "Core.IntProperty",
                offset: 8,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Height",
                kind: "Core.IntProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "CamActor",
                kind: "Core.ObjectProperty",
                offset: 16,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Actor"),
                inner: None,
            },
            Prop {
                name: "CamLocation",
                kind: "Core.StructProperty",
                offset: 24,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "CamRotation",
                kind: "Core.StructProperty",
                offset: 36,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Rotator"),
                inner: None,
            },
            Prop {
                name: "FOV",
                kind: "Core.IntProperty",
                offset: 48,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ClearZ",
                kind: "Core.BoolProperty",
                offset: 52,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.ScriptedTexture",
        name: "DrawText",
        index: 472,
        flags: 0x401,
        parms_size: 32,
        num_parms: 4,
        return_offset: 65535,
        size: 32,
        props: &[
            Prop {
                name: "X",
                kind: "Core.FloatProperty",
                offset: 0,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Y",
                kind: "Core.FloatProperty",
                offset: 4,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Text",
                kind: "Core.StrProperty",
                offset: 8,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Font",
                kind: "Core.ObjectProperty",
                offset: 24,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Font"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.ScriptedTexture",
        name: "DrawTile",
        index: 473,
        flags: 0x401,
        parms_size: 44,
        num_parms: 10,
        return_offset: 65535,
        size: 44,
        props: &[
            Prop {
                name: "X",
                kind: "Core.FloatProperty",
                offset: 0,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Y",
                kind: "Core.FloatProperty",
                offset: 4,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "XL",
                kind: "Core.FloatProperty",
                offset: 8,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YL",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "U",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "V",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "UL",
                kind: "Core.FloatProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "VL",
                kind: "Core.FloatProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Tex",
                kind: "Core.ObjectProperty",
                offset: 32,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Texture"),
                inner: None,
            },
            Prop {
                name: "bMasked",
                kind: "Core.BoolProperty",
                offset: 40,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.ScriptedTexture",
        name: "DrawColoredText",
        index: 474,
        flags: 0x401,
        parms_size: 36,
        num_parms: 5,
        return_offset: 65535,
        size: 36,
        props: &[
            Prop {
                name: "X",
                kind: "Core.FloatProperty",
                offset: 0,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Y",
                kind: "Core.FloatProperty",
                offset: 4,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Text",
                kind: "Core.StrProperty",
                offset: 8,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Font",
                kind: "Core.ObjectProperty",
                offset: 24,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Font"),
                inner: None,
            },
            Prop {
                name: "FontColor",
                kind: "Core.StructProperty",
                offset: 32,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Color"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.ScriptedTexture",
        name: "ReplaceTexture",
        index: 475,
        flags: 0x401,
        parms_size: 8,
        num_parms: 1,
        return_offset: 65535,
        size: 8,
        props: &[Prop {
            name: "Tex",
            kind: "Core.ObjectProperty",
            offset: 0,
            size: 8,
            dim: 1,
            flags: 128,
            mask: 0,
            ty: Some("Engine.Texture"),
            inner: None,
        }],
    },
    Decl {
        class: "Engine.ScriptedTexture",
        name: "TextSize",
        index: 476,
        flags: 0x401,
        parms_size: 32,
        num_parms: 4,
        return_offset: 65535,
        size: 32,
        props: &[
            Prop {
                name: "Text",
                kind: "Core.StrProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "XL",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "YL",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Font",
                kind: "Core.ObjectProperty",
                offset: 24,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Font"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Decal",
        name: "AttachDecal",
        index: 0,
        flags: 0x500,
        parms_size: 24,
        num_parms: 3,
        return_offset: 16,
        size: 24,
        props: &[
            Prop {
                name: "TraceDistance",
                kind: "Core.FloatProperty",
                offset: 0,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "DecalDir",
                kind: "Core.StructProperty",
                offset: 4,
                size: 12,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.ObjectProperty",
                offset: 16,
                size: 8,
                dim: 1,
                flags: 1408,
                mask: 0,
                ty: Some("Engine.Texture"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Decal",
        name: "DetachDecal",
        index: 0,
        flags: 0x500,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.Actor",
        name: "PlaySound",
        index: 264,
        flags: 0x401,
        parms_size: 36,
        num_parms: 8,
        return_offset: 65535,
        size: 36,
        props: &[
            Prop {
                name: "Sound",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Sound"),
                inner: None,
            },
            Prop {
                name: "Slot",
                kind: "Core.ByteProperty",
                offset: 8,
                size: 1,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Actor.ESoundSlot"),
                inner: None,
            },
            Prop {
                name: "Volume",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "bNoOverride",
                kind: "Core.BoolProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Radius",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Pitch",
                kind: "Core.FloatProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Disable3D",
                kind: "Core.BoolProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Loop",
                kind: "Core.BoolProperty",
                offset: 32,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "PlayOwnedSound",
        index: 0,
        flags: 0x501,
        parms_size: 36,
        num_parms: 8,
        return_offset: 65535,
        size: 36,
        props: &[
            Prop {
                name: "Sound",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Sound"),
                inner: None,
            },
            Prop {
                name: "Slot",
                kind: "Core.ByteProperty",
                offset: 8,
                size: 1,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Actor.ESoundSlot"),
                inner: None,
            },
            Prop {
                name: "Volume",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "bNoOverride",
                kind: "Core.BoolProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Radius",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Pitch",
                kind: "Core.FloatProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Disable3D",
                kind: "Core.BoolProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Loop",
                kind: "Core.BoolProperty",
                offset: 32,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "DemoPlaySound",
        index: 0,
        flags: 0xd40,
        parms_size: 36,
        num_parms: 8,
        return_offset: 65535,
        size: 36,
        props: &[
            Prop {
                name: "Sound",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Sound"),
                inner: None,
            },
            Prop {
                name: "Slot",
                kind: "Core.ByteProperty",
                offset: 8,
                size: 1,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Actor.ESoundSlot"),
                inner: None,
            },
            Prop {
                name: "Volume",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "bNoOverride",
                kind: "Core.BoolProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Radius",
                kind: "Core.FloatProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Pitch",
                kind: "Core.FloatProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Disable3D",
                kind: "Core.BoolProperty",
                offset: 28,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Loop",
                kind: "Core.BoolProperty",
                offset: 32,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "PlayMusic",
        index: 0,
        flags: 0x401,
        parms_size: 24,
        num_parms: 3,
        return_offset: 20,
        size: 24,
        props: &[
            Prop {
                name: "Song",
                kind: "Core.StrProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "FadeinTime",
                kind: "Core.FloatProperty",
                offset: 16,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.IntProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 1408,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "StopMusic",
        index: 0,
        flags: 0x401,
        parms_size: 8,
        num_parms: 2,
        return_offset: 65535,
        size: 8,
        props: &[
            Prop {
                name: "SongHandle",
                kind: "Core.IntProperty",
                offset: 0,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "FadeoutTime",
                kind: "Core.FloatProperty",
                offset: 4,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "StopAllMusic",
        index: 0,
        flags: 0x401,
        parms_size: 4,
        num_parms: 1,
        return_offset: 65535,
        size: 4,
        props: &[Prop {
            name: "FadeoutTime",
            kind: "Core.FloatProperty",
            offset: 0,
            size: 4,
            dim: 1,
            flags: 128,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Actor",
        name: "ModifySound",
        index: 567,
        flags: 0x401,
        parms_size: 24,
        num_parms: 5,
        return_offset: 20,
        size: 24,
        props: &[
            Prop {
                name: "parameter",
                kind: "Core.ByteProperty",
                offset: 0,
                size: 1,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Actor.ESoundParam"),
                inner: None,
            },
            Prop {
                name: "Value",
                kind: "Core.FloatProperty",
                offset: 4,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Sound",
                kind: "Core.ObjectProperty",
                offset: 8,
                size: 8,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Sound"),
                inner: None,
            },
            Prop {
                name: "Slot",
                kind: "Core.ByteProperty",
                offset: 16,
                size: 1,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Actor.ESoundSlot"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 20,
                size: 4,
                dim: 1,
                flags: 1408,
                mask: 1,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "StopSound",
        index: 568,
        flags: 0x401,
        parms_size: 16,
        num_parms: 3,
        return_offset: 65535,
        size: 16,
        props: &[
            Prop {
                name: "Sound",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Sound"),
                inner: None,
            },
            Prop {
                name: "Slot",
                kind: "Core.ByteProperty",
                offset: 8,
                size: 1,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: Some("Engine.Actor.ESoundSlot"),
                inner: None,
            },
            Prop {
                name: "FadeoutTime",
                kind: "Core.FloatProperty",
                offset: 12,
                size: 4,
                dim: 1,
                flags: 144,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
];
