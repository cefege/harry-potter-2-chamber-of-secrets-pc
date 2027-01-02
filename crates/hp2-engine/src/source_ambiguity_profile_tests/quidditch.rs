//! Frozen state-local Quidditch Tick control-flow witnesses.
use std::{
    cell::{Cell, RefCell},
    ptr,
};

use hp2_abi::{
    FVector,
    engine::generated::{UFunction, UObject},
};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CompiledCallPhase, CoreAccess, RuntimeResult, VmObservation},
    rng_private,
};

use super::Fixture;

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static SAY: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static COMMENTATOR: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static COMMENT_OFFSET: Cell<usize> = const { Cell::new(0) };
    static TEAM_OFFSET: Cell<usize> = const { Cell::new(0) };
    static COUNTS: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
    static COMMENTS: RefCell<Vec<(u8, u8)>> = const { RefCell::new(Vec::new()) };
    static DRAWS: RefCell<Vec<(i32, i32, i32)>> = const { RefCell::new(Vec::new()) };
}

fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    match event {
        VmObservation::FunctionEnter { function, .. } if function == TARGET.get() => {
            let mut counts = COUNTS.get();
            counts[0] += 1;
            COUNTS.set(counts);
        }
        VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, function, .. }
            if function == TARGET.get() =>
        {
            let mut counts = COUNTS.get();
            counts[1] += 1;
            COUNTS.set(counts);
        }
        VmObservation::Rand { raw, bound, index, .. } => {
            DRAWS.with(|v| v.borrow_mut().push((raw, bound, index)))
        }
        _ => {}
    }
    Ok(())
}

// This observer does not consume the non-void callback. Its real muted body
// returns false without consuming RNG or playing sound.
unsafe fn comment(
    _: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    args: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    assert_eq!(object, COMMENTATOR.get());
    assert_eq!(function, SAY.get());
    let c = COMMENT_OFFSET.get();
    let t = TEAM_OFFSET.get();
    assert!(!args.is_null() && c < size && t < size);
    // SAFETY: the pre-observer borrows the reflected parameter prefix, and the
    // two checked offsets identify its byte-typed enum parameters.
    let pair = unsafe { (args.add(c).read(), args.add(t).read()) };
    COMMENTS.with(|v| v.borrow_mut().push(pair));
    Ok(ScriptPreCallDecision::Continue)
}

fn next(seed: u32) -> u32 {
    ((u64::from(seed) * 16807) % 2_147_483_647) as u32
}
fn seed_for(case: i32, inner: i32, bound: i32) -> u32 {
    (1..100_000)
        .find(|&s| {
            let first = next(s);
            let second = next(first);
            let third = next(second);
            second as i32 % 4 == case && third as i32 % bound == inner
        })
        .expect("a Park-Miller seed for the chosen switch path")
}

unsafe fn tick(f: &Fixture, director: *mut UObject, function: *mut UFunction) {
    COUNTS.set([0, 0]);
    let mut delta = 0.0_f32;
    // SAFETY: the receiver and exact state-local function are live, with a
    // reflected float parameter and the reference owner active for this call.
    unsafe { f.access().execute_event(director, function, (&raw mut delta).cast(), ptr::null_mut()) }
        .unwrap();
    assert_eq!(COUNTS.get(), [1, 0], "state-local Tick must execute in the VM");
}

#[test]
#[ignore = "requires frozen retail data and private artifacts"]
fn retail_quidditch_tick_original_cfg() {
    let f = Fixture::new("quidditch");
    // SAFETY: all objects and functions are allocated and retained by this
    // fixture's canonical reference owner for the duration of the test.
    unsafe {
        let director = f.make("HGame.QuidditchDirector");
        let snitch = f.make("HGame.Snitch");
        let seeker = f.make("HGame.Seeker");
        let harry = f.make("HGame.BroomHarry");
        let board = f.make("HGame.QuidScoreManager");
        let commentator = f.make("HGame.QuidditchCommentator");
        let function = f.function("HGame.QuidditchDirector.GamePlay.Tick");
        let say = f.function("HGame.QuidditchCommentator.SayComment");
        assert_eq!(f.parameter_offset(function, "DeltaTime", "FloatProperty"), 0);
        TARGET.set(function);
        SAY.set(say);
        COMMENTATOR.set(commentator);
        COMMENT_OFFSET.set(f.parameter_offset(say, "eComment", "ByteProperty"));
        TEAM_OFFSET.set(f.parameter_offset(say, "eTeam", "ByteProperty"));
        f.write(director, "Snitch", "ObjectProperty", snitch);
        f.write(director, "Seeker", "ObjectProperty", seeker);
        f.write(director, "harry", "ObjectProperty", harry);
        f.write(director, "ScoreBoard", "ObjectProperty", board);
        f.write(director, "PlayMechanic", "ByteProperty", 0u8);
        f.write(director, "fTimeToCheer", "FloatProperty", 10.0_f32);
        f.write(director, "Commentator", "ObjectProperty", ptr::null_mut::<UObject>());
        f.write(f.info.cast(), "TimeSeconds", "FloatProperty", 0.0_f32);
        f.set_flag(commentator, "bMute", true);
        f.access().set_vm_observer(Some(observe));
        let _comment_guard =
            f.access().install_script_pre_observer("quidditch-comment", &[say], comment).unwrap();

        // HGame.u export 2772, body SHA 1e4564d57f5f2813f28e5011c682d6307f1d7df5b797745d6a68be15fc7927ed:
        // the edges 0x8ae -> 0xd4f and 0xd4f -> 0xe0b make
        // maintenance independent of both preceding blocks.
        f.set_flag(director, "bSeekerJoinedPursuit", true);
        f.set_flag(snitch, "bHidden", true);
        tick(&f, director, function);
        assert!(!f.flag(director, "bSeekerJoinedPursuit"), "hidden snitch clears pursuit");
        f.set_flag(snitch, "bHidden", false);
        f.write(director, "Seeker", "ObjectProperty", ptr::null_mut::<UObject>());
        f.set_flag(director, "bSeekerJoinedPursuit", true);
        tick(&f, director, function);
        assert!(!f.flag(director, "bSeekerJoinedPursuit"), "absent seeker clears pursuit");
        f.write(director, "Seeker", "ObjectProperty", seeker);
        f.write(snitch, "Location", "StructProperty", FVector { x: 0.0, y: 0.0, z: 0.0 });
        f.write(seeker, "Location", "StructProperty", FVector { x: 500.0, y: 0.0, z: 0.0 });
        tick(&f, director, function);
        assert!(!f.flag(director, "bSeekerJoinedPursuit"), "500 is outside the strict join radius");
        f.write(seeker, "Location", "StructProperty", FVector { x: 499.0, y: 0.0, z: 0.0 });
        tick(&f, director, function);
        assert!(f.flag(director, "bSeekerJoinedPursuit"), "near seeker joins without commentator");
        f.write(seeker, "Location", "StructProperty", FVector { x: 1200.0, y: 0.0, z: 0.0 });
        tick(&f, director, function);
        assert!(f.flag(director, "bSeekerJoinedPursuit"), "1200 is inside the strict leave boundary");
        f.write(seeker, "Location", "StructProperty", FVector { x: 1201.0, y: 0.0, z: 0.0 });
        tick(&f, director, function);
        assert!(!f.flag(director, "bSeekerJoinedPursuit"), "distant seeker leaves");

        // Set Harry's X to zero, avoiding the preliminary FRand loop. Phase 2
        // short-circuits team selection, so draw 1 is cheer time, draw 2 the
        // outer Rand(4), and draw 3 the selected nested switch.
        f.write(harry, "Location", "StructProperty", FVector { x: 0.0, y: 0.0, z: 0.0 });
        f.write(director, "Commentator", "ObjectProperty", commentator);
        f.write(director, "fProgressPercent", "FloatProperty", 0.0_f32);
        f.set_flag(director, "bHasCrowds", false);
        for (outer, inner, bound) in [(2, 0, 2), (2, 1, 2), (3, 0, 4), (3, 1, 4), (3, 2, 4), (3, 3, 4)] {
            f.write(director, "ScorePhase", "IntProperty", 2i32);
            f.write(director, "GryffScore", "IntProperty", 0i32);
            f.write(director, "OpponentScore", "IntProperty", 0i32);
            f.write(director, "fTimeToCheer", "FloatProperty", -1.0_f32);
            COMMENTS.with(|v| v.borrow_mut().clear());
            DRAWS.with(|v| v.borrow_mut().clear());
            let seed = seed_for(outer, inner, bound);
            let first = next(seed);
            let second = next(first);
            let third = next(second);
            let fourth = next(third);
            rng_private::srand(seed);
            tick(&f, director, function);
            assert_eq!(
                DRAWS.with(|v| v.borrow().clone()),
                vec![(second as i32, 4, outer), (third as i32, bound, inner)],
                "outer {outer}, inner {inner}"
            );
            let expected_comment = if outer == 2 { 32 + inner } else { 39 + inner };
            assert_eq!(COMMENTS.with(|v| v.borrow().clone()), vec![(expected_comment as u8, 0)]);
            assert_eq!(f.read::<i32>(director, "OpponentScore", "IntProperty"), 10);
            assert_eq!(f.read::<i32>(board, "nOpponentScore", "IntProperty"), 10);
            assert_eq!(rng_private::rand(), fourth as i32, "no additional random draws");
        }
        // Case 3 with ScorePhase == 1 must not draw or call its inner switch.
        f.write(director, "ScorePhase", "IntProperty", 1i32);
        f.write(director, "GryffScore", "IntProperty", 20i32);
        f.write(director, "OpponentScore", "IntProperty", 0i32);
        f.write(director, "fTimeToCheer", "FloatProperty", -1.0_f32);
        COMMENTS.with(|v| v.borrow_mut().clear());
        DRAWS.with(|v| v.borrow_mut().clear());
        let seed = seed_for(3, 0, 4);
        let first = next(seed);
        let second = next(first);
        let third = next(second);
        rng_private::srand(seed);
        tick(&f, director, function);
        assert_eq!(DRAWS.with(|v| v.borrow().clone()), vec![(second as i32, 4, 3)]);
        assert!(COMMENTS.with(|v| v.borrow().is_empty()), "phase one suppresses case 3 comment");
        assert_eq!(f.read::<i32>(board, "nOpponentScore", "IntProperty"), 10);
        assert_eq!(rng_private::rand(), third as i32, "phase one does not draw inner Rand");
        f.access().set_vm_observer(None);
    }
}
