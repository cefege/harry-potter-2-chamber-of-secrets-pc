//! Retail-shaped declarations of the Actor/Pawn/NavigationPoint natives that slice S4 moved onto
//! the frame-free ABI, plus helpers that call them through both callers.
//!
//! The data-none owner contracts have no Engine.u, so [`declare_all`] authors each declaration the
//! way the loader would produce it: a native `UFunction` linked under its declaring class whose
//! reflected parameter layout equals the retail layout recorded in [`DECLARATIONS`]. Binding goes
//! through the production postload path. The retail conformance test checks this same table against
//! the real Engine.u declarations, so the synthetic layout cannot drift from the shipped one.
#![allow(dead_code)]

use hp2_abi::engine::generated::{
    UBoolProperty, UByteProperty, UClassProperty, UField, UFunction, UObject, UObjectProperty, UProperty,
    UStruct, UStructProperty,
};
use hp2_core::core_access::{CoreAccess, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, NativeCall, NativeCaller, OutDestination};
use std::ptr;

pub const FUNC_PLAIN: u32 = 0x401;
pub const FUNC_LATENT: u32 = 0x409;
const RF_NEED_POST_LOAD: u32 = 0x0100_0000;
pub const PARM: u32 = 0x80;
pub const OPTIONAL: u32 = 0x90;
pub const OUT: u32 = 0x180;
pub const RETURN: u32 = 0x580;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Int,
    Float,
    Byte,
    Bool,
    Name,
    Object(&'static str),
    Class(&'static str),
    Vector,
    Rotator,
}

impl Kind {
    pub fn size(self) -> i32 {
        match self {
            Kind::Byte => 1,
            Kind::Int | Kind::Float | Kind::Bool | Kind::Name => 4,
            Kind::Object(_) | Kind::Class(_) => 8,
            Kind::Vector | Kind::Rotator => 12,
        }
    }
    pub fn class_name(self) -> &'static str {
        match self {
            Kind::Int => "Core.IntProperty",
            Kind::Float => "Core.FloatProperty",
            Kind::Byte => "Core.ByteProperty",
            Kind::Bool => "Core.BoolProperty",
            Kind::Name => "Core.NameProperty",
            Kind::Object(_) => "Core.ObjectProperty",
            Kind::Class(_) => "Core.ClassProperty",
            Kind::Vector | Kind::Rotator => "Core.StructProperty",
        }
    }
    /// The type identity the reflected descriptor reports, if the property has one.
    pub fn type_identity(self) -> Option<&'static str> {
        match self {
            Kind::Object(class) => Some(class),
            Kind::Class(meta) => Some(meta),
            Kind::Vector => Some("Core.Object.Vector"),
            Kind::Rotator => Some("Core.Object.Rotator"),
            Kind::Byte => Some("Engine.Actor.EAnimType"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub name: &'static str,
    pub kind: Kind,
    pub flags: u32,
    pub offset: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Decl {
    pub class: &'static str,
    pub name: &'static str,
    pub index: u16,
    pub flags: u32,
    pub params: &'static [Param],
}

impl Decl {
    pub fn parms_size(&self) -> i32 {
        self.params.iter().map(|p| p.offset + p.kind.size()).max().unwrap_or(0)
    }
    pub fn return_offset(&self) -> Option<u16> {
        self.params.iter().find(|p| p.flags == RETURN).map(|p| p.offset as u16)
    }
}

const fn p(name: &'static str, kind: Kind, flags: u32, offset: i32) -> Param {
    Param { name, kind, flags, offset }
}
const ACTOR: Kind = Kind::Object("Engine.Actor");
const NAV: Kind = Kind::Object("Engine.NavigationPoint");

pub static DECLARATIONS: [Decl; 29] = [
    Decl {
        class: "Engine.Actor",
        name: "Sleep",
        index: 256,
        flags: FUNC_LATENT,
        params: &[p("Seconds", Kind::Float, PARM, 0)],
    },
    Decl {
        class: "Engine.Actor",
        name: "FinishAnim",
        index: 261,
        flags: FUNC_LATENT,
        params: &[p("RootBone", Kind::Name, OPTIONAL, 0)],
    },
    Decl { class: "Engine.Actor", name: "FinishInterpolation", index: 301, flags: FUNC_LATENT, params: &[] },
    Decl {
        class: "Engine.Actor",
        name: "CreateAnimChannel",
        index: 265,
        flags: FUNC_PLAIN,
        params: &[
            p("NewClass", Kind::Class("Core.Object"), PARM, 0),
            p("Type", Kind::Byte, PARM, 8),
            p("RootBone", Kind::Name, PARM, 12),
            p("bTransient", Kind::Bool, OPTIONAL, 16),
            p("bNotReplaceable", Kind::Bool, OPTIONAL, 20),
            p("ReturnValue", ACTOR, RETURN, 24),
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "PlayAnim",
        index: 259,
        flags: FUNC_PLAIN,
        params: &[
            p("Sequence", Kind::Name, PARM, 0),
            p("Rate", Kind::Float, OPTIONAL, 4),
            p("TweenTime", Kind::Float, OPTIONAL, 8),
            p("Type", Kind::Byte, OPTIONAL, 12),
            p("RootBone", Kind::Name, OPTIONAL, 16),
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "LoopAnim",
        index: 260,
        flags: FUNC_PLAIN,
        params: &[
            p("Sequence", Kind::Name, PARM, 0),
            p("Rate", Kind::Float, OPTIONAL, 4),
            p("TweenTime", Kind::Float, OPTIONAL, 8),
            p("MinRate", Kind::Float, OPTIONAL, 12),
            p("Type", Kind::Byte, OPTIONAL, 16),
            p("RootBone", Kind::Name, OPTIONAL, 20),
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "TweenAnim",
        index: 294,
        flags: FUNC_PLAIN,
        params: &[p("Sequence", Kind::Name, PARM, 0), p("Time", Kind::Float, PARM, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "IsAnimating",
        index: 282,
        flags: FUNC_PLAIN,
        params: &[p("RootBone", Kind::Name, OPTIONAL, 0), p("ReturnValue", Kind::Bool, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "GetAnimGroup",
        index: 293,
        flags: FUNC_PLAIN,
        params: &[p("Sequence", Kind::Name, PARM, 0), p("ReturnValue", Kind::Name, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "HasAnim",
        index: 263,
        flags: FUNC_PLAIN,
        params: &[p("Sequence", Kind::Name, PARM, 0), p("ReturnValue", Kind::Bool, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "BoneNumber",
        index: 268,
        flags: FUNC_PLAIN,
        params: &[p("Bone", Kind::Name, PARM, 0), p("ReturnValue", Kind::Int, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "BoneName",
        index: 269,
        flags: FUNC_PLAIN,
        params: &[p("Bone", Kind::Int, PARM, 0), p("ReturnValue", Kind::Name, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "BonePos",
        index: 257,
        flags: FUNC_PLAIN,
        params: &[p("Bone", Kind::Name, PARM, 0), p("ReturnValue", Kind::Vector, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "BoneRot",
        index: 328,
        flags: FUNC_PLAIN,
        params: &[p("Bone", Kind::Name, PARM, 0), p("ReturnValue", Kind::Rotator, RETURN, 4)],
    },
    Decl {
        class: "Engine.Actor",
        name: "MakeNoise",
        index: 512,
        flags: FUNC_PLAIN,
        params: &[p("Loudness", Kind::Float, PARM, 0)],
    },
    Decl {
        class: "Engine.Actor",
        name: "PlayerCanSeeMe",
        index: 532,
        flags: FUNC_PLAIN,
        params: &[p("ReturnValue", Kind::Bool, RETURN, 0)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "MoveTo",
        index: 500,
        flags: FUNC_LATENT,
        params: &[p("NewDestination", Kind::Vector, PARM, 0), p("Speed", Kind::Float, OPTIONAL, 12)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "MoveToward",
        index: 502,
        flags: FUNC_LATENT,
        params: &[p("NewTarget", ACTOR, PARM, 0), p("Speed", Kind::Float, OPTIONAL, 8)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "StrafeTo",
        index: 504,
        flags: FUNC_LATENT,
        params: &[p("NewDestination", Kind::Vector, PARM, 0), p("NewFocus", Kind::Vector, PARM, 12)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "StrafeFacing",
        index: 506,
        flags: FUNC_LATENT,
        params: &[p("NewDestination", Kind::Vector, PARM, 0), p("NewTarget", ACTOR, PARM, 12)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "TurnTo",
        index: 508,
        flags: FUNC_LATENT,
        params: &[p("NewFocus", Kind::Vector, PARM, 0)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "TurnToward",
        index: 510,
        flags: FUNC_LATENT,
        params: &[p("NewTarget", ACTOR, PARM, 0)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "actorReachable",
        index: 520,
        flags: FUNC_PLAIN,
        params: &[p("anActor", ACTOR, PARM, 0), p("ReturnValue", Kind::Bool, RETURN, 8)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "FindPathTo",
        index: 518,
        flags: FUNC_PLAIN,
        params: &[
            p("aPoint", Kind::Vector, PARM, 0),
            p("bSinglePath", Kind::Bool, OPTIONAL, 12),
            p("bClearPaths", Kind::Bool, OPTIONAL, 16),
            p("ReturnValue", ACTOR, RETURN, 20),
        ],
    },
    Decl {
        class: "Engine.Pawn",
        name: "FindPathToward",
        index: 517,
        flags: FUNC_PLAIN,
        params: &[
            p("anActor", ACTOR, PARM, 0),
            p("bSinglePath", Kind::Bool, OPTIONAL, 8),
            p("bClearPaths", Kind::Bool, OPTIONAL, 12),
            p("ReturnValue", ACTOR, RETURN, 16),
        ],
    },
    Decl {
        class: "Engine.Pawn",
        name: "FindRandomDest",
        index: 525,
        flags: FUNC_PLAIN,
        params: &[p("bClearPaths", Kind::Bool, OPTIONAL, 0), p("ReturnValue", NAV, RETURN, 4)],
    },
    Decl {
        class: "Engine.Pawn",
        name: "FindPath",
        index: 553,
        flags: FUNC_PLAIN,
        params: &[
            p("StartPoint", ACTOR, PARM, 0),
            p("DestClass", Kind::Name, PARM, 8),
            p("ReturnValue", NAV, RETURN, 12),
        ],
    },
    Decl { class: "Engine.Pawn", name: "ClearPaths", index: 522, flags: FUNC_PLAIN, params: &[] },
    Decl {
        class: "Engine.NavigationPoint",
        name: "describeSpec",
        index: 519,
        flags: FUNC_PLAIN,
        params: &[
            p("iSpec", Kind::Int, PARM, 0),
            p("Start", ACTOR, OUT, 4),
            p("End", ACTOR, OUT, 12),
            p("ReachFlags", Kind::Int, OUT, 20),
            p("Distance", Kind::Int, OUT, 24),
        ],
    },
];

/// `Actor.Spawn` (frame-free, owned by the Engine natives slice): declared only for the spawn-tag contract.
pub static SPAWN: Decl = Decl {
    class: "Engine.Actor",
    name: "Spawn",
    index: 278,
    flags: FUNC_PLAIN,
    params: &[
        p("SpawnClass", Kind::Class("Engine.Actor"), PARM, 0),
        p("SpawnOwner", ACTOR, OPTIONAL, 8),
        p("SpawnTag", Kind::Name, OPTIONAL, 16),
        p("SpawnLocation", Kind::Vector, OPTIONAL, 20),
        p("SpawnRotation", Kind::Rotator, OPTIONAL, 32),
        p("ReturnValue", ACTOR, RETURN, 44),
    ],
};

pub fn decl(index: u16) -> &'static Decl {
    DECLARATIONS
        .iter()
        .find(|decl| decl.index == index)
        .unwrap_or_else(|| panic!("no S4 declaration for native {index}"))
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
        let struct_size = 12;
        (*created.cast::<UStruct>()).properties_size = struct_size;
        (*created.cast::<UStruct>()).properties_align = 4;
        created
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
        let mut previous: *mut UProperty = ptr::null_mut();
        for param in decl.params {
            let property = access
                .construct_object(
                    access.native_class(param.kind.class_name()).unwrap(),
                    function.cast(),
                    access.intern_str(param.name, FindName::Add).unwrap(),
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).array_dim = 1;
            (*property).element_size = param.kind.size();
            (*property).offset = param.offset;
            (*property).property_flags = param.flags;
            match param.kind {
                Kind::Bool => (*property.cast::<UBoolProperty>()).bit_mask = 1,
                Kind::Object(class) => {
                    (*property.cast::<UObjectProperty>()).property_class =
                        access.native_class(class).unwrap().cast()
                }
                Kind::Class(meta) => {
                    (*property.cast::<UClassProperty>()).meta_class =
                        access.native_class(meta).unwrap().cast()
                }
                Kind::Vector => {
                    (*property.cast::<UStructProperty>()).r#struct = script_struct(access, "Vector").cast()
                }
                Kind::Rotator => {
                    (*property.cast::<UStructProperty>()).r#struct = script_struct(access, "Rotator").cast()
                }
                Kind::Byte => {
                    let _ = property.cast::<UByteProperty>();
                }
                _ => {}
            }
            if previous.is_null() {
                (*function.cast::<UStruct>()).children = property.cast();
            } else {
                (*previous.cast::<UField>()).next = property.cast();
            }
            previous = property;
        }
        let parms = decl.parms_size();
        (*function).function_flags = decl.flags;
        (*function).i_native = decl.index;
        (*function).num_parms = decl.params.len().try_into().unwrap();
        (*function).parms_size = parms.try_into().unwrap();
        (*function).return_value_offset = decl.return_offset().unwrap_or(u16::MAX);
        (*function.cast::<UStruct>()).properties_size = parms;
        (*function.cast::<UStruct>()).properties_align = 4;
        // Link under the declaring class, ahead of its existing fields, as the declaration search walks them.
        (*function.cast::<UField>()).next = (*class.cast::<UStruct>()).children;
        (*class.cast::<UStruct>()).children = function.cast();
        // The production postload binds the function from its native index and declaring class.
        (*function.cast::<UObject>()).object_flags |= RF_NEED_POST_LOAD;
        access.conditional_post_load(function.cast()).unwrap();
        function
    }
}

/// Declares all of [`DECLARATIONS`] once for this owner.
///
/// # Safety
/// As [`declare`].
pub unsafe fn declare_all(access: CoreAccess<'_>) -> Vec<*mut UFunction> {
    DECLARATIONS.iter().map(|decl| unsafe { declare(access, decl) }).collect()
}

/// Looks up a previously declared function by native index.
///
/// # Safety
/// `access` is the owner that ran [`declare_all`].
pub unsafe fn declared(access: CoreAccess<'_>, index: u16) -> *mut UFunction {
    unsafe {
        let decl = decl(index);
        let mut field =
            (*access.native_class(decl.class).unwrap().cast::<UStruct>()).children.cast::<UField>();
        while !field.is_null() {
            if (*field.cast::<UObject>()).class == access.native_class("Core.Function").unwrap().cast()
                && (*field.cast::<UFunction>()).i_native == index
            {
                return field.cast();
            }
            field = (*field).next.cast();
        }
        panic!("native {index} was not declared");
    }
}

/// One compiled-caller invocation: `fill` writes the arguments through typed setters, then the
/// declared function runs through `execute_script_function`; `read` observes the call afterward.
///
/// `presence` is per declared argument (the return value is not an argument).
///
/// # Safety
/// `object` is a live canonical receiver of the declaring class.
pub unsafe fn compiled<T>(
    access: CoreAccess<'_>,
    object: *mut UObject,
    index: u16,
    presence: &[bool],
    destinations: &[OutDestination],
    fill: impl FnOnce(&mut NativeCall<'_>),
    read: impl FnOnce(&NativeCall<'_>) -> T,
) -> RuntimeResult<T> {
    unsafe {
        let function = declared(access, index);
        let signature = access.reflected_script_signature(function)?;
        let mut storage = [0_u128; 4];
        assert!(size_of_val(&storage) >= decl(index).parms_size() as usize);
        let mut call = NativeCall::new(
            signature,
            CallStorage { address: storage.as_mut_ptr().cast(), len: size_of_val(&storage) },
            None,
            presence,
            destinations,
        )?;
        call.set_caller(NativeCaller { object, node: function.cast(), offset: 0 });
        fill(&mut call);
        access.execute_script_function(object, function, &mut call)?;
        Ok(read(&call))
    }
}
