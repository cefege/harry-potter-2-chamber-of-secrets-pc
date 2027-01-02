use super::*;

#[test]
fn returns_the_last_actor_in_the_owner_chain() {
    let mut root: AActor = unsafe { std::mem::zeroed() };
    let mut middle: AActor = unsafe { std::mem::zeroed() };
    let mut leaf: AActor = unsafe { std::mem::zeroed() };
    middle.owner = (&mut root as *mut AActor).cast();
    leaf.owner = (&mut middle as *mut AActor).cast();

    assert_eq!(unsafe { get_top_owner(&mut leaf) }, &mut root as *mut AActor);
}

#[test]
fn base_chain_includes_self_and_stops_at_null() {
    let mut root: AActor = unsafe { std::mem::zeroed() };
    let mut child: AActor = unsafe { std::mem::zeroed() };
    let unrelated: AActor = unsafe { std::mem::zeroed() };
    child.base = (&mut root as *mut AActor).cast();

    assert!(unsafe { is_based_on(&child, &child) });
    assert!(unsafe { is_based_on(&child, &root) });
    assert!(!unsafe { is_based_on(&child, &unrelated) });
}

#[test]
fn level_default_zone_matches_any_zone_and_explicit_zone_matches_itself() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    let level = 3usize as *mut c_void;
    let zone = std::ptr::dangling_mut::<c_void>();
    let other_zone = 2usize as *mut c_void;

    actor.level = level;
    actor.region.zone = level;
    assert!(unsafe { is_in_zone(&actor, zone) });
    actor.region.zone = zone;
    assert!(unsafe { is_in_zone(&actor, zone) });
    assert!(!unsafe { is_in_zone(&actor, other_zone) });
}

#[test]
fn world_radius_helpers_follow_actor_fields() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    actor.sound_radius = 3;
    actor.volume_radius = 5;
    actor.light_radius = 2;
    actor.draw_scale = 0.5;
    assert_eq!(world_sound_radius(&actor), 100.0);
    assert_eq!(world_volumetric_radius(&actor), 150.0);
    assert_eq!(world_light_radius(&actor), 75.0);
    actor.draw_scale = 2.0;
    assert_eq!(world_light_radius(&actor), 150.0);
}

#[test]
fn level_accessor_returns_xlevel() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    let level = 7usize as *mut c_void;
    actor.x_level = level;
    assert_eq!(unsafe { get_level(&actor) }, level);
}

#[test]
fn pending_kill_reads_delete_bit() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    assert!(!unsafe { is_pending_kill(&actor) });
    actor.set_b_delete_me(true);
    assert!(unsafe { is_pending_kill(&actor) });
}

#[test]
fn blocked_by_level_uses_collide_world_before_class_queries() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    let other: AActor = unsafe { std::mem::zeroed() };
    actor.level = (&other as *const AActor).cast_mut().cast();
    actor.set_b_collide_world(true);
    assert_eq!(is_blocked_by_level(&actor, &other), Some(true));
    actor.set_b_collide_world(false);
    assert_eq!(is_blocked_by_level(&actor, &other), Some(false));
}

#[test]
fn blocked_by_stops_before_other_class_queries_when_first_side_does_not_block() {
    let actor: AActor = unsafe { std::mem::zeroed() };
    let other: AActor = unsafe { std::mem::zeroed() };
    let classes = std::cell::RefCell::new(Vec::new());
    assert!(
        !unsafe {
            is_blocked_by_with(&actor, &other, |_, class| {
                classes.borrow_mut().push(class);
                Ok::<bool, i32>(false)
            })
        }
        .unwrap()
    );
    assert_eq!(classes.into_inner(), vec![class::APLAYERPAWN, class::APROJECTILE]);
}

#[test]
fn brush_predicate_requires_brush_pointer_before_class_query() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    let calls = std::cell::Cell::new(0);
    assert!(
        !unsafe {
            is_brush_with(&actor, |_, _| {
                calls.set(calls.get() + 1);
                Ok(true)
            })
        }
        .unwrap()
    );
    assert_eq!(calls.get(), 0);

    actor.brush = std::ptr::dangling_mut::<c_void>();
    assert!(
        unsafe {
            is_brush_with(&actor, |_, class| {
                calls.set(calls.get() + 1);
                Ok(class == class::ABRUSH)
            })
        }
        .unwrap()
    );
    assert_eq!(calls.get(), 1);
}

#[test]
fn player_predicates_reject_nonmatching_classes_before_subclass_fields() {
    let actor: AActor = unsafe { std::mem::zeroed() };
    let player = unsafe {
        get_player_pawn_with(&actor, |_, class| {
            assert_eq!(class, class::APLAYERPAWN);
            Ok(false)
        })
    }
    .unwrap();
    assert!(player.is_null());
    assert!(
        !unsafe {
            is_player_with(&actor, |_, class| {
                assert_eq!(class, class::APAWN);
                Ok(false)
            })
        }
        .unwrap()
    );
}

#[test]
fn view_rotation_uses_actor_rotation_without_pawn_class() {
    let mut actor: AActor = unsafe { std::mem::zeroed() };
    actor.rotation = FRotator { pitch: 100, yaw: 200, roll: 300 };
    let rotation = unsafe {
        get_view_rotation_with(&actor, |_, class| {
            assert_eq!(class, class::APAWN);
            Ok(false)
        })
    }
    .unwrap();
    assert_eq!(rotation.pitch, 100);
    assert_eq!(rotation.yaw, 200);
    assert_eq!(rotation.roll, 300);
}

#[test]
fn player_pawn_rendering_overrides_remain_fixed() {
    assert!(!player_pawn_clear_screen());
    assert!(!player_pawn_recompute_lighting());
    assert!(!player_pawn_can_see());
    assert_eq!(player_pawn_view_zone(-42), -42);
    assert!(player_pawn_is_zone_visible());
    assert!(player_pawn_is_surf_visible());
    assert!(player_pawn_is_actor_visible());
}
