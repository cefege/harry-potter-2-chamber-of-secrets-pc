//! AActor networking and misc logic (`Engine/Src/UnActor.cpp`, the part past the
//! replication block). The C++ `AActor` methods forward here. Engine objects
//! cross as raw pointers. Every `Hp2ActorServices` callback returns a status;
//! domain results are written through separate output pointers only on success.
//! Policies stop at the first failure, and native wrappers rethrow after Rust
//! returns. No exclusive native-object reference or receive-state lock spans a
//! callback: native virtual dispatch may reenter and mutate the same objects.
//!
//! Null `this`/`Other` is not checked. The C++ dereferences them, so the port
//! does the same raw dereference. That is intentional: the crash is preserved,
//! and no zero or no-op stands in for it.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use crate::native_guard::guarded;
use crate::prim;
use crate::vec::size_squared;
use hp2_abi::engine::generated::{
    AActor, ALevelInfo, AMover, APawn, APlayerPawn, APlayerReplicationInfo, FArchive, FBox, FBspSurf,
    FCheckResult, FDecal, FRotator, UClass, UDemoRecDriver, UGameEngine, ULevel, UModel, UNetConnection,
    UNetDriver, UObject, UPlayer, USkeletalMesh, UTexture,
};
use hp2_abi::{FCoords, FPlane, FVector};
use hp2_core::math;

/// Class identities for `Hp2ActorServices::actor_is_a`. The C++ adapter maps
/// each to the matching `StaticClass()` check.
pub mod class {
    pub const AMOVER: u32 = 0;
    pub const APAWN: u32 = 1;
    pub const APLAYERPAWN: u32 = 2;
    pub const APLAYERREPLICATIONINFO: u32 = 3;
    pub const APROJECTILE: u32 = 4;
    pub const ATRIGGER: u32 = 5;
    pub const ABRUSH: u32 = 6;
}

/// `ROLE_SimulatedProxy` (`EngineClasses.h`).
const ROLE_SIMULATED_PROXY: u8 = 2;
/// `PHYS_None` (`EngineClasses.h`).
const PHYS_NONE: u8 = 0;

/// `AActor::GetTopOwner`: follows the native owner chain to its non-owned root.
///
/// Like the original inline implementation, the actor pointer is dereferenced
/// directly and a cyclic owner graph never terminates.
///
/// # Safety
/// `actor` must be a non-null live `AActor` whose `Owner` chain consists of live
/// actors and is acyclic.
pub unsafe fn get_top_owner(actor: *mut AActor) -> *mut AActor {
    let mut top = actor;
    while unsafe { !(*top).owner.is_null() } {
        top = unsafe { (*top).owner.cast::<AActor>() };
    }
    top
}

/// `AActor::ToLocal`: inverse actor rotation followed by inverse location.
///
/// # Safety
/// `actor` must point to a live `AActor` whose transform is stable for the call.
pub unsafe fn to_local(actor: *const AActor) -> FCoords {
    unsafe {
        let coords = math::coords_div_rotator(
            &math::unit_coords(),
            math::FRotator {
                pitch: (*actor).rotation.pitch,
                yaw: (*actor).rotation.yaw,
                roll: (*actor).rotation.roll,
            },
            math::trig_table(),
        );
        math::coords_div_point(coords, (*actor).location)
    }
}

/// `AActor::IsBasedOn`: walks `Base`, including the initial actor.
///
/// The native implementation intentionally has no cycle detection. Preserve
/// that behavior rather than silently changing malformed base-chain handling.
///
/// # Safety
/// `actor` must be null or a live `AActor` whose `Base` chain consists of live
/// actors and is acyclic; `other` is only compared, never dereferenced.
pub unsafe fn is_based_on(actor: *const AActor, other: *const AActor) -> bool {
    let mut test = actor;
    while !test.is_null() {
        if test == other {
            return true;
        }
        test = unsafe { (*test).base.cast::<AActor>() };
    }
    false
}

/// `AActor::IsInZone`: actors whose recorded zone is their level's default
/// zone match every query; other actors match only their recorded zone.
///
/// # Safety
/// `actor` must point to a live `AActor` not mutably aliased during the call;
/// `zone` is only compared, never dereferenced.
pub unsafe fn is_in_zone(actor: *const AActor, zone: *const c_void) -> bool {
    let actor = unsafe { &*actor };
    actor.region.zone == actor.level || actor.region.zone == zone.cast_mut()
}

/// `AActor::WorldSoundRadius`.
pub fn world_sound_radius(actor: &AActor) -> f32 {
    25.0 * (f32::from(actor.sound_radius) + 1.0)
}

/// `AActor::WorldVolumetricRadius`.
pub fn world_volumetric_radius(actor: &AActor) -> f32 {
    25.0 * (f32::from(actor.volume_radius) + 1.0)
}

/// `AActor::WorldLightRadius`.
pub fn world_light_radius(actor: &AActor) -> f32 {
    let scale = if actor.draw_scale > 1.0 { actor.draw_scale } else { 1.0 };
    scale * 25.0 * (f32::from(actor.light_radius) + 1.0)
}

/// `AActor::GetLevel`.
///
/// # Safety
/// `actor` must point to a readable `AActor`.
pub unsafe fn get_level(actor: *const AActor) -> *mut c_void {
    unsafe { (*actor).x_level }
}

/// `AActor::IsPendingKill`.
///
/// # Safety
/// `actor` must point to a readable `AActor` (it may already be marked deleted).
pub unsafe fn is_pending_kill(actor: *const AActor) -> bool {
    unsafe { (*actor).b_delete_me() }
}
/// `PHYS_MovingBrush` (`EngineClasses.h`).
const PHYS_MOVING_BRUSH: u8 = 9;
/// `NM_Client` (`EngineClasses.h`).
const NM_CLIENT: u8 = 3;
/// `RF_Transactional` (`UnObjBas.h`).
const RF_TRANSACTIONAL: u32 = 0x0000_0001;
/// `RF_DebugSerialize` (`UnObjBas.h`).
const RF_DEBUG_SERIALIZE: u32 = 0x4000_0000;
/// `CLASS_Localized` (`UnObjBas.h`).
const CLASS_LOCALIZED: u32 = 0x0000_0020;

/// Engine calls the port needs. Every function takes engine objects as
/// `void*` and does the engine-side work in C++.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2ActorServices {
    pub level_hash_add_actor: unsafe extern "C" fn(level: *mut c_void, actor: *mut c_void) -> i32,
    pub level_hash_remove_actor: unsafe extern "C" fn(level: *mut c_void, actor: *mut c_void) -> i32,
    pub actor_is_a: unsafe extern "C" fn(obj: *const c_void, class_id: u32, out_value: *mut i32) -> i32,
    pub level_far_move_actor: unsafe extern "C" fn(
        level: *mut c_void,
        actor: *mut c_void,
        dest: *const c_void,
        test: i32,
        no_check: i32,
        out_value: *mut i32,
    ) -> i32,
    pub level_move_actor_to_rotation:
        unsafe extern "C" fn(level: *mut c_void, actor: *mut c_void, rot: *const c_void) -> i32,
    pub actor_move_smooth:
        unsafe extern "C" fn(actor: *mut c_void, delta: *const c_void, out_value: *mut i32) -> i32,
    pub actor_set_physics: unsafe extern "C" fn(actor: *mut c_void, phys: u8) -> i32,
    pub actor_event_bump: unsafe extern "C" fn(actor: *mut c_void, other: *mut c_void) -> i32,
    pub actor_event_detach: unsafe extern "C" fn(base: *mut c_void, actor: *mut c_void) -> i32,
    pub actor_event_attach: unsafe extern "C" fn(base: *mut c_void, actor: *mut c_void) -> i32,
    pub actor_event_base_change: unsafe extern "C" fn(actor: *mut c_void) -> i32,
    pub actor_event_lost_child: unsafe extern "C" fn(owner: *mut c_void, actor: *mut c_void) -> i32,
    pub actor_event_gained_child: unsafe extern "C" fn(owner: *mut c_void, actor: *mut c_void) -> i32,
    pub level_viewport0_actor_pri:
        unsafe extern "C" fn(level: *mut c_void, out_value: *mut *mut c_void) -> i32,
    pub check_failed: unsafe extern "C" fn(expr: *const c_char, line: i32) -> i32,
    pub actor_event_touch: unsafe extern "C" fn(actor: *mut c_void, other: *mut c_void) -> i32,
    pub actor_event_untouch: unsafe extern "C" fn(actor: *mut c_void, other: *mut c_void) -> i32,
    pub is_editor: unsafe extern "C" fn(out_value: *mut i32) -> i32,
    pub gcache_flush: unsafe extern "C" fn() -> i32,
    pub primitive_validate_actor: unsafe extern "C" fn(prim: *mut c_void, actor: *mut c_void) -> i32,
    pub uobject_process_event: unsafe extern "C" fn(
        obj: *mut c_void,
        func: *mut c_void,
        parms: *mut c_void,
        result: *mut c_void,
    ) -> i32,
    pub uobject_destroy: unsafe extern "C" fn(obj: *mut c_void) -> i32,
    pub render_interface_destroy: unsafe extern "C" fn(ri: *mut c_void) -> i32,
    pub object_conditional_destroy: unsafe extern "C" fn(obj: *mut c_void) -> i32,
    pub actor_load_localized: unsafe extern "C" fn(actor: *mut c_void) -> i32,
    pub uobject_post_load: unsafe extern "C" fn(obj: *mut c_void) -> i32,
    pub actor_event_possess: unsafe extern "C" fn(pawn: *mut c_void) -> i32,
    pub actor_log_possessed: unsafe extern "C" fn(pawn: *mut c_void) -> i32,
    pub mesh_collision_extent:
        unsafe extern "C" fn(mesh: *mut c_void, actor: *mut c_void, out: *mut c_void) -> i32,
    pub brush_collision_extent:
        unsafe extern "C" fn(brush: *mut c_void, actor: *mut c_void, out: *mut c_void) -> i32,
    pub mesh_render_bounding_box:
        unsafe extern "C" fn(mesh: *mut c_void, actor: *mut c_void, exact: i32, out: *mut c_void) -> i32,
    pub brush_render_bounding_box_coords:
        unsafe extern "C" fn(brush: *mut c_void, actor: *mut c_void, exact: i32, out: *mut c_void) -> i32,
    pub class_is_uclass_static: unsafe extern "C" fn(cls: *mut c_void, out_value: *mut i32) -> i32,
    pub archive_preload: unsafe extern "C" fn(ar: *mut c_void, obj: *mut c_void) -> i32,
    pub object_serialize_tagged_persistent: unsafe extern "C" fn(obj: *mut c_void, ar: *mut c_void) -> i32,
    pub object_serialize_bin: unsafe extern "C" fn(obj: *mut c_void, ar: *mut c_void) -> i32,
    pub archive_count_bytes: unsafe extern "C" fn(ar: *mut c_void, size: usize) -> i32,
    pub trace_line_texture_hit: unsafe extern "C" fn(
        actor: *mut c_void,
        trace_end: *const c_void,
        trace_start: *const c_void,
        out_location: *mut c_void,
        out_value: *mut *mut c_void,
    ) -> i32,
    pub bsp_surf_decal_count: unsafe extern "C" fn(surf: *mut c_void, out_value: *mut i32) -> i32,
    pub model_vector:
        unsafe extern "C" fn(model: *mut c_void, index: i32, out_value: *mut *const c_void) -> i32,
    pub model_point:
        unsafe extern "C" fn(model: *mut c_void, index: i32, out_value: *mut *const c_void) -> i32,
    pub bsp_surf_decal:
        unsafe extern "C" fn(surf: *mut c_void, index: i32, out_value: *mut *mut c_void) -> i32,
    pub actor_get_primitive: unsafe extern "C" fn(actor: *mut c_void, out_value: *mut *mut c_void) -> i32,
    pub object_is_valid: unsafe extern "C" fn(obj: *mut c_void, out_value: *mut i32) -> i32,
    pub actor_end_touch: unsafe extern "C" fn(actor: *mut c_void, other: *mut c_void, no_notify: i32) -> i32,
    pub actor_touch_to:
        unsafe extern "C" fn(actor: *mut c_void, other: *mut c_void, out_value: *mut i32) -> i32,
    pub render_interface_remove_root: unsafe extern "C" fn(ri: *mut c_void) -> i32,
    /// `this->performPhysics(DeltaSeconds)` through the live C++ vtable.
    pub actor_perform_physics: unsafe extern "C" fn(actor: *mut c_void, delta_seconds: f32) -> i32,
}

static mut ACTOR_SERVICES: Option<Hp2ActorServices> = None;

/// # Safety
/// `value` is the real, immutable `GHp2ActorServices` table; publication
/// happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_services(value: Hp2ActorServices) {
    unsafe { (&raw mut ACTOR_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_services` has run.
pub unsafe fn published_services() -> Result<Hp2ActorServices, i32> {
    unsafe { (&raw const ACTOR_SERVICES).read().ok_or(1) }
}

/// `appFailAssert` for a failed `check()`. The C++ adapter fixes the file to
/// `UnActor.cpp` and passes the oracle line.
fn touch_check(svc: &Hp2ActorServices, ok: bool, expr: &CStr, line: i32) -> Result<(), i32> {
    if !ok {
        unsafe { svc.check_failed(expr.as_ptr(), line)? };
    }
    Ok(())
}

/// The original file-static network exchange state is intentionally shared and
/// live across reentrant receives. Native engine execution is single-threaded;
/// callers must serialize threads, but must not lock out callback reentry.
struct SavedNet {
    location: FVector,
    rotation: FRotator,
    base: usize,
    collision: bool,
    radius: f32,
    height: f32,
    sim_anim: FPlane,
    sim_interpolate: FVector,
}

static mut SAVED: SavedNet = SavedNet {
    location: FVector { x: 0.0, y: 0.0, z: 0.0 },
    rotation: FRotator { pitch: 0, yaw: 0, roll: 0 },
    base: 0,
    collision: false,
    radius: 0.0,
    height: 0.0,
    sim_anim: FPlane { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
    sim_interpolate: FVector { x: 0.0, y: 0.0, z: 0.0 },
};

struct NativeActorTouchOps<'a> {
    svc: &'a Hp2ActorServices,
}

#[cfg(test)]
mod save_game_exists_tests {
    use super::*;

    #[test]
    fn file_size_sign_controls_existence() {
        assert!(!save_game_exists(-1));
        assert!(!save_game_exists(0));
        assert!(save_game_exists(1));
        assert!(save_game_exists(i32::MAX));
    }
}

#[cfg(test)]
mod animation_tests {
    use super::*;

    fn actor() -> AActor {
        unsafe { std::mem::zeroed() }
    }

    #[test]
    fn animation_requires_a_sequence_and_nonzero_play_or_tween_rate() {
        let mut a = actor();
        assert!(!is_animating(&a));

        a.anim_sequence = [1, 0, 0, 0];
        assert!(!is_animating(&a));

        a.anim_rate = 1.0;
        assert!(is_animating(&a));

        a.anim_rate = 0.0;
        a.tween_rate = -0.5;
        assert!(is_animating(&a));

        a.anim_sequence = [0; 4];
        assert!(!is_animating(&a));
    }
}

#[cfg(test)]
mod actor_inline_tests;

mod collision;
mod natives;
mod queries;
mod relation;
mod services;
mod touch;
mod trace_texture;

pub(crate) use collision::{ActorCollisionOps, set_collision_size_with_ops, set_collision_with_ops};
use collision::{add_vec, is_nearly_zero, scale_vec, sub_vec};
pub use collision::{
    exec_move, exec_set_collision_size, exec_set_location, exec_set_rotation, set_collision,
    set_collision_size,
};
pub(crate) use natives::exec_warp_with_coords;
pub use natives::{
    Hp2ActorFastTraceServices, Hp2ActorLatentServices, Hp2ActorSaveGameServices,
    Hp2ActorSoundDurationServices, Hp2ActorWarpServices, exec_fast_trace, exec_finish_interpolation,
    exec_get_sound_duration, exec_save_game_exists, exec_set_timer, exec_sleep, exec_trace, exec_warp,
    is_owned_by, poll_finish_anim, poll_finish_interpolation, poll_sleep, publish_fast_trace_services,
    publish_latent_services, publish_save_game_services, publish_sound_duration_services,
    publish_warp_services, publish_world_collision_box_services, published_fast_trace_services,
    published_latent_services, published_save_game_services, published_sound_duration_services,
    published_warp_services, published_world_collision_box_services,
};
#[cfg(test)]
use queries::is_blocked_by_level;
pub use queries::{
    CT_ALIGNED_CYLINDER, CT_ALIGNED_OVAL_CYLINDER, CT_BOX, CT_ORIENTED_CYLINDER, CT_ORIENTED_OVAL_CYLINDER,
    CT_SHAPE, Hp2ActorWorldCollisionBoxServices, actor_post_edit_change, carcass_update_frequency,
    decal_texture_override, destroy, get_cylinder_extent, get_hit_actor, get_primitive,
    get_render_bounding_box, get_render_extent, get_visibility_box, get_world_collision_box, is_animating,
    is_blocked_by, is_overlapping, point_inside_quad, point_inside_quad_planes, post_load, process_event,
    save_game_exists, serialize_persistence, set_player, spawned, zone_info_post_edit_change,
};
pub(crate) use queries::{
    SetPlayerOps, get_cylinder_extent_with, get_primitive_with, is_blocked_by_with, is_overlapping_with,
    process_event_with, set_player_with,
};
pub(crate) use relation::{
    ActorRelationEvent, ActorRelationOps, end_touch_with_ops, is_moving_brush_with, is_player_with,
    set_base_with_ops, set_owner_with_ops,
};
pub use relation::{
    begin_touch, end_touch, get_net_priority, get_player_pawn, get_skin, get_view_rotation, is_brush,
    is_moving_brush, is_player, is_static_brush, player_pawn_can_see, player_pawn_clear_screen,
    player_pawn_is_actor_visible, player_pawn_is_surf_visible, player_pawn_is_zone_visible,
    player_pawn_recompute_lighting, player_pawn_view_zone, post_net_receive, pre_net_receive, set_base,
    set_owner,
};
#[cfg(test)]
use relation::{get_player_pawn_with, get_view_rotation_with, is_brush_with};
pub use touch::touch_to;
pub(crate) use touch::{ActorTouchOps, begin_touch_with_ops};
pub use trace_texture::{TraceTextureOps, trace_texture, trace_texture_with_ops};
