use super::*;
use crate::level::ScreenActorsOps;

#[test]
fn game_state_exclusion_matches_single_fstring_substrings() {
    let owner = crate::render_owner::render_test_support::owner("game-state-exclusion");
    let access = owner.access();
    let actor = crate::render_owner::render_test_support::construct(access, "Engine.Scout");
    let exclude =
        unsafe { ptr::addr_of_mut!((*actor.cast::<AActor>()).exclude_game_states).cast::<TArrayRaw>() };
    let excluded: Vec<u32> = "gs_Intro,gs_Hub,gs_Finale".chars().map(u32::from).chain([0]).collect();
    unsafe { access.assign_fstring(exclude, &excluded) }.unwrap();
    let ops = CoreScreenActorsOps { access, level: ptr::null_mut(), group_storage: RefCell::new(Vec::new()) };
    let mut state = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
    for (current, expected) in [("GS_HUB", 1), ("GS_HUB_EXT", 0), ("GS_HU", 1)] {
        let units: Vec<u32> = current.chars().map(u32::from).chain([0]).collect();
        unsafe { access.assign_fstring(&mut state, &units) }.unwrap();
        assert_eq!(
            unsafe { ops.exclude_caps_contains(exclude.cast(), (&mut state as *mut TArrayRaw).cast()) }
                .unwrap(),
            expected,
            "native Caps().InStr() exclusion semantics for {current}",
        );
    }
    unsafe { access.destroy_owned_fstring(&mut state) }.unwrap();
    owner.shutdown().unwrap();
}
