//! Retail-shaped declarations of the Actor/Pawn/ParticleFX/PlayerPawn/WarpZone/iterator natives that
//! slice S3 moved onto the frame-free ABI, plus helpers that call them through both callers.
//!
//! The data-none owner contracts have no Engine.u, so [`declared`] authors each declaration the way
//! the loader would produce it: a native `UFunction` linked under its declaring class whose reflected
//! parameter layout equals the retail layout recorded in [`DECLARATIONS`]. The table was generated from
//! the frozen retail declaration dump
//! `out/task-script-rust/20261114T225236Z/shipping-empty-local-runtime-01/metadata-layout/layouts.json`
//! (one entry per native S3 registers, plus the unregistered `ParticleFX.GetParticleParams`; flags,
//! offsets, sizes and type identities verbatim). Binding goes through the production postload path.
//! The retail conformance test checks this table against the real Engine.u declarations.
#![allow(dead_code)]

use hp2_abi::engine::generated::{
    FFrame, UBoolProperty, UClassProperty, UField, UFunction, UObject, UObjectProperty, UProperty, UStruct,
    UStructProperty,
};
use hp2_core::array_storage::{self, Hp2ArraySlots};
use hp2_core::core_access::{CoreAccess, RuntimeResult};
use hp2_core::name_owner::FindName;
use hp2_core::script_call::{CallStorage, NativeCall, NativeCaller, OutDestination};
use std::ptr;

const CPF_CTOR_LINK: u32 = 0x40_0000;

#[derive(Clone, Copy, Debug)]
pub struct Prop {
    pub name: &'static str, pub kind: &'static str, pub offset: i32, pub size: i32, pub dim: i32,
    pub flags: u32, pub mask: u32, pub ty: Option<&'static str>,
}

#[derive(Clone, Copy, Debug)]
pub struct Decl {
    pub class: &'static str, pub name: &'static str, pub index: u16, pub flags: u32, pub parms_size: i32,
    pub num_parms: i32, pub return_offset: u16, pub size: i32, pub props: &'static [Prop],
}

/// Struct types the declarations reference, with the recorded retail `properties_size`.
pub static STRUCTS: &[(&str, i32)] = &[
    ("Core.Object.BoundingBox", 28),
    ("Core.Object.Color", 4),
    ("Core.Object.Rotator", 12),
    ("Core.Object.Vector", 12),
    ("Engine.ParticleFX.ParticleParams", 52)
];

pub fn find_decl(class: &str, name: &str) -> Option<&'static Decl> {
    DECLARATIONS.iter().find(|decl| decl.class == class && decl.name == name)
}

/// A plain-data struct of the recorded size, built from 4-byte integer members so canonical struct copies
/// move every byte. It is authored under the outer its retail identity names.
unsafe fn script_struct(access: CoreAccess<'_>, identity: &str) -> *mut UObject {
    unsafe {
        let size = STRUCTS.iter().find(|(name, _)| *name == identity).unwrap_or_else(|| panic!("unknown struct {identity}")).1;
        let (outer_path, name) = identity.rsplit_once('.').unwrap();
        let outer = access.native_class(outer_path).unwrap();
        let name_index = access.intern_str(name, FindName::Add).unwrap();
        let existing = access.find_field(outer.cast(), name_index, access.native_class("Core.Struct").unwrap());
        if !existing.is_null() { return existing.cast(); }
        let created = access.construct_object(access.native_class("Core.Struct").unwrap(), outer.cast(), name_index, 0, ptr::null_mut()).unwrap();
        (*created.cast::<UStruct>()).properties_size = size;
        (*created.cast::<UStruct>()).properties_align = 4;
        let mut previous = ptr::null_mut::<UProperty>();
        for member in 0..size / 4 {
            let property = make_property(access, created, &Prop { name: ["M0", "M1", "M2", "M3", "M4", "M5", "M6", "M7", "M8", "M9", "M10", "M11", "M12"][member as usize],
                kind: "Core.IntProperty", offset: member * 4, size: 4, dim: 1, flags: 0, mask: 0, ty: None });
            if previous.is_null() { (*created.cast::<UStruct>()).children = property.cast(); }
            else { (*previous.cast::<UField>()).next = property.cast(); }
            previous = property;
        }
        created
    }
}

unsafe fn make_property(access: CoreAccess<'_>, outer: *mut UObject, prop: &Prop) -> *mut UProperty {
    unsafe {
        let property = access.construct_object(access.native_class(prop.kind).unwrap(), outer,
            access.intern_str(prop.name, FindName::Add).unwrap(), 0x4000, ptr::null_mut()).unwrap().cast::<UProperty>();
        (*property).array_dim = prop.dim; (*property).element_size = prop.size; (*property).offset = prop.offset;
        (*property).property_flags = prop.flags;
        let class = |identity: &str| access.native_class(identity).unwrap_or_else(|error| panic!("{identity}: {error:?}"));
        match prop.kind {
            "Core.BoolProperty" => (*property.cast::<UBoolProperty>()).bit_mask = prop.mask,
            "Core.ObjectProperty" => (*property.cast::<UObjectProperty>()).property_class = class(prop.ty.unwrap()).cast(),
            "Core.ClassProperty" => (*property.cast::<UClassProperty>()).meta_class = class(prop.ty.unwrap()).cast(),
            "Core.StructProperty" => (*property.cast::<UStructProperty>()).r#struct = script_struct(access, prop.ty.unwrap()).cast(),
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
        let function = access.construct_object(access.native_class("Core.Function").unwrap(), class.cast(),
            access.intern_str(decl.name, FindName::Add).unwrap(), 0x4000, ptr::null_mut()).unwrap().cast::<UFunction>();
        let (mut previous, mut ctor_previous) = (ptr::null_mut::<UProperty>(), ptr::null_mut::<UProperty>());
        for prop in decl.props {
            let property = make_property(access, function.cast(), prop);
            if previous.is_null() { (*function.cast::<UStruct>()).children = property.cast(); }
            else { (*previous.cast::<UField>()).next = property.cast(); }
            previous = property;
            if prop.flags & CPF_CTOR_LINK != 0 {
                if ctor_previous.is_null() { (*function.cast::<UStruct>()).constructor_link = property.cast(); }
                else { (*ctor_previous).constructor_link_next = property.cast(); }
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
        let decl = find_decl(class, name).unwrap_or_else(|| panic!("no S3 declaration for {class}.{name}"));
        let function_class = access.native_class("Core.Function").unwrap();
        let name_index = access.intern_str(name, FindName::Add).unwrap();
        let mut field = (*access.native_class(class).unwrap().cast::<UStruct>()).children.cast::<UField>();
        while !field.is_null() {
            if (*field.cast::<UObject>()).class == function_class.cast()
                && (*field.cast::<UFunction>()).i_native == decl.index
                && i32::from_ne_bytes((*field.cast::<UObject>()).name) == name_index
            { return field.cast(); }
            field = (*field).next.cast();
        }
        declare(access, decl)
    }
}

/// One compiled-caller invocation of the declared `class.name`: `fill` writes the arguments through typed
/// setters, then the function runs through `execute_script_function`; `read` observes the call before every
/// string slot is destroyed. `presence` is per declared argument (the return value is not an argument).
///
/// # Safety
/// `object` is a live canonical receiver of the declaring class.
pub unsafe fn compiled<T>(
    access: CoreAccess<'_>, object: *mut UObject, class: &str, name: &str, presence: &[bool], destinations: &[OutDestination],
    fill: impl FnOnce(&mut NativeCall<'_>), read: impl FnOnce(&NativeCall<'_>) -> T,
) -> RuntimeResult<T> {
    unsafe {
        let function = declared(access, class, name);
        let decl = find_decl(class, name).unwrap();
        let signature = access.reflected_script_signature(function)?;
        let mut storage = [0_u128; 8];
        assert!(size_of_val(&storage) >= decl.size as usize);
        let base = storage.as_mut_ptr().cast::<u8>();
        let outcome = {
            let mut call = NativeCall::new(signature, CallStorage { address: base, len: size_of_val(&storage) },
                None, presence, destinations)?;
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

/// The bytecode opcode bytes of native call `index` (one byte below 256, two extended bytes above).
pub fn native_opcode(index: u16) -> Vec<u8> {
    use hp2_core::expression_archive::token;
    assert!((u16::from(token::FIRST_NATIVE)..4096).contains(&index));
    if index < 256 { vec![index as u8] } else { vec![token::EXTENDED_NATIVE + (index >> 8) as u8, index as u8] }
}

/// A synthetic caller `Function` under the receiver's class, the node the interpreted bridge calls from.
///
/// # Safety
/// `receiver` is a live canonical object.
pub unsafe fn new_caller(access: CoreAccess<'_>, receiver: *mut UObject) -> *mut UFunction {
    unsafe {
        access.construct_object(access.native_class("Core.Function").unwrap(), (*receiver).class.cast(), 0, 0, ptr::null_mut())
            .unwrap().cast::<UFunction>()
    }
}

/// One interpreted-bridge call of the declared `class.name`: `caller`'s script holds
/// `native opcode + arguments + EndFunctionParms`, and the Core VM executes that single call expression with
/// `locals` as the caller's local frame and `result` as the expression result. Asserts the VM consumed exactly
/// the expression.
///
/// # Safety
/// `receiver` is a live receiver of the declaring class, `caller` came from [`new_caller`], and the fixture
/// owner permits synthetic frames (`EngineOwner::new_for_script_fixtures`). `locals`/`result` match the
/// bytecode's local and result types.
pub unsafe fn step_native(
    access: CoreAccess<'_>, caller: *mut UFunction, receiver: *mut UObject, class: &str, name: &str, arguments: &[u8],
    locals: *mut std::ffi::c_void, result: *mut std::ffi::c_void,
) -> RuntimeResult<()> {
    unsafe {
        let decl = find_decl(class, name).unwrap_or_else(|| panic!("no S3 declaration for {class}.{name}"));
        declared(access, class, name);
        let mut code = native_opcode(decl.index);
        code.extend(arguments);
        code.push(0x16);
        let script = &raw mut (*caller.cast::<UStruct>()).script;
        array_storage::set(Hp2ArraySlots { data: &raw mut (*script).data, num: &raw mut (*script).num, max: &raw mut (*script).max },
            code.len() as i32, 1, ptr::null(), array_storage::system_allocator()).unwrap();
        ptr::copy_nonoverlapping(code.as_ptr(), (*script).data.cast(), code.len());
        let start = (*script).data.cast::<u8>();
        let mut frame = FFrame { node: caller.cast(), object: receiver.cast(), code: start, locals: locals.cast(), parent: ptr::null_mut() };
        access.execute_state_frame_step(&raw mut frame, result)?;
        assert_eq!(frame.code, start.add(code.len()), "the VM consumes the call expression exactly");
        Ok(())
    }
}

pub static DECLARATIONS: [Decl; 63] = [
    Decl { class: "Engine.ParticleFX", name: "GetParticleParams", index: 433, flags: 1025, parms_size: 60, num_parms: 3, return_offset: 56, size: 60, props: &[
        Prop { name: "Id", kind: "Core.IntProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "Params", kind: "Core.StructProperty", offset: 4, size: 52, dim: 1, flags: 128, mask: 0, ty: Some("Engine.ParticleFX.ParticleParams") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 56, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "SetCollision", index: 262, flags: 1025, parms_size: 12, num_parms: 3, return_offset: 65535, size: 12, props: &[
        Prop { name: "NewColActors", kind: "Core.BoolProperty", offset: 0, size: 4, dim: 1, flags: 144, mask: 1, ty: None },
        Prop { name: "NewBlockActors", kind: "Core.BoolProperty", offset: 4, size: 4, dim: 1, flags: 144, mask: 1, ty: None },
        Prop { name: "NewBlockPlayers", kind: "Core.BoolProperty", offset: 8, size: 4, dim: 1, flags: 144, mask: 1, ty: None }] },
    Decl { class: "Engine.Pawn", name: "EAdjustJump", index: 523, flags: 1025, parms_size: 12, num_parms: 1, return_offset: 0, size: 12, props: &[
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.Vector") }] },
    Decl { class: "Engine.Actor", name: "SetBase", index: 298, flags: 1025, parms_size: 8, num_parms: 1, return_offset: 65535, size: 8, props: &[
        Prop { name: "NewBase", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "SetOwner", index: 272, flags: 1025, parms_size: 8, num_parms: 1, return_offset: 65535, size: 8, props: &[
        Prop { name: "NewOwner", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "Move", index: 266, flags: 1025, parms_size: 16, num_parms: 2, return_offset: 12, size: 16, props: &[
        Prop { name: "Delta", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 12, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "Destroy", index: 279, flags: 1025, parms_size: 4, num_parms: 1, return_offset: 0, size: 4, props: &[
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 0, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "Spawn", index: 278, flags: 1025, parms_size: 52, num_parms: 6, return_offset: 44, size: 52, props: &[
        Prop { name: "SpawnClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "SpawnOwner", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 144, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "SpawnTag", kind: "Core.NameProperty", offset: 16, size: 4, dim: 1, flags: 144, mask: 0, ty: None },
        Prop { name: "SpawnLocation", kind: "Core.StructProperty", offset: 20, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "SpawnRotation", kind: "Core.StructProperty", offset: 32, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Rotator") },
        Prop { name: "ReturnValue", kind: "Core.ObjectProperty", offset: 44, size: 8, dim: 1, flags: 1408, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "SetRotation", index: 299, flags: 1025, parms_size: 16, num_parms: 2, return_offset: 12, size: 16, props: &[
        Prop { name: "NewRotation", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Rotator") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 12, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "MoveSmooth", index: 3969, flags: 1025, parms_size: 16, num_parms: 2, return_offset: 12, size: 16, props: &[
        Prop { name: "Delta", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 12, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "SetLocation", index: 267, flags: 1025, parms_size: 16, num_parms: 2, return_offset: 12, size: 16, props: &[
        Prop { name: "NewLocation", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 12, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "SetCollisionSize", index: 283, flags: 1025, parms_size: 16, num_parms: 4, return_offset: 12, size: 16, props: &[
        Prop { name: "NewRadius", kind: "Core.FloatProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "NewHeight", kind: "Core.FloatProperty", offset: 4, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "NewWidth", kind: "Core.FloatProperty", offset: 8, size: 4, dim: 1, flags: 144, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 12, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "SetTimer", index: 280, flags: 1025, parms_size: 8, num_parms: 2, return_offset: 65535, size: 8, props: &[
        Prop { name: "NewTimerRate", kind: "Core.FloatProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "bLoop", kind: "Core.BoolProperty", offset: 4, size: 4, dim: 1, flags: 128, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "SaveGameExists", index: 3972, flags: 1025, parms_size: 4, num_parms: 1, return_offset: 0, size: 4, props: &[
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 0, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "SetPhysics", index: 3970, flags: 1025, parms_size: 1, num_parms: 1, return_offset: 65535, size: 4, props: &[
        Prop { name: "newPhysics", kind: "Core.ByteProperty", offset: 0, size: 1, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor.EPhysics") }] },
    Decl { class: "Engine.Actor", name: "FastTrace", index: 548, flags: 1025, parms_size: 28, num_parms: 3, return_offset: 24, size: 28, props: &[
        Prop { name: "TraceEnd", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "TraceStart", kind: "Core.StructProperty", offset: 12, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 24, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "Trace", index: 277, flags: 1025, parms_size: 72, num_parms: 7, return_offset: 64, size: 72, props: &[
        Prop { name: "HitLocation", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "HitNormal", kind: "Core.StructProperty", offset: 12, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "TraceEnd", kind: "Core.StructProperty", offset: 24, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "TraceStart", kind: "Core.StructProperty", offset: 36, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "bTraceActors", kind: "Core.BoolProperty", offset: 48, size: 4, dim: 1, flags: 144, mask: 1, ty: None },
        Prop { name: "Extent", kind: "Core.StructProperty", offset: 52, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.ObjectProperty", offset: 64, size: 8, dim: 1, flags: 1408, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "GetWorldCollisionBox", index: 286, flags: 1025, parms_size: 32, num_parms: 2, return_offset: 4, size: 32, props: &[
        Prop { name: "bVisual", kind: "Core.BoolProperty", offset: 0, size: 4, dim: 1, flags: 144, mask: 1, ty: None },
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 4, size: 28, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.BoundingBox") }] },
    Decl { class: "Engine.Actor", name: "GetRenderExtent", index: 274, flags: 1025, parms_size: 12, num_parms: 1, return_offset: 0, size: 12, props: &[
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.Vector") }] },
    Decl { class: "Engine.Actor", name: "LinkSkelAnim", index: 0, flags: 1025, parms_size: 8, num_parms: 1, return_offset: 65535, size: 8, props: &[
        Prop { name: "Anim", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Animation") }] },
    Decl { class: "Engine.Actor", name: "GetSoundDuration", index: 0, flags: 1025, parms_size: 12, num_parms: 2, return_offset: 8, size: 12, props: &[
        Prop { name: "Sound", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Sound") },
        Prop { name: "ReturnValue", kind: "Core.FloatProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 0, ty: None }] },
    Decl { class: "Engine.WarpZoneInfo", name: "Warp", index: 314, flags: 1025, parms_size: 36, num_parms: 3, return_offset: 65535, size: 36, props: &[
        Prop { name: "Loc", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "Vel", kind: "Core.StructProperty", offset: 12, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "R", kind: "Core.StructProperty", offset: 24, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Rotator") }] },
    Decl { class: "Engine.WarpZoneInfo", name: "UnWarp", index: 315, flags: 1025, parms_size: 36, num_parms: 3, return_offset: 65535, size: 36, props: &[
        Prop { name: "Loc", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "Vel", kind: "Core.StructProperty", offset: 12, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "R", kind: "Core.StructProperty", offset: 24, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Rotator") }] },
    Decl { class: "Engine.Actor", name: "Multiply_ColorFloat", index: 552, flags: 13313, parms_size: 12, num_parms: 3, return_offset: 8, size: 12, props: &[
        Prop { name: "A", kind: "Core.StructProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Color") },
        Prop { name: "B", kind: "Core.FloatProperty", offset: 4, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.Color") }] },
    Decl { class: "Engine.Actor", name: "Multiply_FloatColor", index: 550, flags: 13313, parms_size: 12, num_parms: 3, return_offset: 8, size: 12, props: &[
        Prop { name: "A", kind: "Core.FloatProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "B", kind: "Core.StructProperty", offset: 4, size: 4, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Color") },
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.Color") }] },
    Decl { class: "Engine.Actor", name: "Add_ColorColor", index: 551, flags: 13313, parms_size: 12, num_parms: 3, return_offset: 8, size: 12, props: &[
        Prop { name: "A", kind: "Core.StructProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Color") },
        Prop { name: "B", kind: "Core.StructProperty", offset: 4, size: 4, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Color") },
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.Color") }] },
    Decl { class: "Engine.Actor", name: "Subtract_ColorColor", index: 549, flags: 13313, parms_size: 12, num_parms: 3, return_offset: 8, size: 12, props: &[
        Prop { name: "A", kind: "Core.StructProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Color") },
        Prop { name: "B", kind: "Core.StructProperty", offset: 4, size: 4, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Color") },
        Prop { name: "ReturnValue", kind: "Core.StructProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 0, ty: Some("Core.Object.Color") }] },
    Decl { class: "Engine.PlayerPawn", name: "GetDefaultURL", index: 0, flags: 1025, parms_size: 32, num_parms: 2, return_offset: 16, size: 32, props: &[
        Prop { name: "Option", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.StrProperty", offset: 16, size: 16, dim: 1, flags: 4195712, mask: 0, ty: None }] },
    Decl { class: "Engine.PlayerPawn", name: "UpdateURL", index: 546, flags: 1025, parms_size: 36, num_parms: 3, return_offset: 65535, size: 36, props: &[
        Prop { name: "NewOption", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "NewValue", kind: "Core.StrProperty", offset: 16, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "bSaveDefault", kind: "Core.BoolProperty", offset: 32, size: 4, dim: 1, flags: 128, mask: 1, ty: None }] },
    Decl { class: "Engine.PlayerPawn", name: "GetEntryLevel", index: 0, flags: 1025, parms_size: 8, num_parms: 1, return_offset: 0, size: 8, props: &[
        Prop { name: "ReturnValue", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 1408, mask: 0, ty: Some("Engine.LevelInfo") }] },
    Decl { class: "Engine.PlayerPawn", name: "ResetKeyboard", index: 544, flags: 1025, parms_size: 0, num_parms: 0, return_offset: 65535, size: 0, props: &[
        ] },
    Decl { class: "Engine.Actor", name: "GetURLMap", index: 547, flags: 1025, parms_size: 16, num_parms: 1, return_offset: 0, size: 16, props: &[
        Prop { name: "ReturnValue", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4195712, mask: 0, ty: None }] },
    Decl { class: "Engine.Actor", name: "GetMapName", index: 539, flags: 1025, parms_size: 52, num_parms: 4, return_offset: 36, size: 52, props: &[
        Prop { name: "NameEnding", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "MapName", kind: "Core.StrProperty", offset: 16, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "Dir", kind: "Core.IntProperty", offset: 32, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.StrProperty", offset: 36, size: 16, dim: 1, flags: 4195712, mask: 0, ty: None }] },
    Decl { class: "Engine.Actor", name: "GetNextInt", index: 0, flags: 1025, parms_size: 36, num_parms: 3, return_offset: 20, size: 36, props: &[
        Prop { name: "ClassName", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "Num", kind: "Core.IntProperty", offset: 16, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.StrProperty", offset: 20, size: 16, dim: 1, flags: 4195712, mask: 0, ty: None }] },
    Decl { class: "Engine.Actor", name: "GetNextIntDesc", index: 0, flags: 1025, parms_size: 52, num_parms: 4, return_offset: 65535, size: 52, props: &[
        Prop { name: "ClassName", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "Num", kind: "Core.IntProperty", offset: 16, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "Entry", kind: "Core.StrProperty", offset: 20, size: 16, dim: 1, flags: 4194688, mask: 0, ty: None },
        Prop { name: "Description", kind: "Core.StrProperty", offset: 36, size: 16, dim: 1, flags: 4194688, mask: 0, ty: None }] },
    Decl { class: "Engine.Actor", name: "GetCacheEntry", index: 0, flags: 1025, parms_size: 40, num_parms: 4, return_offset: 36, size: 40, props: &[
        Prop { name: "Num", kind: "Core.IntProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "Guid", kind: "Core.StrProperty", offset: 4, size: 16, dim: 1, flags: 4194688, mask: 0, ty: None },
        Prop { name: "FileName", kind: "Core.StrProperty", offset: 20, size: 16, dim: 1, flags: 4194688, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 36, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "GetNextSkin", index: 545, flags: 1025, parms_size: 68, num_parms: 5, return_offset: 65535, size: 68, props: &[
        Prop { name: "Prefix", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "CurrentSkin", kind: "Core.StrProperty", offset: 16, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "Dir", kind: "Core.IntProperty", offset: 32, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "SkinName", kind: "Core.StrProperty", offset: 36, size: 16, dim: 1, flags: 4194688, mask: 0, ty: None },
        Prop { name: "SkinDesc", kind: "Core.StrProperty", offset: 52, size: 16, dim: 1, flags: 4194688, mask: 0, ty: None }] },
    Decl { class: "Engine.GameInfo", name: "ParseKillMessage", index: 0, flags: 9216, parms_size: 80, num_parms: 5, return_offset: 64, size: 80, props: &[
        Prop { name: "KillerName", kind: "Core.StrProperty", offset: 0, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "VictimName", kind: "Core.StrProperty", offset: 16, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "WeaponName", kind: "Core.StrProperty", offset: 32, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "DeathMessage", kind: "Core.StrProperty", offset: 48, size: 16, dim: 1, flags: 4194432, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.StrProperty", offset: 64, size: 16, dim: 1, flags: 4195712, mask: 0, ty: None }] },
    Decl { class: "Engine.ParticleFX", name: "NumParticles", index: 431, flags: 1025, parms_size: 4, num_parms: 1, return_offset: 0, size: 4, props: &[
        Prop { name: "ReturnValue", kind: "Core.IntProperty", offset: 0, size: 4, dim: 1, flags: 1408, mask: 0, ty: None }] },
    Decl { class: "Engine.ParticleFX", name: "AddParticle", index: 432, flags: 1025, parms_size: 20, num_parms: 3, return_offset: 16, size: 20, props: &[
        Prop { name: "Id", kind: "Core.IntProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "Loc", kind: "Core.StructProperty", offset: 4, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 16, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.ParticleFX", name: "SetParticleParams", index: 434, flags: 1025, parms_size: 60, num_parms: 3, return_offset: 56, size: 60, props: &[
        Prop { name: "Id", kind: "Core.IntProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "Params", kind: "Core.StructProperty", offset: 4, size: 52, dim: 1, flags: 128, mask: 0, ty: Some("Engine.ParticleFX.ParticleParams") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 56, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.ParticleFX", name: "RecomputeDeltas", index: 435, flags: 1025, parms_size: 8, num_parms: 2, return_offset: 4, size: 8, props: &[
        Prop { name: "Id", kind: "Core.IntProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 4, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Pawn", name: "PickTarget", index: 531, flags: 1025, parms_size: 40, num_parms: 5, return_offset: 32, size: 40, props: &[
        Prop { name: "bestAim", kind: "Core.FloatProperty", offset: 0, size: 4, dim: 1, flags: 384, mask: 0, ty: None },
        Prop { name: "bestDist", kind: "Core.FloatProperty", offset: 4, size: 4, dim: 1, flags: 384, mask: 0, ty: None },
        Prop { name: "FireDir", kind: "Core.StructProperty", offset: 8, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "projStart", kind: "Core.StructProperty", offset: 20, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.ObjectProperty", offset: 32, size: 8, dim: 1, flags: 1408, mask: 0, ty: Some("Engine.Pawn") }] },
    Decl { class: "Engine.Pawn", name: "PickAnyTarget", index: 534, flags: 1025, parms_size: 40, num_parms: 5, return_offset: 32, size: 40, props: &[
        Prop { name: "bestAim", kind: "Core.FloatProperty", offset: 0, size: 4, dim: 1, flags: 384, mask: 0, ty: None },
        Prop { name: "bestDist", kind: "Core.FloatProperty", offset: 4, size: 4, dim: 1, flags: 384, mask: 0, ty: None },
        Prop { name: "FireDir", kind: "Core.StructProperty", offset: 8, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "projStart", kind: "Core.StructProperty", offset: 20, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.ObjectProperty", offset: 32, size: 8, dim: 1, flags: 1408, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Pawn", name: "AddPawn", index: 529, flags: 1025, parms_size: 0, num_parms: 0, return_offset: 65535, size: 0, props: &[
        ] },
    Decl { class: "Engine.Pawn", name: "RemovePawn", index: 530, flags: 1025, parms_size: 0, num_parms: 0, return_offset: 65535, size: 0, props: &[
        ] },
    Decl { class: "Engine.Pawn", name: "WaitForLanding", index: 527, flags: 1033, parms_size: 0, num_parms: 0, return_offset: 65535, size: 0, props: &[
        ] },
    Decl { class: "Engine.Pawn", name: "StopWaiting", index: 0, flags: 1024, parms_size: 0, num_parms: 0, return_offset: 65535, size: 0, props: &[
        ] },
    Decl { class: "Engine.Pawn", name: "FindStairRotation", index: 524, flags: 1025, parms_size: 8, num_parms: 2, return_offset: 4, size: 8, props: &[
        Prop { name: "DeltaTime", kind: "Core.FloatProperty", offset: 0, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "ReturnValue", kind: "Core.IntProperty", offset: 4, size: 4, dim: 1, flags: 1408, mask: 0, ty: None }] },
    Decl { class: "Engine.Pawn", name: "PickWallAdjust", index: 526, flags: 1025, parms_size: 4, num_parms: 1, return_offset: 0, size: 4, props: &[
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 0, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Pawn", name: "LineOfSightTo", index: 514, flags: 1025, parms_size: 12, num_parms: 2, return_offset: 8, size: 12, props: &[
        Prop { name: "Other", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Pawn", name: "CanSee", index: 533, flags: 1025, parms_size: 12, num_parms: 2, return_offset: 8, size: 12, props: &[
        Prop { name: "Other", kind: "Core.ObjectProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 8, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Pawn", name: "pointReachable", index: 521, flags: 1025, parms_size: 16, num_parms: 2, return_offset: 12, size: 16, props: &[
        Prop { name: "aPoint", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "ReturnValue", kind: "Core.BoolProperty", offset: 12, size: 4, dim: 1, flags: 1408, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "ChildActors", index: 305, flags: 1029, parms_size: 16, num_parms: 2, return_offset: 65535, size: 16, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "BasedActors", index: 306, flags: 1029, parms_size: 16, num_parms: 2, return_offset: 65535, size: 16, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "TouchingActors", index: 307, flags: 1029, parms_size: 16, num_parms: 2, return_offset: 65535, size: 16, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.ZoneInfo", name: "ZoneActors", index: 308, flags: 1029, parms_size: 16, num_parms: 2, return_offset: 65535, size: 16, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") }] },
    Decl { class: "Engine.Actor", name: "RadiusActors", index: 310, flags: 1029, parms_size: 32, num_parms: 4, return_offset: 65535, size: 32, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Radius", kind: "Core.FloatProperty", offset: 16, size: 4, dim: 1, flags: 128, mask: 0, ty: None },
        Prop { name: "Loc", kind: "Core.StructProperty", offset: 20, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") }] },
    Decl { class: "Engine.Actor", name: "VisibleActors", index: 311, flags: 1029, parms_size: 32, num_parms: 4, return_offset: 65535, size: 32, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Radius", kind: "Core.FloatProperty", offset: 16, size: 4, dim: 1, flags: 144, mask: 0, ty: None },
        Prop { name: "Loc", kind: "Core.StructProperty", offset: 20, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") }] },
    Decl { class: "Engine.Actor", name: "TraceActors", index: 309, flags: 1029, parms_size: 76, num_parms: 7, return_offset: 65535, size: 76, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "HitLoc", kind: "Core.StructProperty", offset: 16, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "HitNorm", kind: "Core.StructProperty", offset: 28, size: 12, dim: 1, flags: 384, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "End", kind: "Core.StructProperty", offset: 40, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "Start", kind: "Core.StructProperty", offset: 52, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "Extent", kind: "Core.StructProperty", offset: 64, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") }] },
    Decl { class: "Engine.Actor", name: "VisibleCollidingActors", index: 312, flags: 1029, parms_size: 36, num_parms: 5, return_offset: 65535, size: 36, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Radius", kind: "Core.FloatProperty", offset: 16, size: 4, dim: 1, flags: 144, mask: 0, ty: None },
        Prop { name: "Loc", kind: "Core.StructProperty", offset: 20, size: 12, dim: 1, flags: 144, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "bIgnoreHidden", kind: "Core.BoolProperty", offset: 32, size: 4, dim: 1, flags: 144, mask: 1, ty: None }] },
    Decl { class: "Engine.Actor", name: "AllActors", index: 304, flags: 1029, parms_size: 20, num_parms: 3, return_offset: 65535, size: 20, props: &[
        Prop { name: "BaseClass", kind: "Core.ClassProperty", offset: 0, size: 8, dim: 1, flags: 128, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "Actor", kind: "Core.ObjectProperty", offset: 8, size: 8, dim: 1, flags: 384, mask: 0, ty: Some("Engine.Actor") },
        Prop { name: "MatchTag", kind: "Core.NameProperty", offset: 16, size: 4, dim: 1, flags: 144, mask: 0, ty: None }] },
    Decl { class: "Engine.Actor", name: "TraceTexture", index: 285, flags: 1025, parms_size: 40, num_parms: 5, return_offset: 32, size: 40, props: &[
        Prop { name: "TraceEnd", kind: "Core.StructProperty", offset: 0, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "TraceStart", kind: "Core.StructProperty", offset: 12, size: 12, dim: 1, flags: 128, mask: 0, ty: Some("Core.Object.Vector") },
        Prop { name: "Flags", kind: "Core.IntProperty", offset: 24, size: 4, dim: 1, flags: 384, mask: 0, ty: None },
        Prop { name: "bTraceDecals", kind: "Core.BoolProperty", offset: 28, size: 4, dim: 1, flags: 144, mask: 1, ty: None },
        Prop { name: "ReturnValue", kind: "Core.ObjectProperty", offset: 32, size: 8, dim: 1, flags: 1408, mask: 0, ty: Some("Engine.Texture") }] },
];
