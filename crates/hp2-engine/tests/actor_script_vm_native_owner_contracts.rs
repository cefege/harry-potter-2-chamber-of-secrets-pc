use hp2_abi::{
    FVector,
    engine::generated::{
        AActor, ALevelInfo, FFrame, FMeshAnimSeq, FMeshBone, FStateFrame, TArrayRaw, UAnimation, UFunction,
        ULevel, UMesh, UObject, USkeletalMesh, UStruct,
    },
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, RuntimeResult},
    name_owner::FindName,
};
use hp2_engine::EngineOwner;
use std::{path::PathBuf, ptr};
mod s4_declared_natives;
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
fn vector(x: f32, y: f32, z: f32) -> FVector {
    FVector { x, y, z }
}
fn name_arg(name: i32) -> Vec<u8> {
    let mut code = vec![0x21];
    code.extend(name.to_le_bytes());
    code
}
fn float_arg(value: f32) -> Vec<u8> {
    let mut code = vec![0x1e];
    code.extend(value.to_le_bytes());
    code
}
fn int_arg(value: i32) -> Vec<u8> {
    let mut code = vec![0x1d];
    code.extend(value.to_le_bytes());
    code
}
unsafe fn object_arg(object: *mut UObject) -> Vec<u8> {
    if object.is_null() {
        vec![0x2a]
    } else {
        let mut code = vec![0x20];
        code.extend(unsafe { (*object).index }.to_le_bytes());
        code
    }
}
unsafe fn call(
    access: CoreAccess<'_>,
    actor: *mut AActor,
    native: u32,
    mut code: Vec<u8>,
    mut result: [u128; 2],
) -> [u128; 2] {
    unsafe {
        let function =
            construct(access, "Core.Function", (*actor.cast::<UObject>()).class.cast()).cast::<UFunction>();
        code.push(0x16);
        set_array(ptr::addr_of_mut!((*function.cast::<UStruct>()).script).cast(), &code);
        let start = (*function.cast::<UStruct>()).script.data.cast::<u8>();
        let mut frame = FFrame {
            node: function.cast(),
            object: actor.cast(),
            code: start,
            locals: ptr::null_mut(),
            parent: ptr::null_mut(),
        };
        access
            .execute_vm_native_index(actor.cast(), native, &raw mut frame, result.as_mut_ptr().cast())
            .unwrap();
        assert_eq!(
            frame.code,
            start.add(code.len()),
            "native {native} consumes its arguments and terminator"
        );
        result
    }
}
unsafe fn invoke(access: CoreAccess<'_>, actor: *mut AActor, native: u32, code: Vec<u8>) -> [u128; 2] {
    unsafe { call(access, actor, native, code, [u128::MAX; 2]) }
}
/// Polls through the production latent owner, which is the only frame-free poll registry.
unsafe fn poll(access: CoreAccess<'_>, actor: *mut AActor, native: u32, seconds: f32) {
    unsafe { hp2_engine::latent_poll::poll(access, actor, native as i32, seconds).unwrap() }
}
fn word(result: [u128; 2]) -> u32 {
    result[0] as u32
}
unsafe fn sequence(access: CoreAccess<'_>, name: &str, group: &str, frames: i32, rate: f32) -> FMeshAnimSeq {
    let mut seq: FMeshAnimSeq = unsafe { std::mem::zeroed() };
    seq.name = access.intern_str(name, FindName::Add).unwrap().to_ne_bytes();
    seq.group = access.intern_str(group, FindName::Add).unwrap().to_ne_bytes();
    seq.num_frames = frames;
    seq.rate = rate;
    seq
}
unsafe fn new_channel(
    access: CoreAccess<'_>,
    actor: *mut AActor,
    bone: i32,
    transient: bool,
    protected: bool,
) -> *mut AActor {
    unsafe {
        let mut args = object_arg(access.native_class("Engine.Pawn").unwrap().cast());
        args.extend([0x24, 1]);
        args.extend(name_arg(bone));
        args.push(if transient { 0x27 } else { 0x28 });
        args.push(if protected { 0x27 } else { 0x28 });
        let result = invoke(access, actor, 265, args);
        result[0] as usize as *mut AActor
    }
}
// A real Core-owned, preloaded script subclass; no Engine.u or mocked loader.
unsafe fn author_anim_channel_class(access: CoreAccess<'_>) {
    unsafe {
        let parent = access.native_class("Engine.Pawn").unwrap();
        let outer = (*parent.cast::<UObject>()).outer.cast();
        let class = access
            .construct_object(
                access.native_class("Core.Class").unwrap(),
                outer,
                access.intern_str("AnimChannel", FindName::Add).unwrap(),
                0,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<hp2_abi::engine::generated::UClass>();
        (*class).super_field = parent.cast();
        (*class).properties_size = (*parent).properties_size;
        (*class).class_within = (*parent).class_within;
        (*class).class_constructor = (*parent).class_constructor;
        let defaults = ptr::addr_of!((*parent).defaults).read_unaligned();
        let bytes = std::slice::from_raw_parts(defaults.data.cast::<u8>(), defaults.num as usize);
        set_array(ptr::addr_of_mut!((*class).defaults), bytes);
        (*(*class).defaults.data.cast::<UObject>()).class = class.cast();
    }
}
#[test]
fn canonical_script_natives_drive_latent_actions_animation_channels_and_skeletal_pose_queries() {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("actor-script-vm-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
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
        s4_declared_natives::declare_all(access);
        let engine = construct(access, "Engine.GameEngine", access.transient_package())
            .cast::<hp2_abi::engine::generated::UEngine>();
        hp2_engine::engine_owner::init(access, ptr::NonNull::new(engine).unwrap()).unwrap();
        let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
        (*level).base.engine = engine.cast();
        (*level).model = construct(access, "Engine.Model", level.cast()).cast();
        let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
        let brush = construct(access, "Engine.Brush", level.cast()).cast::<AActor>();
        let actor = construct(access, "Engine.Actor", level.cast()).cast::<AActor>();
        let actors = [info.cast::<AActor>(), brush, actor];
        set_array(ptr::addr_of_mut!((*level).base.actors).cast(), &actors);
        for p in actors {
            (*p).x_level = level.cast();
            (*p).level = info.cast();
            (*p).region.zone = info.cast();
        }
        access.initialize_execution(actor.cast()).unwrap();
        let state = (*actor.cast::<UObject>()).state_frame.cast::<FStateFrame>();
        invoke(access, actor, 256, float_arg(0.375));
        assert_eq!((*state).latent_action, 384);
        assert_eq!((*actor).latent_float, 0.375);
        poll(access, actor, 384, 0.25);
        assert_eq!((*actor).latent_float, 0.125);
        assert_eq!((*state).latent_action, 384, "half-tick equality does not wake Sleep");
        poll(access, actor, 384, 0.125);
        assert_eq!((*state).latent_action, 0);
        (*actor).set_b_interpolating(true);
        invoke(access, actor, 301, vec![]);
        poll(access, actor, 302, 0.);
        assert_eq!((*state).latent_action, 302);
        (*actor).set_b_interpolating(false);
        poll(access, actor, 302, 0.);
        assert_eq!((*state).latent_action, 0);
        (*actor).location = vector(10., 20., 30.);
        (*actor).rotation.pitch = 100;
        (*actor).rotation.yaw = 200;
        (*actor).rotation.roll = 300;
        assert_eq!(word(invoke(access, actor, 268, name_arg(0))), 0);
        assert_eq!(word(invoke(access, actor, 269, int_arg(7))), 0);
        let pos = invoke(access, actor, 257, name_arg(0));
        assert_eq!(pos.as_ptr().cast::<FVector>().read_unaligned(), (*actor).location);
        let rot = invoke(access, actor, 328, name_arg(0));
        assert_eq!(rot.as_ptr().cast::<[i32; 3]>().read_unaligned(), [100, 200, 300]);
        assert_eq!(
            word(invoke(access, actor, 263, name_arg(0))),
            u32::MAX,
            "HasAnim without a mesh preserves the caller's result"
        );
        assert_eq!(word(invoke(access, actor, 293, name_arg(0))), 0);
        let mut no_channel = vec![0x2a, 0x24, 0];
        no_channel.extend(name_arg(0));
        no_channel.extend([0x0b, 0x0b]);
        assert_eq!(invoke(access, actor, 265, no_channel)[0] as usize, 0, "no mesh means no channel");
        let mesh = construct(access, "Engine.Mesh", access.transient_package()).cast::<UMesh>();
        let seq = sequence(access, "Run", "Locomotion", 8, 16.);
        set_array(ptr::addr_of_mut!((*mesh).anim_seqs).cast(), &[seq]);
        (*actor).mesh = mesh.cast();
        let run = i32::from_ne_bytes(seq.name);
        let group = i32::from_ne_bytes(seq.group);
        let mut args = name_arg(run);
        args.extend([0x0b; 4]);
        invoke(access, actor, 259, args);
        assert_eq!((*actor).anim_sequence, seq.name);
        assert_eq!((*actor).anim_rate, 2.);
        assert_eq!((*actor).anim_last, 0.875);
        assert!(!(*actor).b_anim_loop());
        assert_eq!(word(invoke(access, actor, 282, vec![0x0b])), 1);
        assert_eq!(word(invoke(access, actor, 293, name_arg(run))), group as u32);
        assert_eq!(word(invoke(access, actor, 263, name_arg(run))), 1);
        let absent = access.intern_str("Absent", FindName::Add).unwrap();
        assert_eq!(word(invoke(access, actor, 263, name_arg(absent))), 0);
        assert_eq!(word(invoke(access, actor, 293, name_arg(absent))), 0);
        let mut args = name_arg(run);
        args.extend(float_arg(0.5));
        args.extend([0x0b, 0x0b, 0x0b, 0x0b]);
        invoke(access, actor, 260, args);
        assert_eq!((*actor).anim_rate, 1.);
        assert!((*actor).b_anim_loop());
        (*actor).anim_frame = 0.25;
        invoke(access, actor, 261, vec![0x0b]);
        assert_eq!((*state).latent_action, 385);
        assert!(!(*actor).b_anim_loop());
        poll(access, actor, 385, 0.);
        assert_eq!((*state).latent_action, 385);
        (*actor).set_b_anim_finished(true);
        poll(access, actor, 385, 0.);
        assert_eq!((*state).latent_action, 0);
        let mut args = name_arg(run);
        args.extend(float_arg(0.5));
        invoke(access, actor, 294, args);
        assert_eq!((*actor).anim_rate, 0.);
        assert_eq!((*actor).tween_rate, 2.);
        assert!(!(*actor).b_anim_loop());
        // FName equality is case-insensitive, including the special Move root.
        let move_root = access.intern_str("mOvE", FindName::Add).unwrap();
        let mut args = name_arg(run);
        args.extend([0x0b, 0x0b, 0x0b]);
        args.extend(name_arg(move_root));
        invoke(access, actor, 259, args);
        assert!(
            (*actor).b_anim_move(),
            "Move root selection must use FName equality, not case-sensitive text"
        );
        let skeletal =
            construct(access, "Engine.SkeletalMesh", access.transient_package()).cast::<USkeletalMesh>();
        let root_name = access.intern_str("root", FindName::Add).unwrap();
        let child_name = access.intern_str("hand", FindName::Add).unwrap();
        let mut root_bone: FMeshBone = std::mem::zeroed();
        root_bone.name = root_name.to_ne_bytes();
        root_bone.bone_pos.place.quat = [0., 0., 0., 1.];
        root_bone.parent_index = 0;
        root_bone.num_children = 1;
        let mut child_bone = root_bone;
        child_bone.name = child_name.to_ne_bytes();
        child_bone.num_children = 0;
        child_bone.depth = 1;
        child_bone.bone_pos.place.pos = vector(5., 0., 0.);
        child_bone.bone_pos.place.quat =
            [0., 0., std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2];
        set_array(ptr::addr_of_mut!((*skeletal).ref_skeleton).cast(), &[root_bone, child_bone]);
        (*skeletal).scale = vector(1., 1., 1.);
        (*skeletal).origin = vector(0., 0., 0.);
        (*actor).draw_scale = 1.;
        (*actor).wideness = 128;
        (*actor).rotation.pitch = 0;
        (*actor).rotation.yaw = 0;
        (*actor).rotation.roll = 0;
        (*actor).set_b_anim_move(false);
        let animation =
            construct(access, "Engine.Animation", access.transient_package()).cast::<UAnimation>();
        set_array(ptr::addr_of_mut!((*animation).anim_seqs).cast(), &[seq]);
        (*skeletal).default_animation = animation.cast();
        (*actor).mesh = skeletal.cast();
        (*actor).skel_anim = ptr::null_mut();
        assert_eq!(
            word(invoke(access, actor, 263, name_arg(run))),
            1,
            "skeletal default animation is selected when no linked animation exists"
        );
        let linked = construct(access, "Engine.Animation", access.transient_package()).cast::<UAnimation>();
        let linked_seq = sequence(access, "LinkedRun", "LinkedGroup", 4, 12.);
        set_array(ptr::addr_of_mut!((*linked).anim_seqs).cast(), &[linked_seq]);
        (*actor).skel_anim = linked.cast();
        assert_eq!(
            word(invoke(access, actor, 263, name_arg(run))),
            0,
            "an explicit animation replaces rather than supplements the default"
        );
        assert_eq!(
            word(invoke(access, actor, 293, name_arg(i32::from_ne_bytes(linked_seq.name)))),
            i32::from_ne_bytes(linked_seq.group) as u32
        );
        assert_eq!(word(invoke(access, actor, 268, name_arg(child_name))), 1);
        assert_eq!(word(invoke(access, actor, 268, name_arg(absent))), u32::MAX);
        assert_eq!(word(invoke(access, actor, 269, int_arg(1))), child_name as u32);
        for index in [-1, 2] {
            assert_eq!(word(invoke(access, actor, 269, int_arg(index))), 0);
        }
        // Evaluate the real renderer's CPU skeletal pose, without a GPU backend.
        (*actor).anim_sequence = [0; 4];
        (*actor).anim_frame = 0.;
        (*actor).tween_alpha = 0.;
        let pos = invoke(access, actor, 257, name_arg(child_name));
        assert_eq!(pos.as_ptr().cast::<FVector>().read_unaligned(), vector(15., 20., 30.));
        let rot = invoke(access, actor, 328, name_arg(child_name));
        let angles = rot.as_ptr().cast::<[i32; 3]>().read_unaligned();
        assert_eq!(angles[0], 0);
        assert!(
            ((angles[1] & 65535) - 16384).abs() <= 1,
            "authored quarter-turn bone must not return the actor's zero rotation: {angles:?}"
        );
        // No script defaults are loaded in data-none: author an authority channel class.
        let channel_defaults =
            access.default_object(access.native_class("Engine.Pawn").unwrap()).unwrap().cast::<AActor>();
        (*channel_defaults).role = 4;
        let persistent = new_channel(access, actor, child_name, false, false);
        assert!(!persistent.is_null());
        let transient = new_channel(access, actor, child_name, true, false);
        assert!(!transient.is_null());
        let protected = new_channel(access, actor, child_name, true, true);
        assert!(!protected.is_null());
        assert_ne!(persistent, transient);
        assert_ne!(transient, protected);
        for channel in [persistent, transient, protected] {
            assert_eq!({ (*channel).owner }, actor.cast());
            (*channel).anim_sequence = linked_seq.name;
            (*channel).anim_rate = 1.;
            (*channel).anim_frame = 0.;
            (*channel).anim_last = 0.75;
        }
        assert_eq!(
            word(invoke(access, actor, 282, name_arg(child_name))),
            1,
            "bone IsAnimating sees an auxiliary channel"
        );
        access.initialize_execution(protected.cast()).unwrap();
        let channel_state = (*protected.cast::<UObject>()).state_frame.cast::<FStateFrame>();
        (*state).latent_action = 91;
        (*protected).set_b_anim_loop(true);
        invoke(access, actor, 261, name_arg(child_name));
        assert_eq!((*channel_state).latent_action, 385);
        assert_eq!((*state).latent_action, 91, "FinishAnim suspends its selected channel");
        (*protected).set_b_anim_finished(true);
        poll(access, protected, 385, 0.);
        assert_eq!((*channel_state).latent_action, 0);
        let mut args = name_arg(i32::from_ne_bytes(linked_seq.name));
        args.extend([0x0b; 5]);
        invoke(access, actor, 260, args);
        let aux = ptr::addr_of!((*actor).aux_anims).read_unaligned();
        let retained = std::slice::from_raw_parts(aux.data.cast::<*mut AActor>(), aux.num as usize);
        assert_eq!(retained, &[protected, persistent]);
        assert!((*transient).b_delete_me());
        assert_eq!((*persistent).anim_sequence, [0; 4]);
        assert_eq!((*protected).anim_sequence, linked_seq.name);
        // Root-specific playback creates transient channels, never reuses the persistent one.
        author_anim_channel_class(access);
        let mut args = name_arg(i32::from_ne_bytes(linked_seq.name));
        args.extend([0x0b, 0x0b, 0x0b]);
        args.extend(name_arg(child_name));
        invoke(access, actor, 259, args);
        let aux = ptr::addr_of!((*actor).aux_anims).read_unaligned();
        let rooted = aux.data.cast::<*mut AActor>().add((aux.num - 1) as usize).read_unaligned();
        assert_ne!(rooted, persistent, "root playback must not reuse a persistent channel");
        assert!(!(*persistent).b_delete_me());
        assert!((*rooted).b_anim_transient());
        let mut args = name_arg(i32::from_ne_bytes(linked_seq.name));
        args.extend([0x0b; 5]);
        invoke(access, actor, 260, args);
        let aux = ptr::addr_of!((*actor).aux_anims).read_unaligned();
        assert_eq!(
            std::slice::from_raw_parts(aux.data.cast::<*mut AActor>(), aux.num as usize),
            &[protected, persistent]
        );
        assert!((*rooted).b_delete_me(), "whole-skeleton replacement destroys its transient root channel");
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\nall_seventeen_actor_script_VM_natives=ok\nSleep_half_tick_boundary_and_poll_cursors=ok\nFinishInterpolation_and_FinishAnim_transitions=ok\nclassic_and_linked_skeletal_animation_selection=ok\nmissing_mesh_and_missing_sequence_results=ok\nFName_Move_root_case_insensitivity=ok\nreal_CPU_skeletal_bone_pose_and_index_bounds=ok\nauxiliary_channel_finish_and_replacement_lifetimes=ok\nshutdown=ok\n").unwrap();
}

#[test]
fn canonical_spawn_keeps_tags_separate_from_unique_object_names() {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("actor-spawn-tag-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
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
        // Spawn is frame-free: the bridge needs its reflected declaration, shaped as retail Engine.Actor.Spawn.
        s4_declared_natives::declare(access, &s4_declared_natives::SPAWN);
        let engine = construct(access, "Engine.GameEngine", access.transient_package())
            .cast::<hp2_abi::engine::generated::UEngine>();
        hp2_engine::engine_owner::init(access, ptr::NonNull::new(engine).unwrap()).unwrap();
        let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
        (*level).base.engine = engine.cast();
        (*level).model = construct(access, "Engine.Model", level.cast()).cast();
        let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
        let receiver = construct(access, "Engine.Actor", level.cast()).cast::<AActor>();
        let actors = [info.cast::<AActor>(), receiver];
        set_array(ptr::addr_of_mut!((*level).base.actors).cast(), &actors);
        for actor in actors {
            (*actor).x_level = level.cast();
            (*actor).level = info.cast();
            (*actor).region.zone = info.cast();
        }
        let class = access.native_class("Engine.Actor").unwrap();
        // This data-none fixture authors the authority default normally loaded from Engine.u.
        (*(*class).defaults.data.cast::<AActor>()).role = 4;
        let shared_tag = access.intern_str("SharedSpawnTag", FindName::Add).unwrap();
        let mut spawned = [ptr::null_mut::<AActor>(); 3];
        for (slot, tag) in spawned.iter_mut().zip([shared_tag, shared_tag, 0]) {
            let mut arguments = object_arg(class.cast());
            arguments.extend(object_arg(ptr::null_mut()));
            arguments.extend(name_arg(tag));
            arguments.extend([0x0b, 0x0b]);
            *slot = invoke(access, receiver, 278, arguments)[0] as usize as *mut AActor;
            assert!(!slot.is_null());
            assert_eq!(
                i32::from_ne_bytes((**slot).tag),
                tag,
                "SpawnTag belongs to Actor.Tag, including None"
            );
        }
        assert_ne!(spawned[0], spawned[1], "a shared tag must not replace the first actor");
        let first_name = (*spawned[0].cast::<UObject>()).name;
        let second_name = (*spawned[1].cast::<UObject>()).name;
        assert_ne!(first_name, second_name, "spawned objects retain distinct automatic names");
        assert_ne!(i32::from_ne_bytes(first_name), shared_tag);
        assert_ne!(i32::from_ne_bytes(second_name), shared_tag);
    }
    owner.shutdown().unwrap();
}

/// A fresh actor world with the S4 declarations authored, shared by the both-caller contracts.
unsafe fn declared_world(access: CoreAccess<'_>) -> *mut AActor {
    unsafe {
        s4_declared_natives::declare_all(access);
        let engine = construct(access, "Engine.GameEngine", access.transient_package())
            .cast::<hp2_abi::engine::generated::UEngine>();
        hp2_engine::engine_owner::init(access, ptr::NonNull::new(engine).unwrap()).unwrap();
        let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
        (*level).base.engine = engine.cast();
        (*level).model = construct(access, "Engine.Model", level.cast()).cast();
        let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
        let actor = construct(access, "Engine.Actor", level.cast()).cast::<AActor>();
        let actors = [info.cast::<AActor>(), actor];
        set_array(ptr::addr_of_mut!((*level).base.actors).cast(), &actors);
        for p in actors {
            (*p).x_level = level.cast();
            (*p).level = info.cast();
            (*p).region.zone = info.cast();
        }
        access.initialize_execution(actor.cast()).unwrap();
        actor
    }
}

#[test]
fn interpreted_and_compiled_callers_agree_on_actor_latent_starters_and_omitted_optionals() {
    use hp2_core::script_call::CallValue;
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
        .join(format!("actor-script-both-callers-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(root.join("System/Default.ini"), "").unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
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
        let actor = declared_world(access);
        let object = actor.cast::<UObject>();
        let state = (*object).state_frame.cast::<FStateFrame>();
        let engine_class = access.native_class("Engine.Actor").unwrap();
        for index in [256, 261, 301, 265, 259, 260, 294, 282, 293, 263, 268, 269, 257, 328] {
            assert!(
                hp2_engine::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS
                    .iter()
                    .flat_map(|catalog| catalog.iter())
                    .any(|spec| spec.native_index == Some(index) && spec.class_name == "Engine.Actor"),
                "native {index} must be frame-free"
            );
        }
        let _ = engine_class;

        // ---- Latent starters: both callers suspend the same action, and the shared poll resumes it.
        for caller in ["interpreted bridge", "compiled caller"] {
            (*state).latent_action = 0;
            (*actor).latent_float = 0.;
            if caller == "interpreted bridge" {
                invoke(access, actor, 256, float_arg(0.375));
            } else {
                s4_declared_natives::compiled(
                    access,
                    object,
                    256,
                    &[true],
                    &[],
                    |call| call.set_float(CallValue::Argument(0), 0, 0.375).unwrap(),
                    |_| (),
                )
                .unwrap();
            }
            assert_eq!((*state).latent_action, 384, "{caller}: Sleep suspends");
            assert_eq!((*actor).latent_float, 0.375, "{caller}: Sleep seconds");
            poll(access, actor, 384, 0.25);
            assert_eq!((*actor).latent_float, 0.125, "{caller}");
            assert_eq!((*state).latent_action, 384, "{caller}: half-tick equality does not wake Sleep");
            poll(access, actor, 384, 0.125);
            assert_eq!((*state).latent_action, 0, "{caller}: Sleep resumes after its poll");
            (*actor).set_b_interpolating(true);
            if caller == "interpreted bridge" {
                invoke(access, actor, 301, vec![]);
            } else {
                s4_declared_natives::compiled(access, object, 301, &[], &[], |_| (), |_| ()).unwrap();
            }
            assert_eq!((*state).latent_action, 302, "{caller}: FinishInterpolation suspends");
            (*actor).set_b_interpolating(false);
            poll(access, actor, 302, 0.);
            assert_eq!((*state).latent_action, 0, "{caller}: FinishInterpolation resumes");
        }

        // ---- Omitted optional arguments: PlayAnim/LoopAnim from identical initial animation state.
        let mesh = construct(access, "Engine.Mesh", access.transient_package()).cast::<UMesh>();
        let seq = sequence(access, "Run", "Locomotion", 8, 16.);
        set_array(ptr::addr_of_mut!((*mesh).anim_seqs).cast(), &[seq]);
        (*actor).mesh = mesh.cast();
        let run = i32::from_ne_bytes(seq.name);
        let move_root = access.intern_str("mOvE", FindName::Add).unwrap();
        let observe = || {
            (
                (*actor).anim_sequence,
                (*actor).anim_rate.to_bits(),
                (*actor).anim_last.to_bits(),
                (*actor).tween_rate.to_bits(),
                (*actor).b_anim_loop(),
                (*actor).b_anim_move(),
            )
        };
        let reset = || {
            (*actor).anim_sequence = [0; 4];
            (*actor).anim_rate = 0.;
            (*actor).anim_last = 0.;
            (*actor).tween_rate = 0.;
            (*actor).set_b_anim_loop(false);
            (*actor).set_b_anim_move(false);
            (*actor).anim_frame = 0.;
        };
        // (arguments as bytecode, presence, setter) per case; None means the caller omitted it.
        struct Case {
            bytecode: Vec<u8>,
            presence: Vec<bool>,
            rate: Option<f32>,
            tween: Option<f32>,
            bone: Option<i32>,
        }
        for (native, label) in [(259_u32, "PlayAnim"), (260, "LoopAnim")] {
            let trailing = if native == 259 { 4 } else { 5 };
            let cases = [
                Case {
                    bytecode: [name_arg(run), vec![0x0b; trailing]].concat(),
                    presence: vec![true, false, false, false, false, false][..trailing + 1].to_vec(),
                    rate: None,
                    tween: None,
                    bone: None,
                },
                Case {
                    bytecode: [name_arg(run), float_arg(0.5), vec![0x0b; trailing - 1]].concat(),
                    presence: [vec![true, true], vec![false; trailing - 1]].concat(),
                    rate: Some(0.5),
                    tween: None,
                    bone: None,
                },
                Case {
                    bytecode: [name_arg(run), float_arg(1.), float_arg(0.25), vec![0x0b; trailing - 2]]
                        .concat(),
                    presence: [vec![true, true, true], vec![false; trailing - 2]].concat(),
                    rate: Some(1.),
                    tween: Some(0.25),
                    bone: None,
                },
            ];
            for (position, case) in cases.iter().enumerate() {
                reset();
                invoke(access, actor, native, case.bytecode.clone());
                let interpreted = observe();
                reset();
                s4_declared_natives::compiled(
                    access,
                    object,
                    native as u16,
                    &case.presence,
                    &[],
                    |call| {
                        call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap();
                        if let Some(rate) = case.rate {
                            call.set_float(CallValue::Argument(1), 0, rate).unwrap();
                        }
                        if let Some(tween) = case.tween {
                            call.set_float(CallValue::Argument(2), 0, tween).unwrap();
                        }
                        if let Some(bone) = case.bone {
                            call.set_name(CallValue::Argument(trailing), 0, bone.to_ne_bytes()).unwrap();
                        }
                    },
                    |_| (),
                )
                .unwrap();
                assert_eq!(
                    observe(),
                    interpreted,
                    "{label} case {position}: compiled caller equals interpreted bridge"
                );
                assert_eq!((*actor).anim_sequence, seq.name, "{label} case {position}");
                assert_eq!((*actor).b_anim_loop(), native == 260, "{label} case {position}");
                // The omitted Rate is the constant 1.0 against the 16 fps/8 frame sequence.
                assert_eq!(
                    f32::from_bits(interpreted.1),
                    case.rate.unwrap_or(1.) * 2.,
                    "{label} case {position}: omitted Rate is 1.0"
                );
            }
        }
        // A supplied RootBone with an omitted type reaches the Move-root comparison by FName equality in both callers.
        for caller in ["interpreted bridge", "compiled caller"] {
            reset();
            if caller == "interpreted bridge" {
                let mut args = name_arg(run);
                args.extend([0x0b, 0x0b, 0x0b]);
                args.extend(name_arg(move_root));
                invoke(access, actor, 259, args);
            } else {
                s4_declared_natives::compiled(
                    access,
                    object,
                    259,
                    &[true, false, false, false, true],
                    &[],
                    |call| {
                        call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap();
                        call.set_name(CallValue::Argument(4), 0, move_root.to_ne_bytes()).unwrap();
                    },
                    |_| (),
                )
                .unwrap();
            }
            assert!((*actor).b_anim_move(), "{caller}: supplied RootBone selects the Move root");
        }
        // TweenAnim, IsAnimating, GetAnimGroup and HasAnim results through both callers.
        reset();
        let mut args = name_arg(run);
        args.extend(float_arg(0.5));
        invoke(access, actor, 294, args);
        let interpreted = observe();
        reset();
        s4_declared_natives::compiled(
            access,
            object,
            294,
            &[true, true],
            &[],
            |call| {
                call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap();
                call.set_float(CallValue::Argument(1), 0, 0.5).unwrap();
            },
            |_| (),
        )
        .unwrap();
        assert_eq!(observe(), interpreted, "TweenAnim");
        assert_eq!(f32::from_bits(interpreted.3), 2.);
        let group = i32::from_ne_bytes(seq.group);
        assert_eq!(word(invoke(access, actor, 293, name_arg(run))), group as u32);
        assert_eq!(
            s4_declared_natives::compiled(
                access,
                object,
                293,
                &[true],
                &[],
                |call| call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap(),
                |call| call.name(CallValue::Return, 0).unwrap()
            )
            .unwrap(),
            group.to_ne_bytes()
        );
        assert_eq!(word(invoke(access, actor, 263, name_arg(run))), 1);
        assert!(
            s4_declared_natives::compiled(
                access,
                object,
                263,
                &[true],
                &[],
                |call| call.set_name(CallValue::Argument(0), 0, run.to_ne_bytes()).unwrap(),
                |call| call.boolean(CallValue::Return, 0).unwrap()
            )
            .unwrap()
        );
        assert_eq!(word(invoke(access, actor, 282, vec![0x0b])), 1);
        assert!(
            s4_declared_natives::compiled(
                access,
                object,
                282,
                &[false],
                &[],
                |_| (),
                |call| call.boolean(CallValue::Return, 0).unwrap()
            )
            .unwrap(),
            "IsAnimating with an omitted RootBone"
        );
        // HasAnim without a mesh preserves the caller's result in both callers; GetAnimGroup writes the zero name.
        (*actor).mesh = ptr::null_mut();
        assert_eq!(
            word(invoke(access, actor, 263, name_arg(0))),
            u32::MAX,
            "interpreted HasAnim without a mesh preserves the result"
        );
        let preserved = s4_declared_natives::compiled(
            access,
            object,
            263,
            &[true],
            &[],
            |call| {
                call.value_address(CallValue::Return, 0)
                    .unwrap()
                    .address
                    .cast::<u32>()
                    .write_unaligned(u32::MAX);
            },
            |call| call.value_address(CallValue::Return, 0).unwrap().address.cast::<u32>().read_unaligned(),
        )
        .unwrap();
        assert_eq!(preserved, u32::MAX, "compiled HasAnim without a mesh preserves the result");
        assert_eq!(word(invoke(access, actor, 293, name_arg(0))), 0);
        assert_eq!(
            s4_declared_natives::compiled(
                access,
                object,
                293,
                &[true],
                &[],
                |_| (),
                |call| call.name(CallValue::Return, 0).unwrap()
            )
            .unwrap(),
            [0; 4]
        );
        // Bone queries without a mesh fall back to the actor's own location/rotation in both callers.
        (*actor).location = vector(10., 20., 30.);
        (*actor).rotation.pitch = 100;
        (*actor).rotation.yaw = 200;
        (*actor).rotation.roll = 300;
        let compiled_position = s4_declared_natives::compiled(
            access,
            object,
            257,
            &[true],
            &[],
            |_| (),
            |call| call.vector(CallValue::Return, 0).unwrap(),
        )
        .unwrap();
        assert_eq!(compiled_position, (*actor).location);
        let compiled_rotation = s4_declared_natives::compiled(
            access,
            object,
            328,
            &[true],
            &[],
            |_| (),
            |call| {
                call.value_address(CallValue::Return, 0).unwrap().address.cast::<[i32; 3]>().read_unaligned()
            },
        )
        .unwrap();
        assert_eq!(compiled_rotation, [100, 200, 300]);
        assert_eq!(
            s4_declared_natives::compiled(
                access,
                object,
                268,
                &[true],
                &[],
                |_| (),
                |call| call.int(CallValue::Return, 0).unwrap()
            )
            .unwrap(),
            0
        );
        assert_eq!(
            s4_declared_natives::compiled(
                access,
                object,
                269,
                &[true],
                &[],
                |call| call.set_int(CallValue::Argument(0), 0, 7).unwrap(),
                |call| call.name(CallValue::Return, 0).unwrap()
            )
            .unwrap(),
            [0; 4]
        );
    }
    owner.shutdown().unwrap();
    std::fs::write(root.join("report.txt"), "data_profile=data-none\nlatent_starters_resume_after_poll_two_callers=ok\nPlayAnim_LoopAnim_omitted_optionals_two_callers=ok\nresults_and_no_mesh_preservation_two_callers=ok\nshutdown=ok\n").unwrap();
}
