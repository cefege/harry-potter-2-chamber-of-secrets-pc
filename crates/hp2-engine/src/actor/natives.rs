//! Script natives with their own service tables (`FastTrace`, `GetSoundDuration`, `Trace`,
//! timers, latent sleep/interpolation/animation, `Warp`, `SaveGameExists`) and the
//! publish-once storage for those tables.

use super::*;

/// Narrow adapter for `AActor::execFastTrace`'s model line check.
#[repr(C)]
pub struct Hp2ActorFastTraceServices {
    pub context: *mut c_void,
    pub fast_line_check: unsafe extern "C" fn(
        context: *mut c_void,
        actor: *mut c_void,
        trace_end: *const c_void,
        trace_start: *const c_void,
        out_result: *mut c_void,
    ) -> i32,
}

/// `AActor::execFastTrace`: check `TraceEnd` from `TraceStart`.
///
/// # Safety
/// `actor`, `out_result`, and `services` must remain valid for this call.
pub unsafe fn exec_fast_trace(
    actor: *mut AActor,
    trace_end: FVector,
    trace_start: FVector,
    out_result: *mut c_void,
    services: &Hp2ActorFastTraceServices,
) -> i32 {
    unsafe {
        (services.fast_line_check)(
            services.context,
            actor.cast(),
            (&trace_end as *const FVector).cast(),
            (&trace_start as *const FVector).cast(),
            out_result,
        )
    }
}

/// Narrow adapter for the native `USound::GetDuration` query.
#[repr(C)]
pub struct Hp2ActorSoundDurationServices {
    pub context: *mut c_void,
    pub get_duration:
        unsafe extern "C" fn(context: *mut c_void, sound: *mut c_void, out_duration: *mut c_void) -> i32,
}

/// `AActor::execGetSoundDuration`: return zero for no sound, else its duration.
///
/// # Safety
/// `out_result` and `services` must remain valid; non-null `sound` must be live.
pub unsafe fn exec_get_sound_duration(
    sound: *mut c_void,
    out_result: *mut c_void,
    services: &Hp2ActorSoundDurationServices,
) -> i32 {
    unsafe {
        if sound.is_null() {
            out_result.cast::<f32>().write_unaligned(0.0);
            return 0;
        }
        (services.get_duration)(services.context, sound, out_result)
    }
}

/// `AActor::execTrace`: select collision flags and dispatch the line check
/// directly through the published levact hub (`ULevel::SingleLineCheck`).
///
/// # Safety
/// `actor` and the three output pointers must be valid for this call.
pub unsafe fn exec_trace(
    actor: *mut AActor,
    trace_end: FVector,
    trace_start: FVector,
    trace_actors: i32,
    trace_extent: FVector,
    out_hit_actor: *mut c_void,
    out_hit_location: *mut c_void,
    out_hit_normal: *mut c_void,
) -> i32 {
    let trace_flags = if trace_actors != 0 {
        crate::levact::TRACE_ALL_COLLIDING
    } else {
        crate::levact::TRACE_LEVEL | crate::levact::TRACE_MOVERS
    };
    unsafe {
        let (svc, gmem) = match crate::levact::published_services() {
            Ok(value) => value,
            Err(status) => return status,
        };
        let ctx = crate::levact::LevelCtx { svc, gmem, ulevel: get_level(actor).cast() };
        let mut hit: FCheckResult = std::mem::zeroed();
        hit.time = 1.0;
        let query = crate::levact::LineQuery { end: trace_end, start: trace_start, extent: trace_extent };
        match ctx.svc.virtual_single_line_check(
            ctx.ulevel.cast(),
            &mut hit,
            actor.cast(),
            &query.end,
            &query.start,
            trace_flags,
            &query.extent,
            0,
        ) {
            Ok(_) => {
                out_hit_actor.cast::<*mut c_void>().write_unaligned(hit.actor);
                out_hit_location.cast::<FVector>().write_unaligned(hit.location);
                out_hit_normal.cast::<FVector>().write_unaligned(hit.normal);
                0
            }
            Err(status) => status,
        }
    }
}

/// `AActor::execSetTimer`: reset the counter and replace rate/loop state.
///
/// # Safety
/// `actor` must point to a live `AActor`.
pub unsafe fn exec_set_timer(actor: *mut AActor, timer_rate: f32, looping: i32) {
    unsafe {
        (*actor).timer_counter = 0.0;
        (*actor).timer_rate = timer_rate;
        (*actor).set_b_timer_loop(looping != 0);
    }
}

/// Narrow adapter for `GetStateFrame()->LatentAction`.
#[repr(C)]
pub struct Hp2ActorLatentServices {
    pub context: *mut c_void,
    pub set_latent_action: unsafe extern "C" fn(context: *mut c_void, actor: *mut c_void, action: i32) -> i32,
}

/// `AActor::execSleep`: set the latent action and countdown.
///
/// # Safety
/// `actor` and `services` must remain valid for the call.
pub unsafe fn exec_sleep(
    actor: *mut AActor,
    seconds: f32,
    sleep_action: i32,
    services: &Hp2ActorLatentServices,
) -> i32 {
    unsafe {
        (*actor).latent_float = seconds;
        (services.set_latent_action)(services.context, actor.cast(), sleep_action)
    }
}

/// `AActor::execPollSleep`: subtract elapsed time and awaken below half a tick.
///
/// # Safety
/// `actor` and `services` must remain valid for the call.
pub unsafe fn poll_sleep(actor: *mut AActor, delta_seconds: f32, services: &Hp2ActorLatentServices) -> i32 {
    unsafe {
        (*actor).latent_float -= delta_seconds;
        if (*actor).latent_float < 0.5 * delta_seconds {
            (services.set_latent_action)(services.context, actor.cast(), 0)
        } else {
            0
        }
    }
}

/// `AActor::execFinishInterpolation`: suspend until interpolation completes.
///
/// # Safety
/// `actor` and `services` must remain valid for the call.
pub unsafe fn exec_finish_interpolation(
    actor: *mut AActor,
    latent_action: i32,
    services: &Hp2ActorLatentServices,
) -> i32 {
    unsafe { (services.set_latent_action)(services.context, actor.cast(), latent_action) }
}

/// `AActor::execPollFinishInterpolation`: clear the latent action once
/// `bInterpolating` becomes false.
///
/// # Safety
/// `actor` and `services` must remain valid for the call.
pub unsafe fn poll_finish_interpolation(actor: *mut AActor, services: &Hp2ActorLatentServices) -> i32 {
    unsafe {
        if !(*actor).b_interpolating() {
            (services.set_latent_action)(services.context, actor.cast(), 0)
        } else {
            0
        }
    }
}

/// `AActor::execPollFinishAnim`: clear the latent action when animation finished.
///
/// # Safety
/// `actor` and `services` must remain valid for the call.
pub unsafe fn poll_finish_anim(actor: *mut AActor, services: &Hp2ActorLatentServices) -> i32 {
    unsafe {
        if (*actor).b_anim_finished() {
            (services.set_latent_action)(services.context, actor.cast(), 0)
        } else {
            0
        }
    }
}

/// `AActor::IsOwnedBy`: walk `Owner` from self through the ancestor chain.
///
/// # Safety
/// `actor` and every non-null `Owner` pointer in its chain must point to live
/// actors. Like the original method, cycles are not detected.
pub unsafe fn is_owned_by(actor: *const AActor, test_owner: *const AActor) -> i32 {
    let mut current = actor;
    while !current.is_null() {
        if current == test_owner {
            return 1;
        }
        current = unsafe { (*current).owner.cast::<AActor>() };
    }
    0
}

/*-----------------------------------------------------------------------------
    Publish-once storage for UnScript.cpp's per-native service tables (not
    `Hp2ActorServices`, which is published by its own owner elsewhere in this
    file). Each mirrors `hp2_core::vm_object::publish_services`.
-----------------------------------------------------------------------------*/

static mut FAST_TRACE_SERVICES: Option<Hp2ActorFastTraceServices> = None;

/// # Safety
/// `value` is the real, immutable `GActorFastTraceServices` table; publication
/// happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_fast_trace_services(value: Hp2ActorFastTraceServices) {
    unsafe { (&raw mut FAST_TRACE_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_fast_trace_services` has run.
pub unsafe fn published_fast_trace_services() -> Result<Hp2ActorFastTraceServices, i32> {
    unsafe { (&raw const FAST_TRACE_SERVICES).read().ok_or(1) }
}

static mut SOUND_DURATION_SERVICES: Option<Hp2ActorSoundDurationServices> = None;

/// # Safety
/// `value` is the real, immutable `GActorSoundDurationServices` table;
/// publication happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_sound_duration_services(value: Hp2ActorSoundDurationServices) {
    unsafe { (&raw mut SOUND_DURATION_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_sound_duration_services` has run.
pub unsafe fn published_sound_duration_services() -> Result<Hp2ActorSoundDurationServices, i32> {
    unsafe { (&raw const SOUND_DURATION_SERVICES).read().ok_or(1) }
}

static mut LATENT_SERVICES: Option<Hp2ActorLatentServices> = None;

/// # Safety
/// `value` is the real, immutable `GActorLatentServices` table; publication
/// happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_latent_services(value: Hp2ActorLatentServices) {
    unsafe { (&raw mut LATENT_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_latent_services` has run.
pub unsafe fn published_latent_services() -> Result<Hp2ActorLatentServices, i32> {
    unsafe { (&raw const LATENT_SERVICES).read().ok_or(1) }
}

static mut WORLD_COLLISION_BOX_SERVICES: Option<Hp2ActorWorldCollisionBoxServices> = None;

/// # Safety
/// `value` is the real, immutable `GActorWorldCollisionBoxServices` table;
/// publication happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_world_collision_box_services(value: Hp2ActorWorldCollisionBoxServices) {
    unsafe { (&raw mut WORLD_COLLISION_BOX_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_world_collision_box_services` has run.
pub unsafe fn published_world_collision_box_services() -> Result<Hp2ActorWorldCollisionBoxServices, i32> {
    unsafe { (&raw const WORLD_COLLISION_BOX_SERVICES).read().ok_or(1) }
}

/// Narrow adapter for `AWarpZoneInfo::execWarp`'s `WarpCoords` field read.
#[repr(C)]
pub struct Hp2ActorWarpServices {
    pub context: *mut c_void,
    pub warp_coords: unsafe extern "C" fn(context: *mut c_void, actor: *mut c_void, out: *mut c_void) -> i32,
}

/// `AWarpZoneInfo::execWarp`: transform `WarpLocation`/`WarpVelocity` by the
/// zone's transposed `WarpCoords`, and `WarpRotation` by
/// `(UNIT_COORDS / *WarpRotation * WarpCoords.Transpose()).OrthoRotation()`.
///
/// # Safety
/// `actor` must be a live `AWarpZoneInfo`; `warp_location`, `warp_velocity`,
/// `warp_rotation`, and `services` must remain valid for this call.
pub unsafe fn exec_warp(
    actor: *mut c_void,
    warp_location: *mut FVector,
    warp_velocity: *mut FVector,
    warp_rotation: *mut FRotator,
    services: &Hp2ActorWarpServices,
) -> i32 {
    unsafe {
        let mut warp_coords = std::mem::MaybeUninit::<FCoords>::zeroed();
        let status = (services.warp_coords)(services.context, actor, warp_coords.as_mut_ptr().cast());
        if status != 0 {
            return status;
        }
        exec_warp_with_coords(warp_coords.assume_init(), warp_location, warp_velocity, warp_rotation, true);
        0
    }
}

/// Shared coordinate/rotation transform used by Warp and UnWarp.
///
/// # Safety
/// The three output pointers must be non-null and writable.
pub(crate) unsafe fn exec_warp_with_coords(
    warp_coords: FCoords,
    warp_location: *mut FVector,
    warp_velocity: *mut FVector,
    warp_rotation: *mut FRotator,
    transpose_coords: bool,
) {
    unsafe {
        let coords = if transpose_coords { math::coords_transpose(warp_coords) } else { warp_coords };
        let trig = math::trig_table();
        *warp_location = math::vector_transform_point(*warp_location, coords);
        *warp_velocity = math::vector_transform(*warp_velocity, coords);
        let in_rotation = math::FRotator {
            pitch: (*warp_rotation).pitch,
            yaw: (*warp_rotation).yaw,
            roll: (*warp_rotation).roll,
        };
        let divided = math::coords_div_rotator(&math::unit_coords(), in_rotation, trig);
        let out_rotation = math::coords_ortho_rotation(&math::coords_mul(divided, coords), trig);
        *warp_rotation =
            FRotator { pitch: out_rotation.pitch, yaw: out_rotation.yaw, roll: out_rotation.roll };
    }
}

static mut WARP_SERVICES: Option<Hp2ActorWarpServices> = None;

/// # Safety
/// `value` is the real, immutable `GActorWarpServices` table; publication
/// happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_warp_services(value: Hp2ActorWarpServices) {
    unsafe { (&raw mut WARP_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_warp_services` has run.
pub unsafe fn published_warp_services() -> Result<Hp2ActorWarpServices, i32> {
    unsafe { (&raw const WARP_SERVICES).read().ok_or(1) }
}

/// Narrow adapter for `AActor::execSaveGameExists`'s save-slot file-size query.
#[repr(C)]
pub struct Hp2ActorSaveGameServices {
    pub context: *mut c_void,
    pub save_slot_file_size: unsafe extern "C" fn(context: *mut c_void, slot: i32, out: *mut i32) -> i32,
}

/// `AActor::execSaveGameExists`: query save slot 9's file size (the original
/// hardcodes `Save9.usa`) and report whether it exists (`FileSize > 0`).
///
/// # Safety
/// `out_result` and `services` must remain valid for this call.
pub unsafe fn exec_save_game_exists(out_result: *mut u32, services: &Hp2ActorSaveGameServices) -> i32 {
    unsafe {
        let mut file_size = 0;
        let status = (services.save_slot_file_size)(services.context, 9, &raw mut file_size);
        if status != 0 {
            return status;
        }
        out_result.write_unaligned(save_game_exists(file_size) as u32);
        0
    }
}

static mut SAVE_GAME_SERVICES: Option<Hp2ActorSaveGameServices> = None;

/// # Safety
/// `value` is the real, immutable `GActorSaveGameServices` table; publication
/// happens once, before any native dispatch, and invokes no callbacks.
pub unsafe fn publish_save_game_services(value: Hp2ActorSaveGameServices) {
    unsafe { (&raw mut SAVE_GAME_SERVICES).write(Some(value)) }
}

/// # Safety
/// Call only after `publish_save_game_services` has run.
pub unsafe fn published_save_game_services() -> Result<Hp2ActorSaveGameServices, i32> {
    unsafe { (&raw const SAVE_GAME_SERVICES).read().ok_or(1) }
}
