//! Production dispatch for the registered Engine latent poll actions; the owner-contract tests call it directly.
use hp2_abi::engine::generated::{self, AActor};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};

use crate::{actor, actor_anim_owner, pawn_native_ai_owner, pawn_native_move_owner};

/// Polls the active action using the same typed owners as the interpreted natives.
///
/// # Safety
/// `actor` is live and has the appropriate pawn/world/state-frame resources for
/// `action`; callbacks may synchronously reenter the engine.
pub unsafe fn poll(access: CoreAccess<'_>, actor: *mut AActor, action: i32, delta: f32) -> RuntimeResult<()> {
    unsafe {
        match action {
            generated::EPOLL_Sleep => {
                actor_status(actor::poll_sleep(actor, delta, &actor_anim_owner::LATENT_SERVICES))
            }
            generated::EPOLL_FinishAnim => {
                actor_status(actor::poll_finish_anim(actor, &actor_anim_owner::LATENT_SERVICES))
            }
            generated::EPOLL_FinishInterpolation => {
                actor_status(actor::poll_finish_interpolation(actor, &actor_anim_owner::LATENT_SERVICES))
            }
            generated::AI_PollMoveTo | generated::AI_PollStrafeTo => {
                pawn_native_move_owner::poll_destination(access, actor.cast())
            }
            generated::AI_PollMoveToward => pawn_native_move_owner::poll_move_toward(access, actor.cast()),
            generated::AI_PollStrafeFacing => {
                pawn_native_move_owner::poll_strafe_facing(access, actor.cast())
            }
            generated::AI_PollTurnTo => pawn_native_move_owner::poll_turn_to(access, actor.cast()),
            generated::AI_PollTurnToward => pawn_native_move_owner::poll_turn_toward(access, actor.cast()),
            generated::AI_PollWaitForLanding => {
                pawn_native_ai_owner::poll_wait_for_landing(access, actor.cast(), &raw const delta)
            }
            _ => Err(RuntimeError::new("No direct Core VM operation for latent-action index")
                .with_context(&format!("index {:#06x}", action as u32))),
        }
    }
}

fn actor_status(status: i32) -> RuntimeResult<()> {
    if status == 0 { Ok(()) } else { Err(RuntimeError::new("Actor latent action has no state frame")) }
}

#[cfg(test)]
#[path = "latent_poll_tests.rs"]
mod tests;
