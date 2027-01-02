//! Owner, base and touch relations, network receive, skins, net priority, brush and
//! player queries, and the `APlayerPawn` rendering overrides.

use super::*;

/// Source operations needed by actor relation transitions.
pub(crate) trait ActorRelationOps {
    type Error;

    /// Dispatches one relation event to its receiver.
    ///
    /// # Safety
    /// Receiver and optional related actor remain live through reentry.
    unsafe fn event(
        &mut self,
        event: ActorRelationEvent,
        receiver: *mut c_void,
        related: *mut c_void,
    ) -> Result<(), Self::Error>;
}

/// Events emitted by SetOwner, SetBase and EndTouch source policies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActorRelationEvent {
    LostChild,
    GainedChild,
    Detach,
    Attach,
    BaseChange,
    UnTouch,
}

/// Shared `AActor::SetOwner` transition.
///
/// # Safety
/// `actor` and every non-null owner are live actors.
pub(crate) unsafe fn set_owner_with_ops<O: ActorRelationOps>(
    ops: &mut O,
    actor: *mut AActor,
    new_owner: *mut c_void,
) -> Result<(), O::Error> {
    unsafe {
        if !(*actor).owner.is_null() {
            ops.event(ActorRelationEvent::LostChild, (*actor).owner, actor.cast())?;
        }
        (*actor).owner = new_owner;
        if !(*actor).owner.is_null() {
            ops.event(ActorRelationEvent::GainedChild, (*actor).owner, actor.cast())?;
        }
        if new_owner.is_null() {
            (*actor).anim_bone = 0;
        }
    }
    Ok(())
}

struct NativeActorRelationOps<'a>(&'a Hp2ActorServices);

impl ActorRelationOps for NativeActorRelationOps<'_> {
    type Error = i32;

    unsafe fn event(
        &mut self,
        event: ActorRelationEvent,
        receiver: *mut c_void,
        related: *mut c_void,
    ) -> Result<(), Self::Error> {
        unsafe {
            match event {
                ActorRelationEvent::LostChild => self.0.actor_event_lost_child(receiver, related),
                ActorRelationEvent::GainedChild => self.0.actor_event_gained_child(receiver, related),
                ActorRelationEvent::Detach => self.0.actor_event_detach(receiver, related),
                ActorRelationEvent::Attach => self.0.actor_event_attach(receiver, related),
                ActorRelationEvent::BaseChange => self.0.actor_event_base_change(receiver),
                ActorRelationEvent::UnTouch => self.0.actor_event_untouch(receiver, related),
            }
        }
    }
}

/// Native adapter for the shared `AActor::SetOwner` transition.
///
/// # Safety
/// `actor` must be live and any non-null `new_owner` must be live.
pub unsafe fn set_owner(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    new_owner: *mut c_void,
) -> Result<(), i32> {
    unsafe { set_owner_with_ops(&mut NativeActorRelationOps(svc), actor, new_owner) }
}

/// Shared `AActor::SetBase` transition.
///
/// # Safety
/// `actor` and the complete base chain of a non-null `new_base` are live.
pub(crate) unsafe fn set_base_with_ops<O: ActorRelationOps>(
    ops: &mut O,
    actor: *mut AActor,
    new_base: *mut AActor,
    notify_actor: bool,
) -> Result<(), O::Error> {
    unsafe {
        let mut lp = new_base;
        while !lp.is_null() {
            if lp == actor {
                return Ok(());
            }
            lp = (*lp).base.cast();
        }
        if new_base != (*actor).base.cast() {
            let old = (*actor).base.cast::<AActor>();
            if !old.is_null() && old.cast::<c_void>() != (*actor).level {
                (*old).standing_count = (*old).standing_count.wrapping_sub(1);
                ops.event(ActorRelationEvent::Detach, old.cast(), actor.cast())?;
            }
            (*actor).base = new_base.cast();
            if !new_base.is_null() && new_base.cast::<c_void>() != (*actor).level {
                (*new_base).standing_count = (*new_base).standing_count.wrapping_add(1);
                ops.event(ActorRelationEvent::Attach, new_base.cast(), actor.cast())?;
            }
            if notify_actor {
                ops.event(ActorRelationEvent::BaseChange, actor.cast(), ptr::null_mut())?;
            }
        }
    }
    Ok(())
}

/// Native adapter for the shared `AActor::SetBase` transition.
///
/// # Safety
/// `actor` and the complete base chain of a non-null `new_base` are live.
pub unsafe fn set_base(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    new_base: *mut AActor,
    notify_actor: bool,
) -> Result<(), i32> {
    unsafe {
        guarded(c"AActor::SetBase", || {
            set_base_with_ops(&mut NativeActorRelationOps(svc), actor, new_base, notify_actor)
        })
    }
}

/// `AActor::PreNetReceive`. Saves the replicated state and pulls the actor out
/// of the level hash.
///
/// # Safety
/// `actor` must be a live `AActor` whose `XLevel` is a live `ULevel` with a
/// non-null `Hash` (the C++ dereferences it unconditionally when
/// `bCollideActors` is set).
pub unsafe fn pre_net_receive(svc: &Hp2ActorServices, actor: *mut AActor) -> Result<(), i32> {
    unsafe {
        let s = &raw mut SAVED;
        (*s).location = (*actor).location;
        (*s).rotation = (*actor).rotation;
        (*s).base = (*actor).base as usize;
        (*s).collision = (*actor).b_collide_actors();
        (*s).radius = (*actor).collision_radius;
        (*s).height = (*actor).collision_height;
        (*s).sim_anim = (*actor).sim_anim;
        if svc.actor_is_a(actor.cast(), class::AMOVER)? != 0 {
            (*s).sim_interpolate = (*actor.cast::<AMover>()).sim_interpolate;
        }
        if (*actor).b_collide_actors() {
            svc.level_hash_remove_actor((*actor).x_level, actor.cast())?;
        }
    }
    Ok(())
}

/// `AActor::PostNetReceive`. Swaps the saved state back in and applies the
/// deltas the replicated properties caused.
///
/// # Safety
/// Same requirements as [`pre_net_receive`]. `PreNetReceive` must have run first
/// for the saved values to be meaningful.
pub unsafe fn post_net_receive(svc: &Hp2ActorServices, actor: *mut AActor) -> Result<(), i32> {
    unsafe {
        let s = &raw mut SAVED;
        std::ptr::swap(&raw mut (*actor).location, &raw mut (*s).location);
        std::ptr::swap(&raw mut (*actor).rotation, &raw mut (*s).rotation);
        let cur_base = (*actor).base as usize;
        (*actor).base = (*s).base as *mut c_void;
        (*s).base = cur_base;
        let cur_collide = (*actor).b_collide_actors();
        (*actor).set_b_collide_actors((*s).collision);
        (*s).collision = cur_collide;
        std::ptr::swap(&raw mut (*actor).collision_radius, &raw mut (*s).radius);
        std::ptr::swap(&raw mut (*actor).collision_height, &raw mut (*s).height);
        if (*actor).b_collide_actors() {
            svc.level_hash_add_actor((*actor).x_level, actor.cast())?;
        }

        if svc.actor_is_a(actor.cast(), class::AMOVER)? != 0 {
            let mover = actor.cast::<AMover>();
            if (*s).sim_interpolate != (*mover).sim_interpolate {
                let si = (*mover).sim_interpolate;
                (*mover).old_pos = (*mover).sim_old_pos;
                (*mover).old_rot.yaw = (*mover).sim_old_rot_yaw;
                (*mover).old_rot.pitch = (*mover).sim_old_rot_pitch;
                (*mover).old_rot.roll = (*mover).sim_old_rot_roll;
                (*mover).phys_alpha = si.x * 0.01_f32;
                (*mover).phys_rate = si.y * 0.01_f32;
                // C++ `(INT)` conversion; out-of-range values differ from C (UB there).
                let keynums = si.z as i32;
                (*mover).key_num = (keynums & 255) as u8;
                (*mover).prev_key_num = (keynums >> 8) as u8;
                svc.actor_set_physics(actor.cast(), PHYS_MOVING_BRUSH)?;
                (*actor).set_b_interpolating(true);
            }
        }
        if svc.actor_is_a(actor.cast(), class::APLAYERPAWN)? != 0
            && !(*(*actor).x_level.cast::<ULevel>()).base.demo_rec_driver.is_null()
            && svc.level_demo_rec_has_server_connection((*actor).x_level)? != 0
        {
            let pp = actor.cast::<APlayerPawn>();
            (*pp).base.view_rotation.pitch = (*pp).demo_view_pitch;
            (*pp).base.view_rotation.yaw = (*pp).demo_view_yaw;
        }
        if (*actor).sim_anim != (*s).sim_anim {
            let sa = (*actor).sim_anim;
            (*actor).anim_frame = sa.x * 0.0001_f32;
            (*actor).anim_rate = sa.y * 0.0002_f32;
            (*actor).tween_rate = sa.z * 0.001_f32;
            (*actor).anim_last = sa.w * 0.0001_f32;
            if (*actor).anim_last < 0.0 {
                (*actor).anim_last *= -1.0;
                (*actor).set_b_anim_loop(true);
                if svc.actor_is_a(actor.cast(), class::APAWN)? != 0 && (*actor).anim_min_rate < 0.5_f32 {
                    (*actor).anim_min_rate = 0.5_f32;
                }
            } else {
                (*actor).set_b_anim_loop(false);
            }
        }
        if (*actor).location != (*s).location {
            if svc.actor_is_a(actor.cast(), class::APAWN)? != 0
                && (*actor).role == ROLE_SIMULATED_PROXY
                && !is_nearly_zero((*actor).velocity)
                && size_squared(sub_vec((*actor).location, (*s).location)) < 10000.0_f32
            {
                // Smooth out movement of other players to account for frame-rate jitter.
                let start_error = size_squared(sub_vec((*actor).location, (*s).location));
                let mut new_location = (*actor).location;
                if start_error > 1600.0_f32 {
                    let d = scale_vec(0.35_f32, sub_vec((*s).location, (*actor).location));
                    svc.actor_move_smooth(actor.cast(), (&d as *const FVector).cast())?;
                    if size_squared(sub_vec((*actor).location, (*s).location)) > 0.75_f32 * start_error {
                        new_location = add_vec(
                            new_location,
                            scale_vec(0.5_f32, sub_vec((*s).location, (*actor).location)),
                        );
                    }
                } else {
                    new_location =
                        add_vec(new_location, scale_vec(0.15_f32, sub_vec((*s).location, (*actor).location)));
                }
                svc.level_far_move_actor(
                    (*actor).x_level,
                    actor.cast(),
                    (&new_location as *const FVector).cast(),
                    0,
                    1,
                )?;
            } else {
                svc.level_far_move_actor(
                    (*actor).x_level,
                    actor.cast(),
                    (&(*s).location as *const FVector).cast(),
                    0,
                    1,
                )?;
            }
        }
        if (*actor).rotation.pitch != (*s).rotation.pitch
            || (*actor).rotation.yaw != (*s).rotation.yaw
            || (*actor).rotation.roll != (*s).rotation.roll
        {
            svc.level_move_actor_to_rotation(
                (*actor).x_level,
                actor.cast(),
                (&(*s).rotation as *const FRotator).cast(),
            )?;
        }
        if (*actor).collision_radius != (*s).radius || (*actor).collision_height != (*s).height {
            set_collision_size(svc, actor, (*s).radius, (*s).height)?;
        }
        if (*actor).b_collide_actors() != (*s).collision {
            let block_actors = (*actor).b_block_actors();
            let block_players = (*actor).b_block_players();
            set_collision(svc, actor, (*s).collision, block_actors, block_players)?;
        }
        if (*actor).base != ((*s).base as *mut AActor).cast() {
            svc.actor_event_bump(actor.cast(), ((*s).base as *mut AActor).cast())?;
            if !((*s).base as *mut AActor).is_null() {
                svc.actor_event_bump(((*s).base as *mut AActor).cast(), actor.cast())?;
            }
            set_base(svc, actor, (*s).base as *mut AActor, true)?;
        }
        (*actor).set_b_just_teleported(false);
        if svc.actor_is_a(actor.cast(), class::APLAYERREPLICATIONINFO)? != 0
            && (*(*actor).level.cast::<ALevelInfo>()).net_mode == NM_CLIENT
        {
            let pri = actor.cast::<APlayerReplicationInfo>();
            if !(*(*actor).x_level.cast::<ULevel>()).base.net_driver.is_null()
                && svc.level_viewport0_actor_pri((*actor).x_level)? == actor.cast()
            {
                // C++ `(INT)` conversion of `(AverageFrameTime * 1000) / 2`.
                let avg = svc.level_net_average_frame_time((*actor).x_level)?;
                let delta = ((avg * 1000.0_f32) / 2.0_f32) as i32;
                (*pri).ping = (*pri).ping.wrapping_sub(delta);
            }
            if (*pri).ping < 0 {
                (*pri).ping = 0;
            }
        }
    }
    Ok(())
}

/// `AActor::GetSkin`. `Index < ARRAY_COUNT(MultiSkins)` compares as unsigned
/// (`size_t`), so a negative index returns NULL.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn get_skin(actor: *const AActor, index: i32) -> *mut c_void {
    unsafe {
        if (index as u32) < 8 {
            std::ptr::addr_of!((*actor).multi_skins)
                .cast::<*mut c_void>()
                .offset(index as isize)
                .read_unaligned()
        } else {
            std::ptr::null_mut()
        }
    }
}

/// `AActor::GetNetPriority`. `Sent` and `Lag` are unused by the C++ body.
///
/// # Safety
/// `actor` must be a live `AActor`.
pub unsafe fn get_net_priority(actor: *const AActor, time: f32) -> f32 {
    unsafe {
        if (*actor).b_always_relevant() {
            let freq = (*actor).net_update_frequency * 0.1_f32;
            // `::Min` is `(A<=B) ? A : B`.
            let capped = if freq <= 1.0_f32 { freq } else { 1.0_f32 };
            (*actor).net_priority * time * capped
        } else {
            (*actor).net_priority * time
        }
    }
}

/// `AActor::BeginTouch(other)`. Projectile/trigger pairs get the reverse-ordered
/// notification so trigger callbacks cannot be suppressed by projectile teardown.
///
/// # Safety
/// `actor` and `other` must be live `AActor`s.
pub unsafe fn begin_touch(svc: &Hp2ActorServices, actor: *mut AActor, other: *mut AActor) -> Result<(), i32> {
    let mut ops = NativeActorTouchOps { svc };
    unsafe { begin_touch_with_ops(&mut ops, actor, other) }
}

/// `AActor::EndTouch(other, no_notify_self)`. Clears both touch slots and
/// fires `eventUnTouch` on each side that had one.
///
/// # Safety
/// `actor` and `other` must be live `AActor`s.
/// Shared `AActor::EndTouch(other, no_notify_self)` transition.
///
/// # Safety
/// `actor` and `other` are live actors.
pub(crate) unsafe fn end_touch_with_ops<O: ActorRelationOps>(
    ops: &mut O,
    actor: *mut AActor,
    other: *mut AActor,
    no_notify_self: i32,
) -> Result<(), O::Error> {
    unsafe {
        for i in 0..4 {
            if (*actor).touching[i] == other.cast() {
                (*actor).touching[i] = ptr::null_mut();
                if no_notify_self == 0 {
                    ops.event(ActorRelationEvent::UnTouch, actor.cast(), other.cast())?;
                }
                break;
            }
        }
        for i in 0..4 {
            if (*other).touching[i] == actor.cast() {
                (*other).touching[i] = ptr::null_mut();
                ops.event(ActorRelationEvent::UnTouch, other.cast(), actor.cast())?;
                break;
            }
        }
    }
    Ok(())
}

/// Native adapter for the shared `AActor::EndTouch` transition.
///
/// # Safety
/// `actor` and `other` are live actors.
pub unsafe fn end_touch(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    other: *mut AActor,
    no_notify_self: i32,
) -> Result<(), i32> {
    unsafe { end_touch_with_ops(&mut NativeActorRelationOps(svc), actor, other, no_notify_self) }
}

/// `AActor::IsBrush`: `Brush != NULL && IsA(ABrush::StaticClass())`.
///
/// # Safety
/// `actor` must point to a live `AActor` whose class chain is valid for `IsA`.
pub unsafe fn is_brush(svc: &Hp2ActorServices, actor: *const AActor) -> Result<bool, i32> {
    unsafe { is_brush_with(actor, |value, class| svc.actor_is_a(value, class).map(|v| v != 0)) }
}

pub(super) unsafe fn is_brush_with(
    actor: *const AActor,
    is_a: impl Fn(*const c_void, u32) -> Result<bool, i32>,
) -> Result<bool, i32> {
    unsafe { Ok(!(*actor).brush.is_null() && is_a(actor.cast(), class::ABRUSH)?) }
}

/// `AActor::IsStaticBrush`.
///
/// # Safety
/// `actor` must point to a live `AActor` whose class chain is valid for `IsA`.
pub unsafe fn is_static_brush(svc: &Hp2ActorServices, actor: *const AActor) -> Result<bool, i32> {
    unsafe { Ok(is_brush(svc, actor)? && (*actor).b_static()) }
}

/// `AActor::IsMovingBrush`.
///
/// # Safety
/// `actor` must point to a live `AActor` whose class chain is valid for `IsA`.
pub unsafe fn is_moving_brush(svc: &Hp2ActorServices, actor: *const AActor) -> Result<bool, i32> {
    unsafe { is_moving_brush_with(actor, |value, class| svc.actor_is_a(value, class).map(|v| v != 0)) }
}

/// Shared moving-brush policy; class identity is resolved by the owning runtime.
///
/// # Safety
/// `actor` is live and `is_a` checks its actual class without retaining the pointer.
pub(crate) unsafe fn is_moving_brush_with(
    actor: *const AActor,
    is_a: impl Fn(*const c_void, u32) -> Result<bool, i32>,
) -> Result<bool, i32> {
    unsafe { Ok(is_brush_with(actor, is_a)? && !(*actor).b_static()) }
}

/// `AActor::GetPlayerPawn`.
///
/// # Safety
/// `actor` must point to a live `AActor` whose class chain is valid for `IsA`.
pub unsafe fn get_player_pawn(svc: &Hp2ActorServices, actor: *const AActor) -> Result<*mut c_void, i32> {
    unsafe { get_player_pawn_with(actor, |value, class| svc.actor_is_a(value, class).map(|v| v != 0)) }
}

pub(super) unsafe fn get_player_pawn_with(
    actor: *const AActor,
    is_a: impl Fn(*const c_void, u32) -> Result<bool, i32>,
) -> Result<*mut c_void, i32> {
    unsafe {
        if !is_a(actor.cast(), class::APLAYERPAWN)? || (*actor.cast::<APlayerPawn>()).player.is_null() {
            return Ok(std::ptr::null_mut());
        }
        Ok(actor.cast_mut().cast())
    }
}

/// `AActor::IsPlayer`.
///
/// # Safety
/// `actor` must point to a live `AActor` whose class chain is valid for `IsA`.
pub unsafe fn is_player(svc: &Hp2ActorServices, actor: *const AActor) -> Result<bool, i32> {
    unsafe { is_player_with(actor, |value, class| svc.actor_is_a(value, class).map(|v| v != 0)) }
}

pub(crate) unsafe fn is_player_with(
    actor: *const AActor,
    is_a: impl Fn(*const c_void, u32) -> Result<bool, i32>,
) -> Result<bool, i32> {
    unsafe { Ok(is_a(actor.cast(), class::APAWN)? && (*actor.cast::<APawn>()).b_is_player()) }
}

/// `AActor::GetViewRotation`.
///
/// # Safety
/// `actor` must point to a live `AActor` whose class chain is valid for `IsA`.
pub unsafe fn get_view_rotation(svc: &Hp2ActorServices, actor: *const AActor) -> Result<FRotator, i32> {
    unsafe { get_view_rotation_with(actor, |value, class| svc.actor_is_a(value, class).map(|v| v != 0)) }
}

pub(super) unsafe fn get_view_rotation_with(
    actor: *const AActor,
    is_a: impl Fn(*const c_void, u32) -> Result<bool, i32>,
) -> Result<FRotator, i32> {
    unsafe {
        if is_a(actor.cast(), class::APAWN)? {
            Ok((*actor.cast::<APawn>()).view_rotation)
        } else {
            Ok((*actor).rotation)
        }
    }
}

/// Fixed rendering overrides on `APlayerPawn`.
pub const fn player_pawn_clear_screen() -> bool {
    false
}

pub const fn player_pawn_recompute_lighting() -> bool {
    false
}

pub const fn player_pawn_can_see() -> bool {
    false
}

pub const fn player_pawn_view_zone(view_zone: i32) -> i32 {
    view_zone
}

pub const fn player_pawn_is_zone_visible() -> bool {
    true
}

pub const fn player_pawn_is_surf_visible() -> bool {
    true
}

pub const fn player_pawn_is_actor_visible() -> bool {
    true
}
