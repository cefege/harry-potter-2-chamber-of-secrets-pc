use super::*;
use crate::url_owner::UrlOwner;

#[test]
fn game_override_survives_unrelated_options_and_preserves_class_validation() {
    let owner = crate::render_owner::render_test_support::owner("load-game-options");
    let access = owner.access();
    let engine = crate::render_owner::render_test_support::construct(access, "Engine.GameEngine")
        .cast::<UGameEngine>();
    let defaults = UrlOwner::current_defaults(access).expect("canonical URL defaults");
    for (text, reject) in [
        ("Adv11aCorridor?game=Core.Object", true),
        ("Adv11aCorridor?game=Core.Object?foo=bar", true),
        ("Adv11aCorridor?foo=bar?GaMe=Core.Object?Name=Player", true),
        ("Adv11aCorridor?game=Engine.GameInfo?foo=bar", false),
    ] {
        let text: Vec<u32> = text.chars().map(u32::from).chain([0]).collect();
        let mut url = std::mem::MaybeUninit::<FURL>::uninit();
        // SAFETY: URL construction initializes every owned field before parsing.
        unsafe { UrlOwner::construct_default(access, &defaults, url.as_mut_ptr()) }.expect("construct URL");
        let mut url = unsafe { url.assume_init() };
        assert_eq!(
            unsafe { UrlOwner::parse_update(access, &defaults, &mut url, ptr::null_mut(), text.as_ptr(), 0) }
                .expect("parse ordinary travel URL"),
            1
        );
        let mut game_name = Vec::new();
        let ops = CoreOps {
            access,
            context: LoadMapContext {
                engine,
                url: &url,
                pending: Cell::new(ptr::null_mut()),
                travel_info: ptr::null(),
                error: ptr::null_mut(),
                package_map: Cell::new(ptr::null_mut()),
                map_parent: Cell::new(ptr::null_mut()),
                info: Cell::new(ptr::null_mut()),
                saved_hub: Cell::new(0),
                previous_tick: Cell::new(None),
                load_started: Cell::new(0),
                load_process_start: Cell::new(0),
                options: Cell::new(ptr::null_mut()),
                game_class_name: Cell::new(&mut game_name),
                init_error: Cell::new(ptr::null_mut()),
                listen_error: Cell::new(ptr::null_mut()),
                reordered_actors: Cell::new(ptr::null_mut()),
                actor_iterator: Cell::new(ptr::null_mut()),
                function_iterator: Cell::new(ptr::null_mut()),
                demo_file: Cell::new(ptr::null_mut()),
                demo_size: Cell::new(0),
                catch_error: Cell::new(ptr::null_mut()),
                filename: Cell::new(ptr::null_mut()),
            },
        };
        for index in 0..url.op.num as usize {
            ops.call(Op::ParseGame, index, 0).expect("parse GAME without erasing earlier options");
        }
        assert_ne!(
            ops.call(Op::GameName, 0, 0).expect("selected game"),
            0,
            "an unrelated option must not discard GAME"
        );
        let name = ops.call(Op::GameNamePointer, 0, 0).expect("selected class name");
        let class = ops.call(Op::LoadDefaultGame, name, 0);
        if reject {
            let error = class.expect_err("incompatible GAME class must still be rejected");
            assert!(
                error.to_string().starts_with("Loaded class is not a child of the requested base"),
                "{error}"
            );
        } else {
            assert_eq!(
                class.expect("valid explicit GAME class"),
                access.native_class("Engine.GameInfo").expect("GameInfo") as usize
            );
        }
        // SAFETY: no owner operation uses URL after all its paired allocations are destroyed.
        unsafe { UrlOwner::destroy(access, &mut url) }.expect("destroy URL");
    }
    owner.shutdown().expect("shut down game-options owner");
}
