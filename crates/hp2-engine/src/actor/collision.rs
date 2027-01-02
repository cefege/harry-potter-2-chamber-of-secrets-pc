//! Collision flags and size, and the `SetCollisionSize`, `SetLocation`, `SetRotation`
//! and `Move` natives.

use super::*;

pub(super) fn sub_vec(a: FVector, b: FVector) -> FVector {
    FVector { x: a.x - b.x, y: a.y - b.y, z: a.z - b.z }
}

pub(super) fn add_vec(a: FVector, b: FVector) -> FVector {
    FVector { x: a.x + b.x, y: a.y + b.y, z: a.z + b.z }
}

pub(super) fn scale_vec(s: f32, a: FVector) -> FVector {
    FVector { x: s * a.x, y: s * a.y, z: s * a.z }
}

/// `FVector::IsNearlyZero` with `KINDA_SMALL_NUMBER`.
pub(super) fn is_nearly_zero(a: FVector) -> bool {
    const KINDA_SMALL_NUMBER: f32 = 1.0e-4;
    a.x.abs() < KINDA_SMALL_NUMBER && a.y.abs() < KINDA_SMALL_NUMBER && a.z.abs() < KINDA_SMALL_NUMBER
}

/// Backend operations shared by native actor collision policy and canonical Core adapters.
pub(crate) trait ActorCollisionOps {
    type Error;
    unsafe fn has_hash(&mut self, level: *mut c_void) -> Result<bool, Self::Error>;
    unsafe fn hash_remove(&mut self, level: *mut c_void, actor: *mut AActor) -> Result<(), Self::Error>;
    unsafe fn hash_add(&mut self, level: *mut c_void, actor: *mut AActor) -> Result<(), Self::Error>;
}

/// Updates collision flags and the actor hash through backend operations.
///
/// # Safety
/// `actor`, its `XLevel`, and objects reached by backend operations must be live.
pub(crate) unsafe fn set_collision_with_ops<O: ActorCollisionOps>(
    ops: &mut O,
    actor: *mut AActor,
    new_collide_actors: bool,
    new_block_actors: bool,
    new_block_players: bool,
) -> Result<(), O::Error> {
    let level = unsafe { (*actor).x_level };
    if unsafe { (*actor).b_collide_actors() } && unsafe { ops.has_hash(level)? } {
        unsafe {
            ops.hash_remove(level, actor)?;
        }
    }
    unsafe {
        (*actor).set_b_collide_actors(new_collide_actors);
        (*actor).set_b_block_actors(new_block_actors);
        (*actor).set_b_block_players(new_block_players);
    }
    if unsafe { (*actor).b_collide_actors() } && unsafe { ops.has_hash(level)? } {
        unsafe {
            ops.hash_add(level, actor)?;
        }
    }
    Ok(())
}

/// Resizes actor collision dimensions while preserving hash remove/add ordering.
///
/// # Safety
/// `actor`, its `XLevel`, and objects reached by backend operations must be live.
pub(crate) unsafe fn set_collision_size_with_ops<O: ActorCollisionOps>(
    ops: &mut O,
    actor: *mut AActor,
    new_radius: f32,
    new_height: f32,
) -> Result<(), O::Error> {
    let level = unsafe { (*actor).x_level };
    if unsafe { (*actor).b_collide_actors() } && unsafe { ops.has_hash(level)? } {
        unsafe {
            ops.hash_remove(level, actor)?;
        }
    }
    unsafe {
        (*actor).collision_radius = new_radius;
        (*actor).collision_height = new_height;
    }
    if unsafe { (*actor).b_collide_actors() } && unsafe { ops.has_hash(level)? } {
        unsafe {
            ops.hash_add(level, actor)?;
        }
    }
    Ok(())
}

struct NativeActorCollisionOps<'a>(&'a Hp2ActorServices);

impl ActorCollisionOps for NativeActorCollisionOps<'_> {
    type Error = i32;
    unsafe fn has_hash(&mut self, level: *mut c_void) -> Result<bool, i32> {
        Ok(unsafe { self.0.level_has_hash(level)? != 0 })
    }
    unsafe fn hash_remove(&mut self, level: *mut c_void, actor: *mut AActor) -> Result<(), i32> {
        unsafe { self.0.level_hash_remove_actor(level, actor.cast()) }
    }
    unsafe fn hash_add(&mut self, level: *mut c_void, actor: *mut AActor) -> Result<(), i32> {
        unsafe { self.0.level_hash_add_actor(level, actor.cast()) }
    }
}

/// `AActor::SetCollision`: update collision bits and maintain the level hash.
///
/// # Safety
/// `actor` must be a live `AActor` whose `XLevel` is a live `ULevel`.
pub unsafe fn set_collision(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    new_collide_actors: bool,
    new_block_actors: bool,
    new_block_players: bool,
) -> Result<(), i32> {
    unsafe {
        guarded(c"AActor::SetCollision", || {
            let mut ops = NativeActorCollisionOps(svc);
            set_collision_with_ops(&mut ops, actor, new_collide_actors, new_block_actors, new_block_players)
        })
    }
}

/// `AActor::SetCollisionSize`: update dimensions while maintaining the level hash.
///
/// # Safety
/// Same requirements as [`set_collision`].
pub unsafe fn set_collision_size(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    new_radius: f32,
    new_height: f32,
) -> Result<(), i32> {
    unsafe {
        guarded(c"AActor::SetCollisionSize", || {
            let mut ops = NativeActorCollisionOps(svc);
            set_collision_size_with_ops(&mut ops, actor, new_radius, new_height)
        })
    }
}

/// `AActor::execSetCollisionSize`: assign script width, resize, then return true.
///
/// # Safety
/// `actor` must satisfy [`set_collision_size`]'s requirements; `out_result`
/// must point to a writable `DWORD`.
pub unsafe fn exec_set_collision_size(
    svc: &Hp2ActorServices,
    actor: *mut AActor,
    new_radius: f32,
    new_height: f32,
    new_width: f32,
    out_result: *mut u32,
) -> Result<i32, i32> {
    Ok({
        if actor.is_null() || out_result.is_null() {
            return Err(1);
        }
        unsafe {
            (*actor).collision_width = new_width;
            set_collision_size(svc, actor, new_radius, new_height)?;
            *out_result = 1;
        }
        0
    })
}

/// `AActor::execSetLocation`: call `FarMoveActor` with its C++ defaults
/// (`Test=0`, `bNoCheck=0`) and write the UBOOL result.
///
/// # Safety
/// `actor` and `out_result` must be live pointers for this call.
pub unsafe fn exec_set_location(
    actor: *mut AActor,
    destination: *const FVector,
    out_result: *mut u32,
) -> Result<i32, i32> {
    Ok(unsafe {
        let (lsvc, gmem) = crate::levact::published_services()?;
        let ctx = crate::levact::LevelCtx { svc: lsvc, gmem, ulevel: (*actor).x_level.cast() };
        let destination_v = *destination;
        let moved = ctx.svc.virtual_far_move_actor(ctx.ulevel.cast(), actor.cast(), &destination_v, 0, 0)?;
        out_result.write_unaligned((moved != 0) as u32);
        0
    })
}

/// `AActor::execSetRotation`: `MoveActor(this, (0,0,0), NewRotation, Hit)`
/// with the engine's default movement flags, then write its UBOOL result.
///
/// # Safety
/// `actor` and `out_result` must be live pointers for this call.
pub unsafe fn exec_set_rotation(actor: *mut AActor, rotation: FRotator, out_result: *mut c_void) -> i32 {
    unsafe {
        let (lsvc, gmem) = match crate::levact::published_services() {
            Ok(value) => value,
            Err(status) => return status,
        };
        let ctx = crate::levact::LevelCtx { svc: lsvc, gmem, ulevel: (*actor).x_level.cast() };
        let mut hit: FCheckResult = std::mem::zeroed();
        let zero = FVector { x: 0.0, y: 0.0, z: 0.0 };
        match ctx.svc.virtual_move_actor(
            ctx.ulevel.cast(),
            actor.cast(),
            &zero,
            &rotation,
            &mut hit,
            0,
            0,
            0,
            0,
        ) {
            Ok(moved) => {
                out_result.cast::<u32>().write_unaligned((moved != 0) as u32);
                0
            }
            Err(status) => status,
        }
    }
}

/// `AActor::execMove`: `MoveActor(this, Delta, Rotation, Hit)`.
///
/// # Safety
/// `actor` and `out_result` must be live pointers for this call.
pub unsafe fn exec_move(actor: *mut AActor, delta: FVector, out_result: *mut c_void) -> i32 {
    unsafe {
        let (lsvc, gmem) = match crate::levact::published_services() {
            Ok(value) => value,
            Err(status) => return status,
        };
        let ctx = crate::levact::LevelCtx { svc: lsvc, gmem, ulevel: (*actor).x_level.cast() };
        let rotation = std::ptr::addr_of!((*actor).rotation).read_unaligned();
        let mut hit: FCheckResult = std::mem::zeroed();
        match ctx.svc.virtual_move_actor(
            ctx.ulevel.cast(),
            actor.cast(),
            &delta,
            &rotation,
            &mut hit,
            0,
            0,
            0,
            0,
        ) {
            Ok(moved) => {
                out_result.cast::<u32>().write_unaligned((moved != 0) as u32);
                0
            }
            Err(status) => status,
        }
    }
}
