//! Frame-free native bindings for `Engine.Canvas`.
//!
//! Every native here is a `FrameFreeNativeSpec` handler over a marshalled `NativeCall`; the
//! interpreted bridge and compiled callers reach the same code. Optional arguments with constant
//! defaults are resolved in the handler from presence (an omitted slot is zeroed).

use hp2_abi::FVector;
use hp2_abi::engine::generated::{
    AActor, FRotator, FSceneNode, TArrayRaw, UCanvas, UObject, URender, UViewport,
};
#[cfg(test)]
use hp2_core::NativeTileScope;
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use std::ptr;

/// Immutable native UCanvas registrations installed by the parent Core registry.
pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 9] = [
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "StrLen",
        native_index: Some(464),
        handler: str_len,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawText",
        native_index: Some(465),
        handler: draw_text,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawTile",
        native_index: Some(466),
        handler: draw_tile,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawActor",
        native_index: Some(467),
        handler: draw_actor,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawTileClipped",
        native_index: Some(468),
        handler: draw_tile_clipped,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawTextClipped",
        native_index: Some(469),
        handler: draw_text_clipped,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "TextSize",
        native_index: Some(470),
        handler: text_size,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawClippedActor",
        native_index: Some(471),
        handler: draw_clipped_actor,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.Canvas",
        function_name: "DrawPortal",
        native_index: Some(480),
        handler: draw_portal,
        default_for: None,
    },
];

/// The `Len()` units of a string argument, clipped to `maximum` and re-encoded as UTF-16 with a
/// terminating NUL. Reads the FString header directly: embedded NULs are part of the text, as in
/// the original `*P_GET_STR` consumers.
pub(crate) fn text_units_argument(
    call: &NativeCall<'_>,
    argument: usize,
    maximum: usize,
) -> RuntimeResult<Vec<u16>> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.field.kind != "Core.StrProperty" || slot.extent != size_of::<TArrayRaw>() {
        return Err(RuntimeError::new("native call value kind or width mismatch"));
    }
    // SAFETY: the checked, initialized string slot outlives this borrowed read.
    let source = unsafe { hp2_core::native_text::fstring_units(slot.address.cast::<TArrayRaw>()) };
    let length = source.len().min(maximum);
    let mut units = Vec::with_capacity(length * 2 + 1);
    for &unit in source.iter().take(length) {
        let scalar = char::from_u32(unit as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
        let mut encoded = [0; 2];
        units.extend_from_slice(scalar.encode_utf16(&mut encoded));
    }
    units.push(0);
    Ok(units)
}

/// An optional boolean with a constant default when the caller omitted it.
fn optional_boolean(call: &NativeCall<'_>, argument: usize, default: bool) -> RuntimeResult<bool> {
    if call.is_present(argument)? { call.boolean(CallValue::Argument(argument), 0) } else { Ok(default) }
}

/// An optional integer with a constant default when the caller omitted it.
fn optional_int(call: &NativeCall<'_>, argument: usize, default: i32) -> RuntimeResult<i32> {
    if call.is_present(argument)? { call.int(CallValue::Argument(argument), 0) } else { Ok(default) }
}

fn rotator(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<FRotator> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.field.kind != "Core.StructProperty"
        || slot.extent != size_of::<FRotator>()
        || !slot
            .field
            .type_identity
            .is_some_and(|identity| identity.eq_ignore_ascii_case("Core.Object.Rotator"))
    {
        return Err(RuntimeError::new("native call value is not a Rotator"));
    }
    // SAFETY: this initialized, checked struct contains exactly three integers.
    Ok(unsafe { slot.address.cast::<FRotator>().read_unaligned() })
}

unsafe fn compute_canvas_frame_size(access: CoreAccess<'_>, frame: *mut FSceneNode) -> RuntimeResult<()> {
    unsafe {
        crate::camera::compute_render_size_with(frame, |viewport, frame| {
            let device = ptr::addr_of!((*viewport).ren_dev).read_unaligned().cast();
            crate::render_device_owner::set_scene_node(access, device, frame).map_err(|_| -1)
        })
        .map_err(|_| RuntimeError::new("Canvas scene frame sizing failed"))
    }
}

unsafe fn compute_canvas_frame_coords(
    access: CoreAccess<'_>,
    frame: *mut FSceneNode,
    location: FVector,
    rotation: FRotator,
) -> RuntimeResult<()> {
    unsafe {
        crate::camera::compute_render_coords_with(frame, location, rotation, |frame| {
            compute_canvas_frame_size(access, frame).map_err(|_| -1)
        })
        .map_err(|_| RuntimeError::new("Canvas scene frame coordinate computation failed"))
    }
}
unsafe fn str_len(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    let units = text_units_argument(call, 0, 4095)?;
    let (width, height) = unsafe { crate::canvas_owner::native_str_len(access, object.cast(), &units)? };
    call.set_float(CallValue::Argument(1), 0, width as f32)?;
    call.set_float(CallValue::Argument(2), 0, height as f32)
}

unsafe fn draw_text(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    let units = text_units_argument(call, 0, usize::MAX)?;
    let cr = optional_boolean(call, 1, true)?;
    let num_chars = optional_int(call, 2, 0)?;
    // The cursor flag is part of the source ABI even though this native ignores it.
    unsafe { crate::canvas_owner::draw_text(access, object.cast(), &units, cr, num_chars) }
}

unsafe fn draw_tile(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { tile(access, object, false, call) }
}

unsafe fn draw_tile_clipped(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    unsafe { tile(access, object, true, call) }
}

/// Runs the ordinary DrawTile owner under a current Core lexical handoff.
///
/// The scope replaces the call's argument frame: it steps the seven ordered inputs and the one
/// finish operation of the selected invocation. Reached only through
/// `CoreAccess::execute_script_context_tile_with`.
///
/// # Safety
/// `access`, `object` and `scope` must identify the same live, current selected native
/// invocation. The scope must authorize this runner's seven ordered, synchronously writable
/// destinations and its one finish operation. Neither the scope nor a destination may escape or
/// operate a suspended frame.
#[cfg(test)]
pub(crate) unsafe fn health_draw_tile_selected(
    access: CoreAccess<'_>,
    object: *mut UObject,
    scope: &NativeTileScope<'_>,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    let mut texture = std::ptr::null_mut::<hp2_abi::engine::generated::UTexture>();
    let mut floats = [0.0_f32; 6];
    unsafe {
        scope.step_texture(&raw mut texture)?;
        for value in &mut floats {
            scope.step_float(value)?;
        }
        scope.finish_arguments()?;
        let [xl, yl, u, v, ul, vl] = floats;
        crate::canvas_owner::native_draw_tile(access, object.cast(), texture, xl, yl, u, v, ul, vl)
    }
}

unsafe fn tile(
    access: CoreAccess<'_>,
    object: *mut UObject,
    clipped: bool,
    call: &NativeCall<'_>,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    let texture = call.object(CallValue::Argument(0), 0)?.cast();
    let mut floats = [0.0_f32; 6];
    for (slot, value) in floats.iter_mut().enumerate() {
        *value = call.float(CallValue::Argument(slot + 1), 0)?;
    }
    let [xl, yl, u, v, ul, vl] = floats;
    unsafe {
        if clipped {
            crate::canvas_owner::native_draw_tile_clipped(
                access,
                object.cast(),
                texture,
                xl,
                yl,
                u,
                v,
                ul,
                vl,
            )
        } else {
            crate::canvas_owner::native_draw_tile(access, object.cast(), texture, xl, yl, u, v, ul, vl)
        }
    }
}

unsafe fn draw_text_clipped(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    let units = text_units_argument(call, 0, usize::MAX)?;
    let check_hotkey = optional_boolean(call, 1, false)?;
    unsafe { crate::canvas_owner::draw_text_clipped(access, object.cast(), &units, check_hotkey) }
}

unsafe fn text_size(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    if object.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    let units = text_units_argument(call, 0, usize::MAX)?;
    if let Some((width, height)) =
        unsafe { crate::canvas_owner::native_text_size(access, object.cast(), &units)? }
    {
        call.set_float(CallValue::Argument(1), 0, width as f32)?;
        call.set_float(CallValue::Argument(2), 0, height as f32)?;
    }
    Ok(())
}

unsafe fn draw_actor(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
    let wireframe = call.boolean(CallValue::Argument(1), 0)?;
    let clear_z = optional_boolean(call, 2, false)?;
    let canvas = object.cast::<UCanvas>();
    if canvas.is_null() {
        return Err(RuntimeError::new("Null canonical UCanvas"));
    }
    if actor.is_null() {
        let message = (*b"DrawActor: Missing Actor").map(u32::from);
        access.log_native_call(call, "Log", &message)?;
        return Ok(());
    }
    unsafe {
        crate::canvas_owner::draw_actor(access, canvas, actor, wireframe, clear_z)?;
    }
    Ok(())
}

unsafe fn draw_clipped_actor(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let actor = call.object(CallValue::Argument(0), 0)?.cast::<AActor>();
    let wireframe = call.boolean(CallValue::Argument(1), 0)?;
    let x = call.int(CallValue::Argument(2), 0)?;
    let y = call.int(CallValue::Argument(3), 0)?;
    let xb = call.int(CallValue::Argument(4), 0)?;
    let yb = call.int(CallValue::Argument(5), 0)?;
    let clear_z = optional_boolean(call, 6, false)?;
    unsafe {
        let canvas = object.cast::<UCanvas>();
        if canvas.is_null() {
            return Err(RuntimeError::new("Null canonical UCanvas"));
        }
        if actor.is_null() {
            let message = (*b"DrawClippedActor: Missing Actor").map(u32::from);
            access.log_native_call(call, "Log", &message)?;
            return Ok(());
        }
        let render = ptr::addr_of!((*canvas).render).read_unaligned().cast::<URender>();
        let scene = ptr::addr_of!((*canvas).frame).read_unaligned().cast::<FSceneNode>();
        let viewport = ptr::addr_of!((*canvas).viewport).read_unaligned().cast::<UViewport>();
        if render.is_null() || scene.is_null() || viewport.is_null() {
            return Err(RuntimeError::new("Invalid canonical Canvas DrawClippedActor input"));
        }

        let view_actor = ptr::addr_of!((*viewport).actor)
            .read_unaligned()
            .cast::<hp2_abi::engine::generated::APlayerPawn>();
        if view_actor.is_null() {
            return Err(RuntimeError::new("Canonical Canvas has no viewport actor"));
        }
        let old_x = ptr::addr_of!((*scene).x).read_unaligned();
        let old_y = ptr::addr_of!((*scene).y).read_unaligned();
        let old_xb = ptr::addr_of!((*scene).xb).read_unaligned();
        let old_yb = ptr::addr_of!((*scene).yb).read_unaligned();
        ptr::addr_of_mut!((*scene).x).write_unaligned(x);
        ptr::addr_of_mut!((*scene).y).write_unaligned(y);
        ptr::addr_of_mut!((*scene).xb).write_unaligned(xb);
        ptr::addr_of_mut!((*scene).yb).write_unaligned(yb);

        compute_canvas_frame_coords(
            access,
            scene,
            FVector { x: 0.0, y: 0.0, z: 0.0 },
            FRotator { pitch: 0, yaw: 0, roll: 0 },
        )?;
        let old_render_map = ptr::addr_of!((*view_actor).rend_map).read_unaligned();
        if wireframe {
            ptr::addr_of_mut!((*view_actor).rend_map)
                .write_unaligned(hp2_abi::engine::generated::ENGINE_REN_WIRE);
        }
        (*actor).set_b_hidden(false);
        if clear_z {
            let device = ptr::addr_of!((*viewport).ren_dev).read_unaligned().cast();
            crate::render_device_owner::clear_z(access, device)?;
        }
        crate::render_owner::draw_actor(access, render, scene, actor)?;
        (*actor).set_b_hidden(true);
        ptr::addr_of_mut!((*view_actor).rend_map).write_unaligned(old_render_map);
        ptr::addr_of_mut!((*scene).x).write_unaligned(old_x);
        ptr::addr_of_mut!((*scene).y).write_unaligned(old_y);
        ptr::addr_of_mut!((*scene).xb).write_unaligned(old_xb);
        ptr::addr_of_mut!((*scene).yb).write_unaligned(old_yb);
        compute_canvas_frame_size(access, scene)?;
    }
    Ok(())
}

unsafe fn draw_portal(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let x = call.int(CallValue::Argument(0), 0)?;
    let y = call.int(CallValue::Argument(1), 0)?;
    let width = call.int(CallValue::Argument(2), 0)?;
    let height = call.int(CallValue::Argument(3), 0)?;
    let camera_actor = call.object(CallValue::Argument(4), 0)?.cast::<AActor>();
    let camera_location = call.vector(CallValue::Argument(5), 0)?;
    let camera_rotation = rotator(call, 6)?;
    let fov = optional_int(call, 7, 90)?;
    let clear_z = optional_boolean(call, 8, true)?;
    unsafe {
        let canvas = object.cast::<UCanvas>();
        if canvas.is_null() {
            return Err(RuntimeError::new("Null canonical UCanvas"));
        }
        let viewport = ptr::addr_of!((*canvas).viewport).read_unaligned().cast::<UViewport>();
        let render = ptr::addr_of!((*canvas).render).read_unaligned().cast::<URender>();
        if viewport.is_null() || render.is_null() {
            return Err(RuntimeError::new("Invalid canonical Canvas DrawPortal input"));
        }
        let view_actor = ptr::addr_of!((*viewport).actor)
            .read_unaligned()
            .cast::<hp2_abi::engine::generated::APlayerPawn>();
        if view_actor.is_null() {
            return Err(RuntimeError::new("Canonical Canvas DrawPortal has no viewport actor"));
        }
        let saved_fov = ptr::addr_of!((*view_actor).base.fov_angle).read_unaligned();
        ptr::addr_of_mut!((*view_actor).base.fov_angle).write_unaligned(fov as f32);
        let portal_frame = crate::render_owner::create_master_frame(
            access,
            render,
            viewport,
            camera_location,
            camera_rotation,
        )?;
        ptr::addr_of_mut!((*portal_frame).xb).write_unaligned(x);
        ptr::addr_of_mut!((*portal_frame).yb).write_unaligned(y);
        ptr::addr_of_mut!((*portal_frame).x).write_unaligned(width);
        ptr::addr_of_mut!((*portal_frame).y).write_unaligned(height);
        compute_canvas_frame_size(access, portal_frame)?;
        if clear_z {
            crate::render_device_owner::global_clear_z(access)?;
        }
        let _ = camera_actor;
        crate::render_owner::draw_world(access, render, portal_frame)?;
        crate::render_owner::finish_master_frame(access, render, portal_frame)?;
        ptr::addr_of_mut!((*view_actor).base.fov_angle).write_unaligned(saved_fov);
    }
    Ok(())
}

#[cfg(test)]
#[path = "canvas_tile_vm_tests.rs"]
mod tile_vm_tests;
