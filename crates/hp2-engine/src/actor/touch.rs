//! `TouchTo`/`BeginTouch` relationship policy over `ActorTouchOps`.

use super::*;

/// Engine leaves used by the shared TouchTo/BeginTouch relationship policy.
pub(crate) trait ActorTouchOps {
    type Error;
    unsafe fn validate_pair(&mut self, actor: *mut AActor, other: *mut AActor) -> Result<(), Self::Error>;
    unsafe fn validate_touch(&mut self, object: *mut c_void) -> Result<(), Self::Error>;
    unsafe fn is_a(&mut self, actor: *mut AActor, class_id: u32) -> Result<bool, Self::Error>;
    unsafe fn is_player(&mut self, actor: *mut AActor) -> Result<bool, Self::Error>;
    unsafe fn end_touch(&mut self, actor: *mut AActor, other: *mut AActor) -> Result<(), Self::Error>;
    unsafe fn event_touch(&mut self, actor: *mut AActor, other: *mut AActor) -> Result<(), Self::Error>;
}

/// Shared `TouchTo(Actor, Other)` slot selection and callback policy.
///
/// # Safety
/// `actor` and `other` must be live actors.
pub(crate) unsafe fn touch_to_with_ops<O: ActorTouchOps>(
    ops: &mut O,
    actor: *mut AActor,
    other: *mut AActor,
) -> Result<bool, O::Error> {
    unsafe {
        ops.validate_pair(actor, other)?;
    }
    let other_object = other.cast::<c_void>();
    let mut available = -1i32;
    for index in 0..4 {
        let touching = unsafe { (*actor).touching[index] };
        if touching.is_null() {
            available = index as i32;
        } else if touching == other_object {
            return Ok(true);
        }
    }
    if available == -1 {
        for index in 0..4 {
            let touching = unsafe { (*actor).touching[index] };
            unsafe {
                ops.validate_touch(touching)?;
            }
            if unsafe { (*touching.cast::<AActor>()).physics } == PHYS_NONE {
                unsafe {
                    ops.end_touch(actor, touching.cast())?;
                }
                available = index as i32;
            }
        }
        if available == -1 && unsafe { ops.is_a(other, class::APAWN)? } {
            for index in 0..4 {
                let touching = unsafe { (*actor).touching[index].cast::<AActor>() };
                if !unsafe { ops.is_a(touching, class::APAWN)? } {
                    unsafe {
                        ops.end_touch(actor, touching)?;
                    }
                    available = index as i32;
                    break;
                }
            }
            if available == -1 && unsafe { ops.is_player(other)? } {
                for index in 0..4 {
                    let touching = unsafe { (*actor).touching[index].cast::<AActor>() };
                    if !unsafe { ops.is_a(touching, class::APAWN)? } || !unsafe { ops.is_player(touching)? } {
                        unsafe {
                            ops.end_touch(actor, touching)?;
                        }
                        available = index as i32;
                        break;
                    }
                }
            }
        }
    }
    if available >= 0 {
        unsafe {
            (*actor).touching[available as usize] = other_object;
        }
        unsafe {
            ops.event_touch(actor, other)?;
        }
        if unsafe { (*actor).touching[available as usize] } != other_object {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Shared projectile/trigger-aware BeginTouch dispatch policy.
///
/// # Safety
/// Both actors must remain live for the duration of each operation.
pub(crate) unsafe fn begin_touch_with_ops<O: ActorTouchOps>(
    ops: &mut O,
    actor: *mut AActor,
    other: *mut AActor,
) -> Result<(), O::Error> {
    if unsafe { ops.is_a(actor, class::APROJECTILE)? } && unsafe { ops.is_a(other, class::ATRIGGER)? } {
        unsafe {
            touch_to_with_ops(ops, other, actor)?;
        }
        if !unsafe { (*actor).b_delete_me() } && !unsafe { (*other).b_delete_me() } {
            unsafe {
                touch_to_with_ops(ops, actor, other)?;
            }
        }
    } else if unsafe { ops.is_a(other, class::APROJECTILE)? } && unsafe { ops.is_a(actor, class::ATRIGGER)? }
    {
        unsafe {
            touch_to_with_ops(ops, actor, other)?;
        }
        if !unsafe { (*actor).b_delete_me() } && !unsafe { (*other).b_delete_me() } {
            unsafe {
                touch_to_with_ops(ops, other, actor)?;
            }
        }
    } else if unsafe { touch_to_with_ops(ops, actor, other)? } {
        unsafe {
            touch_to_with_ops(ops, other, actor)?;
        }
    }
    Ok(())
}

/// `TouchTo(Actor, Other)`: records `Other` in `Actor`'s touch slots, pruning
/// stale touches when all four slots are full. Returns `UBOOL`.
///
/// Native assertions, including `UObject::IsValid`, use checked leaves. Nested
/// `EndTouch` calls retain their own native guard and re-read the live slots.
///
/// # Safety
/// `actor` and `other` must be live `AActor`s.
pub unsafe fn touch_to(svc: &Hp2ActorServices, actor: *mut AActor, other: *mut AActor) -> Result<i32, i32> {
    let mut ops = NativeActorTouchOps { svc };
    unsafe { touch_to_with_ops(&mut ops, actor, other).map(|touched| if touched { 1 } else { 0 }) }
}

impl ActorTouchOps for NativeActorTouchOps<'_> {
    type Error = i32;

    unsafe fn validate_pair(&mut self, actor: *mut AActor, other: *mut AActor) -> Result<(), i32> {
        {
            touch_check(self.svc, !actor.is_null(), c"Actor", 1290)?;
            touch_check(self.svc, !other.is_null(), c"Other", 1291)?;
            touch_check(self.svc, actor != other, c"Actor!=Other", 1292)?;
        }
        Ok(())
    }

    unsafe fn validate_touch(&mut self, object: *mut c_void) -> Result<(), i32> {
        unsafe {
            touch_check(
                self.svc,
                self.svc.object_is_valid(object)? != 0,
                c"Actor->Touching[i]->IsValid()",
                1313,
            )
        }
    }

    unsafe fn is_a(&mut self, actor: *mut AActor, class_id: u32) -> Result<bool, i32> {
        Ok(unsafe { self.svc.actor_is_a(actor.cast(), class_id)? != 0 })
    }

    unsafe fn is_player(&mut self, actor: *mut AActor) -> Result<bool, i32> {
        Ok(unsafe { (*actor.cast::<APawn>()).b_is_player() })
    }

    unsafe fn end_touch(&mut self, actor: *mut AActor, other: *mut AActor) -> Result<(), i32> {
        unsafe { self.svc.actor_end_touch(actor.cast(), other.cast(), 0) }
    }

    unsafe fn event_touch(&mut self, actor: *mut AActor, other: *mut AActor) -> Result<(), i32> {
        unsafe { self.svc.actor_event_touch(actor.cast(), other.cast()) }
    }
}
