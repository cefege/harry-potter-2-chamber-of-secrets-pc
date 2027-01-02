//! Handwritten predicates for every frozen retail Engine replication condition.
//!
//! Each function is the source-level rule of one original `replication { reliable if ... }`
//! region, reviewed against the recovered Engine source and the original expression bytes.
//! They read only the canonical reflected receiver storage through the generated ABI layouts
//! and evaluate left to right with the same short-circuiting as the original expression. The
//! result is the raw `u32` the original boolean expression leaves in its result slot.
use hp2_abi::engine::generated::{AActor, ALevelInfo, APawn, UClass, UField, UObject};
use hp2_core::{core_access::RuntimeResult, name_owner::FindName, replication_binding::ReplicationSite};

const ROLE_AUTHORITY: u8 = 4;
const ROLE_AUTONOMOUS_PROXY: u8 = 3;
const ROLE_SIMULATED_PROXY: u8 = 2;
const DT_SPRITE: u8 = 1;
const DT_MESH: u8 = 2;
const DT_BRUSH: u8 = 3;
const PHYS_ROTATING: u8 = 5;
const NM_STANDALONE: u8 = 0;

/// Class-script offset the original `Level.NetMode` access reports for a `None` Level
/// (observed from the bytecode reference: `Class Engine.Pawn:0107`).
const NETMODE_WARNING_PC: i32 = 0x107;
const NETMODE_WARNING_PROPERTY: &str = "Level";

#[inline]
fn actor(site: &ReplicationSite<'_>) -> *const AActor {
    site.object().cast()
}

#[inline]
unsafe fn role_authority(a: *const AActor) -> bool {
    unsafe { (*a).role == ROLE_AUTHORITY }
}
#[inline]
unsafe fn role_below_authority(a: *const AActor) -> bool {
    unsafe { (*a).role < ROLE_AUTHORITY }
}
#[inline]
unsafe fn remote_autonomous(a: *const AActor) -> bool {
    unsafe { (*a).remote_role == ROLE_AUTONOMOUS_PROXY }
}
#[inline]
unsafe fn remote_simulated(a: *const AActor) -> bool {
    unsafe { (*a).remote_role == ROLE_SIMULATED_PROXY }
}
#[inline]
unsafe fn remote_at_least_simulated(a: *const AActor) -> bool {
    unsafe { (*a).remote_role >= ROLE_SIMULATED_PROXY }
}
#[inline]
unsafe fn remote_at_most_simulated(a: *const AActor) -> bool {
    unsafe { (*a).remote_role <= ROLE_SIMULATED_PROXY }
}
#[inline]
unsafe fn remote_below_simulated(a: *const AActor) -> bool {
    unsafe { (*a).remote_role < ROLE_SIMULATED_PROXY }
}
#[inline]
unsafe fn net_owner(a: *const AActor) -> bool {
    unsafe { (*a).b_net_owner() }
}
#[inline]
unsafe fn net_initial(a: *const AActor) -> bool {
    unsafe { (*a).b_net_initial() }
}
#[inline]
unsafe fn demo_recording(a: *const AActor) -> bool {
    unsafe { (*a).b_demo_recording() }
}
#[inline]
unsafe fn simulated_pawn(a: *const AActor) -> bool {
    unsafe { (*a).b_simulated_pawn() }
}
#[inline]
unsafe fn client_anim(a: *const AActor) -> bool {
    unsafe { (*a).b_client_anim() }
}
#[inline]
unsafe fn carried_item(a: *const AActor) -> bool {
    unsafe { (*a).b_carried_item() }
}
/// `!bDemoRecording || (bClientDemoRecording && bClientDemoNetFunc)`.
#[inline]
unsafe fn demo_net_func(a: *const AActor) -> bool {
    unsafe { !(*a).b_demo_recording() || ((*a).b_client_demo_recording() && (*a).b_client_demo_net_func()) }
}
/// `!bNetOwner || !bClientAnim`.
#[inline]
unsafe fn not_owner_anim(a: *const AActor) -> bool {
    unsafe { !net_owner(a) || !client_anim(a) }
}
/// `(bNetInitial || bSimulatedPawn) || RemoteRole < ROLE_SimulatedProxy`.
#[inline]
unsafe fn initial_or_simulated(a: *const AActor) -> bool {
    unsafe { (net_initial(a) || simulated_pawn(a)) || remote_below_simulated(a) }
}

/// The original `IsA` name test: class-chain names compared by name index.
unsafe fn is_a_named(site: &ReplicationSite<'_>, name: &str) -> RuntimeResult<bool> {
    let wanted = site.access().intern_str(name, FindName::Find)?;
    if wanted == 0 {
        return Ok(false);
    }
    // SAFETY: the receiver is a live instance; its class chain is canonical metadata.
    unsafe {
        let mut class = (*site.object()).class.cast::<UClass>();
        while !class.is_null() {
            if i32::from_ne_bytes((*class.cast::<UObject>()).name) == wanted {
                return Ok(true);
            }
            class = (*class.cast::<UField>()).super_field.cast();
        }
    }
    Ok(false)
}

const fn flag(value: bool) -> u32 {
    value as u32
}

macro_rules! predicate {
    ($name:ident, |$a:ident| $body:expr) => {
        pub(crate) unsafe fn $name(site: &ReplicationSite<'_>) -> RuntimeResult<u32> {
            let $a = actor(site);
            // SAFETY: the registry proves the receiver derives the declaring class.
            Ok(flag(unsafe { $body }))
        }
    };
}

predicate!(role_is_authority, |a| role_authority(a));
predicate!(role_is_below_authority, |a| role_below_authority(a));
predicate!(demo_recording_only, |a| demo_recording(a));
predicate!(remote_is_autonomous, |a| remote_autonomous(a));
predicate!(remote_is_simulated, |a| remote_simulated(a));
predicate!(owner_and_authority, |a| net_owner(a) && role_authority(a));
predicate!(authority_and_owner, |a| role_authority(a) && net_owner(a));
predicate!(initial_and_authority, |a| net_initial(a) && role_authority(a));
predicate!(authority_not_demo, |a| role_authority(a) && !demo_recording(a));
predicate!(demo_and_authority, |a| demo_recording(a) && role_authority(a));
predicate!(demo_net_func_and_authority, |a| demo_net_func(a) && role_authority(a));
predicate!(pawn_owner_player_initial_or_demo, |a| {
    let pawn = a.cast::<APawn>();
    (((net_owner(a) && (*pawn).b_is_player()) && net_initial(a)) && role_authority(a)) || demo_recording(a)
});
predicate!(instigator_and_authority, |a| ((*a).b_replicate_instigator() && remote_at_least_simulated(a))
    && role_authority(a));
predicate!(authority_and_animation_owner, |a| role_authority(a) && not_owner_anim(a));
predicate!(ambient_sound_and_animation_owner, |a| (!(*a).ambient_sound.is_null() && role_authority(a))
    && not_owner_anim(a));
predicate!(collision_and_authority, |a| ((*a).b_collide_actors() || (*a).b_collide_world())
    && role_authority(a));
predicate!(carried_initial_and_authority, |a| (!carried_item(a) && initial_or_simulated(a))
    && role_authority(a));
predicate!(carried_mesh_or_brush_and_authority, |a| {
    ((!carried_item(a) && ((*a).draw_type == DT_MESH || (*a).draw_type == DT_BRUSH))
        && initial_or_simulated(a))
        && role_authority(a)
});
predicate!(simulated_fall_or_proxy_motion, |a| {
    (*a).b_sim_fall() || ((remote_simulated(a) && (net_initial(a) || simulated_pawn(a))) || (*a).b_is_mover())
});
predicate!(simulated_fall_or_proxy_floor, |a| {
    (*a).b_sim_fall() || ((remote_simulated(a) && net_initial(a)) && !simulated_pawn(a))
});
predicate!(simulated_rotation, |a| (remote_simulated(a) && (*a).physics == PHYS_ROTATING) && net_initial(a));
predicate!(mesh_animation, |a| {
    (*a).draw_type == DT_MESH && ((remote_at_most_simulated(a) && not_owner_anim(a)) || demo_recording(a))
});
predicate!(visible_sprite_and_authority, |a| {
    (((*a).draw_type == DT_SPRITE && !(*a).b_hidden()) && (!(*a).b_only_owner_see() || net_owner(a)))
        && role_authority(a)
});
predicate!(mesh_and_authority, |a| (*a).draw_type == DT_MESH && role_authority(a));
predicate!(brush_and_authority, |a| (*a).draw_type == DT_BRUSH && role_authority(a));
predicate!(lit_and_authority, |a| (*a).light_type != 0 && role_authority(a));

/// `((!bDemoRecording || (...)) || ((Level.NetMode == NM_Standalone) && IsA('PlayerPawn'))) && Role == ROLE_Authority`.
pub(crate) unsafe fn pawn_demo_or_standalone_player(site: &ReplicationSite<'_>) -> RuntimeResult<u32> {
    let a = actor(site);
    // SAFETY: the registry proves the receiver derives Engine.Pawn.
    unsafe {
        if !demo_net_func(a) {
            let level = (*a).level.cast::<ALevelInfo>();
            let standalone = if level.is_null() {
                // The original context expression warns and yields the zero NetMode.
                site.accessed_none(NETMODE_WARNING_PC, NETMODE_WARNING_PROPERTY)?;
                NM_STANDALONE == 0
            } else {
                (*level).net_mode == NM_STANDALONE
            };
            if !(standalone && is_a_named(site, "PlayerPawn")?) {
                return Ok(0);
            }
        }
        Ok(flag(role_authority(a)))
    }
}
