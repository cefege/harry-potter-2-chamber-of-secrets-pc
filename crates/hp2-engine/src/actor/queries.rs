//! Blocking and overlap, visibility and render boxes, decals, primitives and collision
//! boxes, lifecycle events (`Spawned`, `ProcessEvent`, `Destroy`, `PostLoad`),
//! `SetPlayer`, cylinder extents and persistence serialization.

use super::*;

/// `AActor::IsBlockedBy`.
pub(super) fn is_blocked_by_level(actor: &AActor, other: *const AActor) -> Option<bool> {
    (other.cast() == actor.level).then(|| actor.b_collide_world())
}

/// `AActor::IsBlockedBy` through the native class-test service.
///
/// # Safety
/// `actor` must point to a live `AActor`; `other` must be the actor's level info
/// or a live `AActor`. Both must stay live for the call.
pub unsafe fn is_blocked_by(
    svc: &Hp2ActorServices,
    actor: *const AActor,
    other: *const AActor,
) -> Result<bool, i32> {
    unsafe { is_blocked_by_with(actor, other, |value, class| svc.actor_is_a(value, class).map(|v| v != 0)) }
}

pub(crate) unsafe fn is_blocked_by_with<E>(
    actor: *const AActor,
    other: *const AActor,
    is_a: impl Fn(*const c_void, u32) -> Result<bool, E>,
) -> Result<bool, E> {
    unsafe {
        if let Some(result) = is_blocked_by_level(&*actor, other) {
            return Ok(result);
        }
        let is_brush = |value: *const AActor| -> Result<bool, E> {
            Ok(!(*value).brush.is_null() && is_a(value.cast(), class::ABRUSH)?)
        };
        let player_pawn = |value: *const AActor| -> Result<bool, E> {
            Ok(is_a(value.cast(), class::APLAYERPAWN)? && !(*value.cast::<APlayerPawn>()).player.is_null())
        };
        if is_brush(other)? {
            return Ok((*actor).b_collide_world()
                && if player_pawn(actor)? { (*other).b_block_players() } else { (*other).b_block_actors() });
        }
        if is_brush(actor)? {
            return Ok((*other).b_collide_world()
                && if player_pawn(other)? { (*actor).b_block_players() } else { (*actor).b_block_actors() });
        }
        let actor_player_or_projectile = player_pawn(actor)? || is_a(actor.cast(), class::APROJECTILE)?;
        let first_blocks =
            if actor_player_or_projectile { (*other).b_block_players() } else { (*other).b_block_actors() };
        if !first_blocks {
            return Ok(false);
        }
        let other_player_or_projectile = player_pawn(other)? || is_a(other.cast(), class::APROJECTILE)?;
        Ok(if other_player_or_projectile { (*actor).b_block_players() } else { (*actor).b_block_actors() })
    }
}

/// `AActor::IsOverlapping`. Written as plain `*` and `+`: each `Square` is a
/// separate inline call, so the original does not contract these into FMAs.
///
/// # Safety
/// `actor` and `other` must be live `AActor`s.
pub unsafe fn is_overlapping(
    svc: &Hp2ActorServices,
    actor: *const AActor,
    other: *const AActor,
) -> Result<i32, i32> {
    unsafe { is_overlapping_with(actor, other, |value| is_brush(svc, value)) }
}

pub(crate) unsafe fn is_overlapping_with<E>(
    actor: *const AActor,
    other: *const AActor,
    is_brush: impl Fn(*const AActor) -> Result<bool, E>,
) -> Result<i32, E> {
    unsafe {
        if !is_brush(actor)? && !is_brush(other)? && (*actor).level.cast_const() != other.cast::<c_void>() {
            let dx = (*actor).location.x - (*other).location.x;
            let dy = (*actor).location.y - (*other).location.y;
            let dz = (*actor).location.z - (*other).location.z;
            let r = (*actor).collision_radius + (*other).collision_radius;
            let h = (*actor).collision_height + (*other).collision_height;
            Ok(i32::from(dx * dx + dy * dy < r * r && dz * dz < h * h))
        } else {
            Ok(0)
        }
    }
}

/// `AActor::GetVisibilityBox`: `FBox(Location - Extent, Location + Extent)`,
/// where `Extent` is `(VisibilityRadius + 1, VisibilityRadius + 1, VisibilityHeight + 1)`.
/// The two-vector `FBox` constructor sets `IsValid = 1`.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn get_visibility_box(actor: *const AActor) -> FBox {
    unsafe {
        let r = (*actor).visibility_radius + 1.0_f32;
        let extent = FVector { x: r, y: r, z: (*actor).visibility_height + 1.0_f32 };
        let loc = (*actor).location;
        let mut bx: FBox = std::mem::zeroed();
        bx.min = sub_vec(loc, extent);
        bx.max = add_vec(loc, extent);
        bx.is_valid = 1;
        bx
    }
}

/// `AActor::IsAnimating`: `AnimSequence != NAME_None && (AnimRate != 0 || TweenRate != 0)`.
/// `NAME_None` is index 0 (first entry of `EName`).
pub fn is_animating(actor: &AActor) -> bool {
    actor.anim_sequence != [0u8; 4] && (actor.anim_rate != 0.0 || actor.tween_rate != 0.0)
}

/// `AActor::execSaveGameExists`: a save file exists only when its size is positive.
pub fn save_game_exists(file_size: i32) -> bool {
    file_size > 0
}

/// `ACarcass::UpdateFrequency`. `::Min(NetUpdateFrequency, 4.f)` is `(A<=B) ? A : B`.
/// The viewer and view vectors are unused by the C++ body.
///
/// # Safety
/// `actor` must be a live `ACarcass`.
pub unsafe fn carcass_update_frequency(actor: *const AActor) -> f32 {
    let a = unsafe { &*actor };
    if a.physics == PHYS_NONE && !is_animating(a) {
        let f = a.net_update_frequency;
        return if f <= 4.0 { f } else { 4.0 };
    }
    a.net_update_frequency
}

/// `AActor::GetHitActor`: `HitActor` when set, otherwise `this`.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn get_hit_actor(actor: *mut AActor) -> *mut c_void {
    let h = unsafe { (*actor).hit_actor };
    if h.is_null() { actor.cast() } else { h }
}

/// Cross product `a ^ b`, `UnMath.h:681` (non-PS2 branch). Contracted as built with
/// `-ffp-contract=on`: the first product of each component is fused and the second is
/// rounded then negated (`fnmul` + `fmadd` in the disassembly).
fn cross_fused(a: FVector, b: FVector) -> FVector {
    FVector {
        x: a.y.mul_add(b.z, -(a.z * b.y)),
        y: a.z.mul_add(b.x, -(a.x * b.z)),
        z: a.x.mul_add(b.y, -(a.y * b.x)),
    }
}

// `FPlane::PlaneDot` (`UnMath.h:1021`) = `X*P.X + Y*P.Y + Z*P.Z - W`. `prim::dot` has the
// contracted order (`Y*P.Y` rounded, `fma(X)`, `fma(Z)`) that the disassembly shows for
// both `operator|` and `PlaneDot`, so the same `prim::dot` covers `W` and `Dot`.

/// `PointInsideQuad` (static in `UnActor.cpp`). Four clip planes, one per edge
/// `(Verts[j], Verts[i])` with `j` starting at 3. A sign flip between consecutive
/// planes rejects the point. The plane `(V0, ClipNorm)` has `W = V0 | ClipNorm`.
/// `on_plane(ClipNorm, W, Dot)` observes each computed plane (used by the bit-exact test).
#[inline]
fn point_inside_quad_each(
    point: FVector,
    verts: &[FVector; 4],
    normal: FVector,
    mut on_plane: impl FnMut(FVector, f32, f32),
) -> bool {
    let mut prev_dot = 0.0f32;
    let mut j = 3usize;
    for i in 0..4 {
        let v0 = verts[j];
        let v1 = verts[i];
        let clip_norm = cross_fused(normal, sub_vec(v1, v0));
        let w = prim::dot(v0, clip_norm);
        let dot = prim::dot(clip_norm, point) - w;
        on_plane(clip_norm, w, dot);
        if dot * prev_dot < 0.0 {
            return false;
        }
        prev_dot = dot;
        j = i;
    }
    true
}

/// `PointInsideQuad`; see [`point_inside_quad_each`].
pub fn point_inside_quad(point: FVector, verts: &[FVector; 4], normal: FVector) -> bool {
    point_inside_quad_each(point, verts, normal, |_, _, _| {})
}

/// Test hook: per-plane `(ClipNorm, W, Dot)` for the bit-exact fixture.
pub fn point_inside_quad_planes(
    point: FVector,
    verts: &[FVector; 4],
    normal: FVector,
) -> (bool, Vec<(FVector, f32, f32)>) {
    let mut planes = Vec::with_capacity(4);
    let r = point_inside_quad_each(point, verts, normal, |n, w, d| planes.push((n, w, d)));
    (r, planes)
}

/// Decal step of `execTraceTexture`: starts from `texture` and replaces it with the texture of
/// each decal whose quad contains the hit point in surface-local space. Later decals win.
/// `decal_texture` runs only for containing decals, as in the oracle (`Decal->Actor->Texture`
/// dereferences the decal's actor).
pub fn decal_texture_override(
    mut texture: *mut c_void,
    hit_local: FVector,
    surf_normal: FVector,
    decal_count: i32,
    mut decal_at: impl FnMut(i32) -> *mut c_void,
    mut decal_vertices: impl FnMut(*mut c_void) -> [FVector; 4],
    mut decal_texture: impl FnMut(*mut c_void) -> *mut c_void,
) -> *mut c_void {
    for d in 0..decal_count {
        let decal = decal_at(d);
        let verts = decal_vertices(decal);
        if point_inside_quad(hit_local, &verts, surf_normal) {
            let t = decal_texture(decal);
            if !t.is_null() {
                texture = t;
            }
        }
    }
    texture
}

/// `AActor::PostEditChange` after `Super`: `if (GIsEditor) bLightChanged = 1`.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn actor_post_edit_change(svc: &Hp2ActorServices, actor: *mut AActor) -> Result<(), i32> {
    if unsafe { svc.is_editor()? } != 0 {
        unsafe { (*actor).set_b_light_changed(true) };
    }
    Ok(())
}

/// `AZoneInfo::PostEditChange` after `Super`: `if (GIsEditor) GCache.Flush()`.
///
/// # Safety
/// `svc` must hold valid service callbacks.
pub unsafe fn zone_info_post_edit_change(svc: &Hp2ActorServices) -> Result<(), i32> {
    if unsafe { svc.is_editor()? } != 0 {
        unsafe { svc.gcache_flush()? };
    }
    Ok(())
}

/// `CollideType` values (`EngineClasses.h`).
pub const CT_ALIGNED_CYLINDER: u8 = 0;
pub const CT_ORIENTED_CYLINDER: u8 = 1;
pub const CT_BOX: u8 = 2;
pub const CT_SHAPE: u8 = 3;
pub const CT_ALIGNED_OVAL_CYLINDER: u8 = 4;
pub const CT_ORIENTED_OVAL_CYLINDER: u8 = 5;

/// `AActor::GetPrimitive`. A `CT_Shape` actor uses its mesh, then its brush. Otherwise it
/// uses the engine primitive for its collide type. The C++ `default` case is aligned cylinder.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn get_primitive(svc: &Hp2ActorServices, actor: *const AActor) -> Result<*mut c_void, i32> {
    unsafe { get_primitive_with(actor, |level, slot| svc.level_engine_primitive(level, slot)) }
}

/// Shared Actor primitive-selection policy for native and canonical owners.
///
/// # Safety
/// `actor` is live; `engine_primitive` resolves its actual XLevel's engine primitive.
pub(crate) unsafe fn get_primitive_with<E>(
    actor: *const AActor,
    engine_primitive: impl FnOnce(*mut c_void, u8) -> Result<*mut c_void, E>,
) -> Result<*mut c_void, E> {
    if unsafe { (*actor).collide_type } == CT_SHAPE {
        let mesh = unsafe { (*actor).mesh };
        if !mesh.is_null() {
            return Ok(mesh);
        }
        let brush = unsafe { (*actor).brush };
        if !brush.is_null() {
            return Ok(brush);
        }
    }
    let slot = match unsafe { (*actor).collide_type } {
        CT_ORIENTED_CYLINDER => CT_ORIENTED_CYLINDER,
        CT_BOX => CT_BOX,
        CT_ALIGNED_OVAL_CYLINDER => CT_ALIGNED_OVAL_CYLINDER,
        CT_ORIENTED_OVAL_CYLINDER => CT_ORIENTED_OVAL_CYLINDER,
        _ => CT_ALIGNED_CYLINDER,
    };
    engine_primitive(unsafe { (*actor).x_level }, slot)
}

/// C++ virtual dispatch for the selected primitive's world collision bounds.
#[repr(C)]
pub struct Hp2ActorWorldCollisionBoxServices {
    pub context: *mut c_void,
    pub mesh_is_skeletal: unsafe extern "C" fn(context: *mut c_void, mesh: *mut c_void, out: *mut i32) -> i32,
    pub primitive_collision_bounding_box: unsafe extern "C" fn(
        context: *mut c_void,
        primitive: *mut c_void,
        actor: *mut c_void,
        world: i32,
        out: *mut c_void,
    ) -> i32,
}

/// `AActor::execGetWorldCollisionBox`: visual mesh/brush override, otherwise
/// the actor's virtual `GetPrimitive`, then its world collision box.
///
/// # Safety
/// `actor` must be live; `out` and both service tables must remain valid.
pub unsafe fn get_world_collision_box(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    visual: i32,
    out: *mut c_void,
    box_services: &Hp2ActorWorldCollisionBoxServices,
) -> Result<i32, i32> {
    if actor.is_null() || out.is_null() {
        return Err(1);
    }
    unsafe {
        let primitive = if visual != 0 && !(*actor).mesh.is_null() {
            (*actor).mesh
        } else if visual != 0 && !(*actor).brush.is_null() {
            (*actor).brush
        } else {
            svc.actor_get_primitive(actor.cast())?
        };
        let status = (box_services.primitive_collision_bounding_box)(
            box_services.context,
            primitive,
            actor.cast(),
            1,
            out,
        );
        if status != 0 {
            return Err(status);
        }
    }
    Ok(0)
}

/// `AActor::execGetRenderExtent`: skeletal meshes use `BoundingBoxSum`;
/// other meshes, brushes, or the virtual actor primitive use local collision
/// bounds. The result is `Max - Min`.
///
/// # Safety
/// `actor`, `out`, and both service tables must remain valid for the call.
pub unsafe fn get_render_extent(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    out: *mut c_void,
    box_services: &Hp2ActorWorldCollisionBoxServices,
) -> Result<i32, i32> {
    if actor.is_null() || out.is_null() {
        return Err(1);
    }
    unsafe {
        let mut is_skeletal = 0;
        if !(*actor).mesh.is_null() {
            let status =
                (box_services.mesh_is_skeletal)(box_services.context, (*actor).mesh, &raw mut is_skeletal);
            if status != 0 {
                return Err(status);
            }
        }
        let mut local = std::mem::MaybeUninit::<FBox>::zeroed();
        let bounds = if is_skeletal != 0 {
            &raw const (*(*actor).mesh.cast::<USkeletalMesh>()).bounding_box_sum
        } else {
            let primitive = if !(*actor).mesh.is_null() {
                (*actor).mesh
            } else if !(*actor).brush.is_null() {
                (*actor).brush
            } else {
                svc.actor_get_primitive(actor.cast())?
            };
            let status = (box_services.primitive_collision_bounding_box)(
                box_services.context,
                primitive,
                actor.cast(),
                0,
                local.as_mut_ptr().cast(),
            );
            if status != 0 {
                return Err(status);
            }
            local.as_ptr()
        };
        out.cast::<FVector>().write_unaligned(FVector {
            x: (*bounds).max.x - (*bounds).min.x,
            y: (*bounds).max.y - (*bounds).min.y,
            z: (*bounds).max.z - (*bounds).min.z,
        });
    }
    Ok(0)
}

/// `AActor::Spawned`: `if (CollideType == CT_Shape) GetPrimitive()->ValidateActor(this)`.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn spawned(svc: &Hp2ActorServices, actor: *mut AActor) -> Result<(), i32> {
    if unsafe { (*actor).collide_type } == CT_SHAPE {
        let prim = unsafe { svc.actor_get_primitive(actor.cast())? };
        unsafe { svc.primitive_validate_actor(prim, actor.cast())? };
    }
    Ok(())
}

/// `AActor::ProcessEvent`: `if (Level->bBegunPlay) Super::ProcessEvent(Function, Parms, Result)`.
///
/// # Safety
/// `actor` must be a live `AActor` with a valid `Level`.
pub unsafe fn process_event(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    func: *mut c_void,
    parms: *mut c_void,
    result: *mut c_void,
) -> Result<(), i32> {
    let level = unsafe { (*actor).level };
    process_event_with(unsafe { svc.level_begun_play(level)? } != 0, || unsafe {
        svc.uobject_process_event(actor.cast(), func, parms, result)
    })
}

/// AActor's virtual ProcessEvent gate; the supplied operation is UObject's
/// implementation, not virtual dispatch back into this guard.
pub(crate) fn process_event_with<E>(
    begun_play: bool,
    execute: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    if begun_play {
        execute()?;
    }
    Ok(())
}

/// `AActor::Destroy`: destroy the render interface, then the aux anims (the array length
/// is re-read each iteration, as in `for_array`), then `UObject::Destroy()`.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn destroy(svc: &Hp2ActorServices, actor: *mut AActor) -> Result<(), i32> {
    unsafe {
        if !(*actor).render_interface.is_null() {
            svc.render_interface_remove_root((*actor).render_interface)?;
            svc.object_conditional_destroy((*actor).render_interface)?;
            svc.render_interface_destroy((*actor).render_interface)?;
            (*actor).render_interface = std::ptr::null_mut();
        }
        let mut i: i32 = 0;
        while i < (*actor).aux_anims.num {
            let elem = *(*actor).aux_anims.data.cast::<*mut c_void>().add(i as usize);
            if !elem.is_null() {
                svc.object_conditional_destroy(elem)?;
            }
            i += 1;
        }
        svc.uobject_destroy(actor.cast())?;
    }
    Ok(())
}

/// `AActor::PostLoad`.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn post_load(svc: &Hp2ActorServices, actor: *mut AActor) -> Result<(), i32> {
    unsafe {
        svc.uobject_post_load(actor.cast())?;
        if svc.actor_class_is_localized(actor.cast())? != 0 {
            svc.actor_load_localized(actor.cast())?;
        }
        if !(*actor).brush.is_null() {
            svc.object_set_transactional((*actor).brush)?;
        }
        if !(*actor).brush.is_null() {
            let polys = svc.model_polys((*actor).brush)?;
            if !polys.is_null() {
                svc.object_set_transactional(polys)?;
            }
        }
        if (*actor).collide_type == CT_SHAPE && (!(*actor).brush.is_null() || !(*actor).mesh.is_null()) {
            let prim = svc.actor_get_primitive(actor.cast())?;
            svc.primitive_validate_actor(prim, actor.cast())?;
        }
    }
    Ok(())
}

/// `APlayerPawn::SetPlayer`: detach the previous pawn from `player`, attach `pawn`, then
/// send `eventPossess` and log.
///
/// # Safety
/// `pawn` must be a live `APlayerPawn`. `player` must be a live `UPlayer` unless the check fails.
pub unsafe fn set_player(
    svc: &Hp2ActorServices,
    pawn: *mut APlayerPawn,
    player: *mut c_void,
) -> Result<(), i32> {
    unsafe { set_player_with(&mut NativeSetPlayerOps(svc), pawn, player) }
}

/// `AActor::GetCylinderExtent`: shape-type collision extent from the mesh or brush, else
/// the collision box or cylinder dimensions. The result is written to `out`.
///
/// # Safety
/// `actor` must be a live `AActor`; `out` must be valid for one `FVector` write.
pub unsafe fn get_cylinder_extent(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    out: *mut FVector,
) -> Result<(), i32> {
    unsafe {
        guarded(c"AActor::GetCylinderExtent", || {
            get_cylinder_extent_with(
                actor,
                (*actor).collision_width,
                out,
                |mesh, owner, out| svc.mesh_collision_extent(mesh, owner, out),
                |brush, owner, out| svc.brush_collision_extent(brush, owner, out),
            )
        })
    }
}

/// Shared cylinder-extent policy, including mesh-before-brush shape precedence.
///
/// # Safety
/// `actor` is live; `out` is writable; callbacks initialize one `FVector` on success.
pub(crate) unsafe fn get_cylinder_extent_with<E>(
    actor: *mut AActor,
    collision_width: f32,
    out: *mut FVector,
    mesh_extent: impl FnOnce(*mut c_void, *mut c_void, *mut c_void) -> Result<(), E>,
    brush_extent: impl FnOnce(*mut c_void, *mut c_void, *mut c_void) -> Result<(), E>,
) -> Result<(), E> {
    unsafe {
        if (*actor).collide_type == CT_SHAPE {
            if !(*actor).mesh.is_null() {
                return mesh_extent((*actor).mesh, actor.cast(), out.cast());
            }
            if !(*actor).brush.is_null() {
                return brush_extent((*actor).brush, actor.cast(), out.cast());
            }
        }
        let radius = (*actor).collision_radius;
        let width =
            if (*actor).collide_type == CT_BOX && collision_width != 0.0 { collision_width } else { radius };
        out.write(FVector { x: radius, y: width, z: (*actor).collision_height });
        Ok(())
    }
}

/// `AActor::GetRenderBoundingBox`: mesh first, then brush, else the zero `FCoords`.
/// The result is written to `out`.
///
/// # Safety
/// `actor` must be a live `AActor`; `out` must be valid for one `FCoords` write.
pub unsafe fn get_render_bounding_box(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    exact: i32,
    out: *mut FCoords,
) -> Result<(), i32> {
    unsafe {
        if !(*actor).mesh.is_null() {
            svc.mesh_render_bounding_box((*actor).mesh, actor.cast(), exact, out.cast())?;
        } else if !(*actor).brush.is_null() {
            svc.brush_render_bounding_box_coords((*actor).brush, actor.cast(), exact, out.cast())?;
        } else {
            std::ptr::write_bytes(out, 0, 1);
        }
    }
    Ok(())
}

/// `AActor::SerializePersistence` (the guard/unguard and the commented-out frame-state block
/// stay in C++): flag as debug-serialized, preload the class, serialize the class properties
/// (tagged when loading or saving outside transactions, else binary), then count the bytes.
///
/// # Safety
/// `actor` must be a live `AActor`; `ar` must be a live `FArchive`.
pub unsafe fn serialize_persistence(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    ar: *mut c_void,
) -> Result<(), i32> {
    unsafe {
        let obj = actor.cast::<c_void>();
        svc.object_set_debug_serialize(obj)?;
        let the_class = svc.object_class(obj)?;
        let is_uclass = svc.class_is_uclass_static(the_class)? != 0;
        if !is_uclass {
            svc.archive_preload(ar, the_class)?;
        }
        let is_uclass_props = svc.class_is_uclass_static(the_class)? != 0;
        if !is_uclass_props {
            let loading_or_saving = svc.archive_is_loading(ar)? != 0 || svc.archive_is_saving(ar)? != 0;
            if loading_or_saving && svc.archive_is_trans(ar)? == 0 {
                svc.object_serialize_tagged_persistent(obj, ar)?;
            } else {
                svc.object_serialize_bin(obj, ar)?;
            }
        }
        let size = svc.object_properties_size(obj)?;
        svc.archive_count_bytes(ar, size)?;
    }
    Ok(())
}

pub(crate) trait SetPlayerOps {
    type Error;
    fn check_player(&mut self, valid: bool) -> Result<(), Self::Error>;
    unsafe fn player_actor(&mut self, player: *mut c_void) -> Result<*mut c_void, Self::Error>;
    unsafe fn set_actor(&mut self, player: *mut c_void, pawn: *mut c_void) -> Result<(), Self::Error>;
    unsafe fn possess(&mut self, pawn: *mut APlayerPawn) -> Result<(), Self::Error>;
    unsafe fn log_possessed(&mut self, pawn: *mut APlayerPawn) -> Result<(), Self::Error>;
}

/// Detaches the old pawn before publishing both ends of the new player link.
///
/// # Safety
/// Pawn and non-null player are live records in the adapter's ownership domain.
pub(crate) unsafe fn set_player_with<O: SetPlayerOps>(
    ops: &mut O,
    pawn: *mut APlayerPawn,
    player: *mut c_void,
) -> Result<(), O::Error> {
    ops.check_player(!player.is_null())?;
    unsafe {
        let old = ops.player_actor(player)?;
        if !old.is_null() {
            (*old.cast::<APlayerPawn>()).player = ptr::null_mut();
            ops.set_actor(player, ptr::null_mut())?;
        }
        (*pawn).player = player;
        ops.set_actor(player, pawn.cast())?;
        ops.possess(pawn)?;
        ops.log_possessed(pawn)?;
    }
    Ok(())
}

struct NativeSetPlayerOps<'a>(&'a Hp2ActorServices);
impl SetPlayerOps for NativeSetPlayerOps<'_> {
    type Error = i32;
    fn check_player(&mut self, valid: bool) -> Result<(), i32> {
        touch_check(self.0, valid, c"InPlayer!=NULL", 1073)
    }
    unsafe fn player_actor(&mut self, player: *mut c_void) -> Result<*mut c_void, i32> {
        unsafe { self.0.player_actor(player) }
    }
    unsafe fn set_actor(&mut self, player: *mut c_void, pawn: *mut c_void) -> Result<(), i32> {
        unsafe { self.0.player_set_actor(player, pawn) }
    }
    unsafe fn possess(&mut self, pawn: *mut APlayerPawn) -> Result<(), i32> {
        unsafe { self.0.actor_event_possess(pawn.cast()) }
    }
    unsafe fn log_possessed(&mut self, pawn: *mut APlayerPawn) -> Result<(), i32> {
        unsafe { self.0.actor_log_possessed(pawn.cast()) }
    }
}
