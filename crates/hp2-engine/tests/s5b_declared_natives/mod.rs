//! Retail-shaped declarations of the Console/PlayerPawn/File/StatLog natives that slice S5b moved
//! onto the frame-free ABI, plus helpers that call them through both callers.
//!
//! The data-none owner contracts have no Engine.u, so [`declared`] authors each declaration the
//! way the loader would produce it: a native `UFunction` linked under its declaring class whose
//! reflected parameter layout equals the retail layout recorded in [`DECLARATIONS`]. The table
//! was generated from the frozen retail declaration dump
//! `out/task-script-rust/20261114T225236Z/shipping-empty-local-runtime-01/metadata-layout/layouts.json`
//! (one entry per native S5b registers, plus TraceTexture 285 (S3's native, called by the console
//! contract) copied from S3's table; flags, offsets, sizes and type identities verbatim).
//! Binding goes through the production postload path.
#![allow(dead_code)]

use hp2_abi::engine::generated::{
    UArrayProperty, UBoolProperty, UClassProperty, UField, UFunction, UObject, UObjectProperty, UProperty,
    UStruct, UStructProperty,
};
use hp2_core::core_access::{CoreAccess, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, NativeCall, NativeCaller, OutDestination};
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
        (*created.cast::<UStruct>()).properties_size = 12;
        (*created.cast::<UStruct>()).properties_align = 4;
        // Vector's three float members, so array/struct copies of the declared parameter move real components.
        let mut previous = ptr::null_mut::<UProperty>();
        for (component, offset) in [("X", 0), ("Y", 4), ("Z", 8)] {
            let property = make_property(
                access,
                created,
                &Prop {
                    name: component,
                    kind: "Core.FloatProperty",
                    offset,
                    size: 4,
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
            "Core.ClassProperty" => {
                (*property.cast::<UClassProperty>()).meta_class = class(prop.ty.unwrap()).cast()
            }
            "Core.StructProperty" => {
                (*property.cast::<UStructProperty>()).r#struct =
                    script_struct(access, prop.ty.unwrap().rsplit('.').next().unwrap()).cast()
            }
            "Core.ArrayProperty" => {
                (*property.cast::<UArrayProperty>()).inner = make_property(
                    access,
                    property.cast(),
                    prop.inner.expect("array declaration has an inner property"),
                )
                .cast()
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
        let decl = find_decl(class, name).unwrap_or_else(|| panic!("no S5b declaration for {class}.{name}"));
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

pub static DECLARATIONS: [Decl; 47] = [
    Decl {
        class: "Engine.Actor",
        name: "AutonomousPhysics",
        index: 3971,
        flags: 0x401,
        parms_size: 4,
        num_parms: 1,
        return_offset: 65535,
        size: 4,
        props: &[Prop {
            name: "DeltaSeconds",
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
        name: "ConsoleCommand",
        index: 0,
        flags: 0x400,
        parms_size: 32,
        num_parms: 2,
        return_offset: 16,
        size: 32,
        props: &[
            Prop {
                name: "Command",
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
                name: "ReturnValue",
                kind: "Core.StrProperty",
                offset: 16,
                size: 16,
                dim: 1,
                flags: 4195712,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "CreateTextureFromBMP",
        index: 321,
        flags: 0x401,
        parms_size: 40,
        num_parms: 3,
        return_offset: 32,
        size: 40,
        props: &[
            Prop {
                name: "Name",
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
                name: "FileName",
                kind: "Core.StrProperty",
                offset: 16,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.ObjectProperty",
                offset: 32,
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
        class: "Engine.Actor",
        name: "CreateTextureFromScreenShot",
        index: 322,
        flags: 0x401,
        parms_size: 16,
        num_parms: 2,
        return_offset: 8,
        size: 16,
        props: &[
            Prop {
                name: "vport",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Viewport"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.ObjectProperty",
                offset: 8,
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
        class: "Engine.Actor",
        name: "Error",
        index: 233,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "S",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4196480,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Actor",
        name: "GetCurrentKeyState",
        index: 330,
        flags: 0x401,
        parms_size: 8,
        num_parms: 2,
        return_offset: 4,
        size: 8,
        props: &[
            Prop {
                name: "Key",
                kind: "Core.ByteProperty",
                offset: 0,
                size: 1,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Actor.EInputKey"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 4,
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
        name: "IsOSVer2kOrXP",
        index: 327,
        flags: 0x401,
        parms_size: 4,
        num_parms: 1,
        return_offset: 0,
        size: 4,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.BoolProperty",
            offset: 0,
            size: 4,
            dim: 1,
            flags: 1408,
            mask: 1,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Actor",
        name: "IsSoftwareRendering",
        index: 329,
        flags: 0x401,
        parms_size: 4,
        num_parms: 1,
        return_offset: 0,
        size: 4,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.BoolProperty",
            offset: 0,
            size: 4,
            dim: 1,
            flags: 1408,
            mask: 1,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Actor",
        name: "LoadGameSaveInfo",
        index: 326,
        flags: 0x401,
        parms_size: 28,
        num_parms: 3,
        return_offset: 24,
        size: 28,
        props: &[
            Prop {
                name: "Dir",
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
                name: "Object",
                kind: "Core.ObjectProperty",
                offset: 16,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 24,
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
        name: "LoadObjectAsFile",
        index: 324,
        flags: 0x401,
        parms_size: 28,
        num_parms: 3,
        return_offset: 24,
        size: 28,
        props: &[
            Prop {
                name: "Dir",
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
                name: "Object",
                kind: "Core.ObjectProperty",
                offset: 16,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 24,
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
        name: "MoveCacheEntry",
        index: 0,
        flags: 0x401,
        parms_size: 36,
        num_parms: 3,
        return_offset: 32,
        size: 36,
        props: &[
            Prop {
                name: "Guid",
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
                name: "NewFilename",
                kind: "Core.StrProperty",
                offset: 16,
                size: 16,
                dim: 1,
                flags: 4194448,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 32,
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
        name: "SaveGameSaveInfo",
        index: 325,
        flags: 0x401,
        parms_size: 28,
        num_parms: 3,
        return_offset: 24,
        size: 28,
        props: &[
            Prop {
                name: "Dir",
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
                name: "Object",
                kind: "Core.ObjectProperty",
                offset: 16,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 24,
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
        name: "SaveObjectAsFile",
        index: 323,
        flags: 0x401,
        parms_size: 28,
        num_parms: 3,
        return_offset: 24,
        size: 28,
        props: &[
            Prop {
                name: "Dir",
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
                name: "Object",
                kind: "Core.ObjectProperty",
                offset: 16,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 24,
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
        class: "Engine.Console",
        name: "ConsoleCommand",
        index: 0,
        flags: 0x400,
        parms_size: 20,
        num_parms: 2,
        return_offset: 16,
        size: 20,
        props: &[
            Prop {
                name: "S",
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
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 16,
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
        class: "Engine.Console",
        name: "CreateNativeFont",
        index: 0,
        flags: 0x400,
        parms_size: 28,
        num_parms: 3,
        return_offset: 20,
        size: 28,
        props: &[
            Prop {
                name: "FontName",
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
                name: "Height",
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
                name: "ReturnValue",
                kind: "Core.ObjectProperty",
                offset: 20,
                size: 8,
                dim: 1,
                flags: 1408,
                mask: 0,
                ty: Some("Engine.Font"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Console",
        name: "SaveTimeDemo",
        index: 0,
        flags: 0x400,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "S",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4194432,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.GameInfo",
        name: "GetNetworkNumber",
        index: 0,
        flags: 0x400,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Gesture",
        name: "CompareGesture",
        index: 426,
        flags: 0x401,
        parms_size: 24,
        num_parms: 3,
        return_offset: 20,
        size: 24,
        props: &[
            Prop {
                name: "InMousePoints",
                kind: "Core.ArrayProperty",
                offset: 0,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: Some(&Prop {
                    name: "InMousePoints",
                    kind: "Core.StructProperty",
                    offset: 0,
                    size: 12,
                    dim: 1,
                    flags: 0,
                    mask: 0,
                    ty: Some("Core.Object.Vector"),
                    inner: None,
                }),
            },
            Prop {
                name: "fAccuracy",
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
                kind: "Core.FloatProperty",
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
        class: "Engine.Gesture",
        name: "CompareGesturePoint",
        index: 427,
        flags: 0x401,
        parms_size: 20,
        num_parms: 3,
        return_offset: 16,
        size: 20,
        props: &[
            Prop {
                name: "InMousePoint",
                kind: "Core.StructProperty",
                offset: 0,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "fAccuracy",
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
                name: "ReturnValue",
                kind: "Core.FloatProperty",
                offset: 16,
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
        class: "Engine.LevelInfo",
        name: "GetAddressURL",
        index: 0,
        flags: 0x500,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.LevelInfo",
        name: "GetLocalURL",
        index: 0,
        flags: 0x500,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Pawn",
        name: "CheckValidSkinPackage",
        index: 0,
        flags: 0x2401,
        parms_size: 36,
        num_parms: 3,
        return_offset: 32,
        size: 36,
        props: &[
            Prop {
                name: "SkinPack",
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
                name: "MeshName",
                kind: "Core.StrProperty",
                offset: 16,
                size: 16,
                dim: 1,
                flags: 4194432,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.BoolProperty",
                offset: 32,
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
        class: "Engine.Pawn",
        name: "ClientHearSound",
        index: 0,
        flags: 0xd40,
        parms_size: 52,
        num_parms: 7,
        return_offset: 65535,
        size: 52,
        props: &[
            Prop {
                name: "Actor",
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
                name: "Id",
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
                name: "S",
                kind: "Core.ObjectProperty",
                offset: 12,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Sound"),
                inner: None,
            },
            Prop {
                name: "SoundLocation",
                kind: "Core.StructProperty",
                offset: 20,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "Parameters",
                kind: "Core.StructProperty",
                offset: 32,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "Disable3D",
                kind: "Core.BoolProperty",
                offset: 44,
                size: 4,
                dim: 1,
                flags: 128,
                mask: 1,
                ty: None,
                inner: None,
            },
            Prop {
                name: "Loop",
                kind: "Core.BoolProperty",
                offset: 48,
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
        class: "Engine.PlayerPawn",
        name: "ClientTravel",
        index: 0,
        flags: 0xcc0,
        parms_size: 24,
        num_parms: 3,
        return_offset: 65535,
        size: 24,
        props: &[
            Prop {
                name: "URL",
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
                name: "TravelType",
                kind: "Core.ByteProperty",
                offset: 16,
                size: 1,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.Actor.ETravelType"),
                inner: None,
            },
            Prop {
                name: "bItems",
                kind: "Core.BoolProperty",
                offset: 20,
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
        class: "Engine.PlayerPawn",
        name: "ConsoleCommand",
        index: 0,
        flags: 0x400,
        parms_size: 32,
        num_parms: 2,
        return_offset: 16,
        size: 32,
        props: &[
            Prop {
                name: "Command",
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
                name: "ReturnValue",
                kind: "Core.StrProperty",
                offset: 16,
                size: 16,
                dim: 1,
                flags: 4195712,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.PlayerPawn",
        name: "CopyToClipboard",
        index: 0,
        flags: 0x400,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "Text",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4194432,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.PlayerPawn",
        name: "GetPlayerNetworkAddress",
        index: 0,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.PlayerPawn",
        name: "PasteFromClipboard",
        index: 0,
        flags: 0x400,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.PlayerPawn",
        name: "ScreenToWorld",
        index: 542,
        flags: 0x401,
        parms_size: 24,
        num_parms: 2,
        return_offset: 12,
        size: 24,
        props: &[
            Prop {
                name: "S",
                kind: "Core.StructProperty",
                offset: 0,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.StructProperty",
                offset: 12,
                size: 12,
                dim: 1,
                flags: 1408,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.StatLog",
        name: "BatchLocal",
        index: 0,
        flags: 0x2401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLog",
        name: "BrowseRelativeLocalURL",
        index: 0,
        flags: 0x2400,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "URL",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4194432,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLog",
        name: "ExecuteLocalLogBatcher",
        index: 0,
        flags: 0x401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLog",
        name: "ExecuteSilentLogBatcher",
        index: 0,
        flags: 0x401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLog",
        name: "ExecuteWorldLogBatcher",
        index: 0,
        flags: 0x401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLog",
        name: "GetGMTRef",
        index: 0,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLog",
        name: "GetMapFileName",
        index: 0,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 0,
        size: 16,
        props: &[Prop {
            name: "ReturnValue",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4195712,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLog",
        name: "GetPlayerChecksum",
        index: 0,
        flags: 0x2400,
        parms_size: 24,
        num_parms: 2,
        return_offset: 65535,
        size: 24,
        props: &[
            Prop {
                name: "p",
                kind: "Core.ObjectProperty",
                offset: 0,
                size: 8,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Engine.PlayerPawn"),
                inner: None,
            },
            Prop {
                name: "Checksum",
                kind: "Core.StrProperty",
                offset: 8,
                size: 16,
                dim: 1,
                flags: 4194688,
                mask: 0,
                ty: None,
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.StatLog",
        name: "InitialCheck",
        index: 0,
        flags: 0x401,
        parms_size: 8,
        num_parms: 1,
        return_offset: 65535,
        size: 8,
        props: &[Prop {
            name: "Game",
            kind: "Core.ObjectProperty",
            offset: 0,
            size: 8,
            dim: 1,
            flags: 128,
            mask: 0,
            ty: Some("Engine.GameInfo"),
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLog",
        name: "LogMutator",
        index: 0,
        flags: 0x401,
        parms_size: 8,
        num_parms: 1,
        return_offset: 65535,
        size: 8,
        props: &[Prop {
            name: "M",
            kind: "Core.ObjectProperty",
            offset: 0,
            size: 8,
            dim: 1,
            flags: 128,
            mask: 0,
            ty: Some("Engine.Mutator"),
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLogFile",
        name: "CloseLog",
        index: 0,
        flags: 0x401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLogFile",
        name: "FileFlush",
        index: 0,
        flags: 0x401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLogFile",
        name: "FileLog",
        index: 0,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "EventString",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4194432,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLogFile",
        name: "GetChecksum",
        index: 0,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "Checksum",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4194688,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.StatLogFile",
        name: "OpenLog",
        index: 0,
        flags: 0x401,
        parms_size: 0,
        num_parms: 0,
        return_offset: 65535,
        size: 0,
        props: &[],
    },
    Decl {
        class: "Engine.StatLogFile",
        name: "Watermark",
        index: 0,
        flags: 0x401,
        parms_size: 16,
        num_parms: 1,
        return_offset: 65535,
        size: 16,
        props: &[Prop {
            name: "EventString",
            kind: "Core.StrProperty",
            offset: 0,
            size: 16,
            dim: 1,
            flags: 4194432,
            mask: 0,
            ty: None,
            inner: None,
        }],
    },
    Decl {
        class: "Engine.Wind",
        name: "GetWind",
        index: 425,
        flags: 0x401,
        parms_size: 24,
        num_parms: 2,
        return_offset: 12,
        size: 24,
        props: &[
            Prop {
                name: "Loc",
                kind: "Core.StructProperty",
                offset: 0,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "ReturnValue",
                kind: "Core.StructProperty",
                offset: 12,
                size: 12,
                dim: 1,
                flags: 1408,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
        ],
    },
    Decl {
        class: "Engine.Actor",
        name: "TraceTexture",
        index: 285,
        flags: 1025,
        parms_size: 40,
        num_parms: 5,
        return_offset: 32,
        size: 40,
        props: &[
            Prop {
                name: "TraceEnd",
                kind: "Core.StructProperty",
                offset: 0,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "TraceStart",
                kind: "Core.StructProperty",
                offset: 12,
                size: 12,
                dim: 1,
                flags: 128,
                mask: 0,
                ty: Some("Core.Object.Vector"),
                inner: None,
            },
            Prop {
                name: "Flags",
                kind: "Core.IntProperty",
                offset: 24,
                size: 4,
                dim: 1,
                flags: 384,
                mask: 0,
                ty: None,
                inner: None,
            },
            Prop {
                name: "bTraceDecals",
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
                name: "ReturnValue",
                kind: "Core.ObjectProperty",
                offset: 32,
                size: 8,
                dim: 1,
                flags: 1408,
                mask: 0,
                ty: Some("Engine.Texture"),
                inner: None,
            },
        ],
    },
];
