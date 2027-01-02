use hp2_abi::engine::generated::{AActor, ALevelInfo, TArrayRaw, UEngine, ULevel, UObject};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, RuntimeResult},
};
use hp2_engine::EngineOwner;
#[path = "s5a_declared_natives/mod.rs"]
mod s5a_declared_natives;
use hp2_core::script_call::CallValue;
use s5a_declared_natives::{A, Caller, Ret, compiled, invoke};
use std::{path::PathBuf, ptr};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}
unsafe fn construct(access: CoreAccess<'_>, class: &str, outer: *mut UObject) -> *mut UObject {
    unsafe { access.construct_object(access.native_class(class).unwrap(), outer, 0, 0, ptr::null_mut()) }
        .unwrap()
}
unsafe fn set_array<T: Copy>(raw: *mut TArrayRaw, values: &[T]) {
    unsafe {
        array_storage::set(
            Hp2ArraySlots { data: &raw mut (*raw).data, num: &raw mut (*raw).num, max: &raw mut (*raw).max },
            values.len() as i32,
            size_of::<T>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        ptr::copy_nonoverlapping(values.as_ptr(), (*raw).data.cast(), values.len());
    }
}
#[test]
fn audio_natives_consume_real_script_arguments_and_preserve_no_device_semantics() {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("actor-audio-vm-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
    // SAFETY: This isolated test executes only its own constructed script fixtures.
    let owner = unsafe {
        EngineOwner::new_for_script_fixtures(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output,
            log_file: Some(std::fs::File::create(root.join("runtime.log")).unwrap()),
        })
    }
    .unwrap();
    let access = owner.access();
    unsafe {
        let engine = construct(access, "Engine.GameEngine", access.transient_package()).cast::<UEngine>();
        hp2_engine::engine_owner::init(access, ptr::NonNull::new(engine).unwrap()).unwrap();
        let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
        (*level).base.engine = engine.cast();
        let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
        let actor = construct(access, "Engine.Actor", level.cast()).cast::<AActor>();
        set_array(ptr::addr_of_mut!((*level).base.actors).cast(), &[info.cast::<AActor>(), actor]);
        for value in [info.cast::<AActor>(), actor] {
            (*value).x_level = level.cast();
            (*value).level = info.cast();
        }
        // A real sound record forces routing through Level.DemoRecDriver and
        // Level.Engine.Client, rather than only testing the null-sound exit.
        let sound = construct(access, "Engine.Sound", access.transient_package());
        (*info).set_b_begun_play(true);
        // The same family runs through interpreted bytecode (the marshalling bridge) and a compiled caller.
        for how in [Caller::Interpreted, Caller::Compiled] {
            let tag = format!("{how:?}");
            let run = |name: &str, args: &[A<'_>], ret: Ret| {
                invoke(access, how, actor.cast(), "Engine.Actor", name, args, ret)
                    .unwrap_or_else(|error| panic!("{tag} {name}: {error:?}"))
            };
            // Optional arguments retain actor defaults.
            let mut with_sound = vec![A::Object(sound)];
            with_sound.extend([A::Omit; 7]);
            let mut null_sound = vec![A::Object(ptr::null_mut())];
            null_sound.extend([A::Omit; 7]);
            for name in ["PlaySound", "PlayOwnedSound", "DemoPlaySound"] {
                run(name, &with_sound, Ret::Void);
                run(name, &null_sound, Ret::Void);
            }
            // FString constants own VM temporary storage; a pointer-sized receiver
            // corrupts this path even when the engine has no audio device.
            assert_eq!(
                run("PlayMusic", &[A::Str("music/theme.ogg"), A::Float(0.0)], Ret::Int).int,
                0,
                "{tag}: no device returns the source's invalid music handle"
            );
            run("StopMusic", &[A::Int(1), A::Float(0.0)], Ret::Void);
            run("StopAllMusic", &[A::Float(0.0)], Ret::Void);
            assert_eq!(
                run(
                    "ModifySound",
                    &[A::Byte(2), A::Float(1.0), A::Object(ptr::null_mut()), A::Omit],
                    Ret::Bool
                )
                .int,
                0,
                "{tag}: no device cannot report a modified channel"
            );
            run("StopSound", &[A::Object(ptr::null_mut()), A::Omit, A::Omit], Ret::Void);
            assert!(
                (*engine).audio.is_null(),
                "{tag}: script calls must not create an audio device implicitly"
            );
        }

        // Omitted optionals take the receiver's TransientSound defaults at their omission point (arg 1 -> slot 1;
        // arg 2 volume, arg 4 radius, arg 5 pitch/64 from AActor's opaque 652..664 region), for all three Play* natives.
        let transient = actor.cast::<u8>().add(652);
        transient.cast::<f32>().write_unaligned(0.75);
        transient.add(4).cast::<f32>().write_unaligned(1234.0);
        transient.add(8).cast::<f32>().write_unaligned(96.0);
        for name in ["PlaySound", "PlayOwnedSound", "DemoPlaySound"] {
            let mut presence = [false; 8];
            presence[0] = true;
            let (slot, volume, radius, pitch, flag) = compiled(
                access,
                actor.cast(),
                "Engine.Actor",
                name,
                &presence,
                &[],
                |call| call.set_object(CallValue::Argument(0), 0, sound).unwrap(),
                |call| {
                    (
                        call.byte(CallValue::Argument(1), 0).unwrap(),
                        call.float(CallValue::Argument(2), 0).unwrap(),
                        call.float(CallValue::Argument(4), 0).unwrap(),
                        call.float(CallValue::Argument(5), 0).unwrap(),
                        call.boolean(CallValue::Argument(3), 0).unwrap(),
                    )
                },
            )
            .unwrap();
            assert_eq!(
                (slot, volume, radius, pitch, flag),
                (1, 0.75, 1234.0, 96.0 / 64.0, false),
                "{name} omitted-optional defaults"
            );
        }
        // Supplied arguments are not replaced by the receiver defaults.
        let mut presence = [true; 8];
        presence[0] = true;
        let (slot, volume) = compiled(
            access,
            actor.cast(),
            "Engine.Actor",
            "PlaySound",
            &presence,
            &[],
            |call| {
                call.set_object(CallValue::Argument(0), 0, sound).unwrap();
                call.set_byte(CallValue::Argument(1), 0, 3).unwrap();
                call.set_float(CallValue::Argument(2), 0, 0.5).unwrap();
                call.set_boolean(CallValue::Argument(3), 0, true).unwrap();
                call.set_float(CallValue::Argument(4), 0, 10.0).unwrap();
                call.set_float(CallValue::Argument(5), 0, 2.0).unwrap();
                call.set_boolean(CallValue::Argument(6), 0, false).unwrap();
                call.set_boolean(CallValue::Argument(7), 0, true).unwrap();
            },
            |call| {
                (
                    call.byte(CallValue::Argument(1), 0).unwrap(),
                    call.float(CallValue::Argument(2), 0).unwrap(),
                )
            },
        )
        .unwrap();
        assert_eq!((slot, volume), (3, 0.5), "supplied PlaySound arguments are kept");
        assert!(
            (*engine).audio.is_null(),
            "default and explicit script calls must not create an audio device implicitly"
        );
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\nall_eight_audio_natives=ok\ninterpreted_bridge_and_compiled_callers=ok\nomitted_receiver_defaults=ok\nreal_sound_no_hearers_and_null_sound=ok\nFString_music_cleanup=ok\nno_device_results=ok\nshutdown=ok\n").unwrap();
}
