use super::*;
use hp2_abi::engine::generated::{APawn, FStateFrame, UObject};
use hp2_core::core_access::{CoreOptions, CoreOwner};
use std::{path::PathBuf, ptr};

fn owner(label: &str) -> CoreOwner {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("script-state-latent-{label}-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
    CoreOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output: |_, _, _| Ok(()),
        log_file: None,
    })
    .unwrap()
}

#[test]
fn script_state_sleep_strict_threshold_and_interpolation() {
    let owner = owner("threshold");
    let mut actor: Box<AActor> = Box::new(unsafe { std::mem::zeroed() });
    let mut frame: Box<FStateFrame> = Box::new(unsafe { std::mem::zeroed() });
    let a = &mut *actor as *mut AActor;
    unsafe {
        (*a.cast::<UObject>()).state_frame = (&mut *frame as *mut FStateFrame).cast();
        frame.latent_action = generated::EPOLL_Sleep;
        actor.latent_float = 0.375;
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!(actor.latent_float, 0.125);
        assert_eq!(frame.latent_action, generated::EPOLL_Sleep);
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!(actor.latent_float, -0.125);
        assert_eq!(frame.latent_action, 0);
        frame.latent_action = generated::EPOLL_FinishInterpolation;
        actor.set_b_interpolating(true);
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!(frame.latent_action, generated::EPOLL_FinishInterpolation);
        actor.set_b_interpolating(false);
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!(frame.latent_action, 0);
    }
}

#[test]
fn script_state_finish_anim_uses_polled_channel_not_parent() {
    let owner = owner("channel");
    let mut parent: Box<AActor> = Box::new(unsafe { std::mem::zeroed() });
    let mut channel: Box<AActor> = Box::new(unsafe { std::mem::zeroed() });
    let mut frame: Box<FStateFrame> = Box::new(unsafe { std::mem::zeroed() });
    let a = &mut *channel as *mut AActor;
    unsafe {
        (*a.cast::<UObject>()).state_frame = (&mut *frame as *mut FStateFrame).cast();
        frame.latent_action = generated::EPOLL_FinishAnim;
        parent.set_b_anim_finished(true);
        channel.set_b_anim_finished(false);
        poll(owner.access(), a, frame.latent_action, 0.0).unwrap();
        assert_eq!(frame.latent_action, generated::EPOLL_FinishAnim);
        channel.set_b_anim_finished(true);
        poll(owner.access(), a, frame.latent_action, 0.0).unwrap();
        assert_eq!(frame.latent_action, 0);
    }
}

#[test]
fn script_state_pawn_lost_targets_and_landing_poll_side_effects() {
    let owner = owner("pawn");
    let mut pawn: Box<APawn> = Box::new(unsafe { std::mem::zeroed() });
    let mut frame: Box<FStateFrame> = Box::new(unsafe { std::mem::zeroed() });
    let a = (&mut *pawn as *mut APawn).cast::<AActor>();
    unsafe {
        (*a.cast::<UObject>()).state_frame = (&mut *frame as *mut FStateFrame).cast();
        for action in
            [generated::AI_PollMoveToward, generated::AI_PollStrafeFacing, generated::AI_PollTurnToward]
        {
            frame.latent_action = action;
            poll(owner.access(), a, action, 0.25).unwrap();
            assert_eq!(frame.latent_action, 0, "lost target for action {action}");
        }
        frame.latent_action = generated::AI_PollWaitForLanding;
        (*a).physics = 2;
        (*a).latent_float = 0.25;
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!((*a).latent_float, 0.0);
        assert_eq!(frame.latent_action, generated::AI_PollWaitForLanding);
        (*a).physics = 1;
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!(frame.latent_action, 0);
        assert_eq!((*a).latent_float, 0.0);
        let mut calls = 0;
        (*a).physics = 2;
        (*a).latent_float = 0.125;
        let delta = 0.25_f32;
        crate::pawn_native_ai::poll_wait_for_landing_with(
            a.cast(),
            &delta,
            |_, _| -> Result<(), ()> { panic!("falling must not clear latent action") },
            |p| {
                assert_eq!(p, a.cast());
                calls += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!((*a).latent_float, -0.125);
        assert_eq!(calls, 1);
        assert!(poll(owner.access(), a, -1, 0.0).is_err());
        (*a.cast::<UObject>()).state_frame = ptr::null_mut();
    }
}

#[test]
fn script_state_destination_and_turn_polls_complete_and_clear_acceleration() {
    let owner = owner("movement");
    let mut pawn: Box<APawn> = Box::new(unsafe { std::mem::zeroed() });
    let mut frame: Box<FStateFrame> = Box::new(unsafe { std::mem::zeroed() });
    let a = (&mut *pawn as *mut APawn).cast::<AActor>();
    unsafe {
        (*a.cast::<UObject>()).state_frame = (&mut *frame as *mut FStateFrame).cast();
        // Spider rotation completes without invoking a world service. A nonzero
        // velocity with unchanged location exercises the still-arrival branch.
        (*a).physics = 10;
        (*a).velocity.x = 1.0;
        pawn.destination.x = 1.0;
        for action in [generated::AI_PollMoveTo, generated::AI_PollStrafeTo] {
            frame.latent_action = action;
            (*a).acceleration.x = 5.0;
            poll(owner.access(), a, action, 0.25).unwrap();
            assert_eq!(frame.latent_action, 0, "arrival for action {action}");
            assert_eq!((*a).acceleration.x, 0.0);
        }
        frame.latent_action = generated::AI_PollTurnTo;
        poll(owner.access(), a, frame.latent_action, 0.25).unwrap();
        assert_eq!(frame.latent_action, 0);
        (*a.cast::<UObject>()).state_frame = ptr::null_mut();
    }
}
