use super::*;
use hp2_abi::engine::generated::{APlayerPawn, UClient};
use hp2_core::array_storage::{self, Hp2ArraySlots};

#[test]
fn load_failure_progress_copies_only_localized_title_and_error() {
    let owner = crate::render_owner::render_test_support::owner("load-failure-progress");
    let access = owner.access();
    let make = |name, outer| unsafe {
        access
            .construct_object(
                access.native_class(name).expect("native class"),
                outer,
                0,
                0x4000,
                ptr::null_mut(),
            )
            .expect("construct canonical progress graph")
    };
    let engine = make("Engine.GameEngine", access.transient_package()).cast::<UGameEngine>();
    let client = make("SDLDrv.SDLClient", engine.cast()).cast::<UClient>();
    let viewport = make("SDLDrv.SDLViewport", client.cast()).cast::<UViewport>();
    let pawn =
        crate::render_owner::render_test_support::construct(access, "HGame.harry").cast::<APlayerPawn>();
    let info = make("Engine.LevelInfo", access.transient_package()).cast::<ALevelInfo>();
    // SAFETY: these are live, canonical, correctly sized Engine records owned by this fixture.
    unsafe {
        (*engine).client = client.cast();
        (*viewport).actor = pawn.cast();
        (*pawn.cast::<AActor>()).level = info.cast();
        (*info).time_seconds = 17.0;
        let views = ptr::addr_of_mut!((*client).viewports).cast::<TArrayRaw>();
        let slots = Hp2ArraySlots {
            data: ptr::addr_of_mut!((*views).data),
            num: ptr::addr_of_mut!((*views).num),
            max: ptr::addr_of_mut!((*views).max),
        };
        array_storage::add_zeroed(
            slots,
            1,
            std::mem::size_of::<*mut UViewport>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .expect("allocate real viewport array");
        (*views).data.cast::<*mut UViewport>().write(viewport);
    }
    let mut expected_title = access
        .localize_text(
            hp2_core::lit!("Errors"),
            hp2_core::lit!("UrlFailed"),
            Some(hp2_core::lit!("Core")),
            None,
            false,
        )
        .expect("localize real load failure title");
    expected_title.push(0);
    let mut error = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
    for message in ["Package name index out of range", "déchargement \u{1d11e}"] {
        let expected_error: Vec<u32> = message.chars().map(u32::from).chain([0]).collect();
        // SAFETY: error is an initialized, separately owned FString, never a destination message.
        unsafe { access.assign_fstring(&mut error, &expected_error) }.expect("assign load failure");
        let ops = CoreOps {
            access,
            context: LoadMapContext {
                engine,
                url: ptr::null(),
                pending: Cell::new(ptr::null_mut()),
                travel_info: ptr::null(),
                error: &mut error,
                package_map: Cell::new(ptr::null_mut()),
                map_parent: Cell::new(ptr::null_mut()),
                info: Cell::new(ptr::null_mut()),
                saved_hub: Cell::new(0),
                previous_tick: Cell::new(None),
                load_started: Cell::new(0),
                load_process_start: Cell::new(0),
                options: Cell::new(ptr::null_mut()),
                game_class_name: Cell::new(ptr::null_mut()),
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
        ops.call(Op::Progress, 0, 0).expect("publish real load failure progress");
        // SAFETY: Progress assigns both canonical FString fields and the pawn's deadline.
        unsafe {
            let messages = ptr::addr_of!((*pawn).progress_message).cast::<TArrayRaw>();
            assert_eq!(
                string_units(&messages.read_unaligned()),
                expected_title,
                "title must not contain adjacent heap data"
            );
            assert_eq!(
                string_units(&messages.add(1).read_unaligned()),
                expected_error,
                "preserve exact UTF-32 failure text"
            );
            assert_eq!(ptr::addr_of!((*pawn).progress_time_out).read_unaligned(), 23.0);
            assert_eq!((*viewport).actor, pawn.cast(), "failure progress must preserve the current receiver");
        }
    }
    let mut cancelled_title = access
        .localize_text(
            hp2_core::lit!("Progress"),
            hp2_core::lit!("CancelledConnect"),
            Some(hp2_core::lit!("Engine")),
            None,
            false,
        )
        .expect("localize real cancellation title");
    cancelled_title.push(0);
    let mut output_messages = Vec::new();
    let mut output = |message: &[u32]| {
        output_messages.push(message.to_vec());
        Ok(())
    };
    // SAFETY: the pending object and engine are canonical; CANCEL owns pending destruction.
    unsafe {
        (*engine).g_pending_level = make("Engine.NetPendingLevel", engine.cast()).cast();
        assert!(
            crate::game_exec_owner::exec(access, engine, hp2_core::lit!("CANCEL").as_ptr(), &mut output)
                .expect("cancel actual pending connection")
        );
        let messages = ptr::addr_of!((*pawn).progress_message).cast::<TArrayRaw>();
        assert_eq!(
            string_units(&messages.read_unaligned()),
            cancelled_title,
            "cancellation title must not read adjacent heap data"
        );
        assert!(
            string_units(&messages.add(1).read_unaligned()).is_empty(),
            "CANCEL must clear the previous load error"
        );
        assert_eq!(ptr::addr_of!((*pawn).progress_time_out).read_unaligned(), 19.0);
        assert!((*engine).g_pending_level.is_null(), "CANCEL must release the pending connection");
        assert_eq!((*viewport).actor, pawn.cast(), "cancellation must preserve the current receiver");
    }
    // SAFETY: error remains independently owned; the pawn messages are distinct copies.
    unsafe { access.destroy_owned_fstring(&mut error) }.expect("destroy local error");
    owner.shutdown().expect("shut down progress owner");
}
