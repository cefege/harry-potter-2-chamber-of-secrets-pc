use hp2_abi::render_scene::{FBspNode, FBspSurf, FVert};
use hp2_abi::{
    FPlane, FVector,
    engine::generated::{
        self, AActor, ADecal, ALevelInfo, FRotator, TArrayRaw, UClient, UEngine,
        UGameEngine, ULevel, UModel, UObject, UTexture,
    },
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult},
};
use hp2_engine::EngineOwner;
#[path = "s5a_declared_natives/mod.rs"]
mod s5a_declared_natives;
use s5a_declared_natives::{invoke, Caller, Ret, A};
use std::{ffi::c_void, mem::size_of, path::PathBuf, ptr};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

unsafe fn construct(access: CoreAccess<'_>, class: &str, outer: *mut UObject) -> *mut UObject {
    unsafe {
        access.construct_object(
            access.native_class(class).unwrap(),
            outer,
            0,
            0,
            ptr::null_mut(),
        )
    }
    .unwrap_or_else(|error| panic!("construct {class}: {error:?}"))
}

unsafe fn set_array<T: Copy>(array: *mut TArrayRaw, values: &[T]) {
    unsafe {
        let slots = Hp2ArraySlots {
            data: ptr::addr_of_mut!((*array).data),
            num: ptr::addr_of_mut!((*array).num),
            max: ptr::addr_of_mut!((*array).max),
        };
        array_storage::set(
            slots,
            values.len() as i32,
            size_of::<T>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .unwrap();
        if !values.is_empty() {
            ptr::copy_nonoverlapping(values.as_ptr(), (*array).data.cast(), values.len());
        }
    }
}

fn options(root: &std::path::Path) -> CoreOptions {
    CoreOptions {
        content_profile: None,
        data_root: root.to_path_buf(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: Some(std::fs::File::create(root.join("decal-runtime.log")).unwrap()),
    }
}

fn vec3(x: f32, y: f32, z: f32) -> FVector {
    FVector { x, y, z }
}

#[test]
fn actual_bsp_attach_clips_to_boundary_and_detach_preserves_unowned_surface_decals() {
    let artifacts =
        PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifact directory"));
    let root = artifacts.join(format!("decal-vm-native-{}", std::process::id()));
    std::fs::create_dir_all(root.join("System")).unwrap();
    std::fs::write(
        root.join("System/Default.ini"),
        "[Engine.Engine]\nCanvas=Engine.Canvas\nInput=Engine.Input\n",
    )
    .unwrap();
    std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
    // SAFETY: This isolated test executes only its own constructed script fixtures.
    let owner = unsafe { EngineOwner::new_for_script_fixtures(options(&root)) }.unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..access.process_mode()
    });

    unsafe {
        let engine = construct(access, "Engine.GameEngine", access.transient_package())
            .cast::<UGameEngine>();
        hp2_engine::engine_owner::init(
            access,
            ptr::NonNull::new(engine.cast::<UEngine>()).unwrap(),
        )
        .unwrap();
        let level = construct(access, "Engine.Level", access.transient_package()).cast::<ULevel>();
        ptr::addr_of_mut!((*level).base.engine).write_unaligned(engine.cast::<UEngine>().cast());
        let info = construct(access, "Engine.LevelInfo", level.cast()).cast::<ALevelInfo>();
        (*info.cast::<AActor>()).x_level = level.cast();
        (*info.cast::<AActor>()).level = info.cast();
        // Actor events are admitted only once the level has begun play.
        (*info).set_b_begun_play(true);
        (*engine).g_level = level.cast();

        let client = construct(access, "SDLDrv.SDLClient", engine.cast()).cast::<UClient>();
        (*client).set_decals(true);
        (*engine.cast::<UEngine>()).client = client.cast();

        let model = construct(access, "Engine.Model", level.cast()).cast::<UModel>();
        (*level).model = model.cast();
        let decal_texture =
            construct(access, "Engine.Texture", access.transient_package()).cast::<UTexture>();
        let surface_texture =
            construct(access, "Engine.Texture", access.transient_package()).cast::<UTexture>();
        let unrelated_texture =
            construct(access, "Engine.Texture", access.transient_package()).cast::<UTexture>();
        ptr::addr_of_mut!((*decal_texture).base.u_size).write_unaligned(16);
        ptr::addr_of_mut!((*surface_texture).base.u_size).write_unaligned(64);
        ptr::addr_of_mut!((*unrelated_texture).base.u_size).write_unaligned(24);

        let decal = construct(access, "Engine.Decal", level.cast()).cast::<ADecal>();
        (*decal.cast::<AActor>()).level = info.cast();
        (*decal.cast::<AActor>()).x_level = level.cast();
        (*decal.cast::<AActor>()).texture = decal_texture.cast();
        (*decal.cast::<AActor>()).location = vec3(20.0, 0.0, 0.0);
        (*decal.cast::<AActor>()).rotation = FRotator {
            pitch: 0,
            yaw: 0,
            roll: 0,
        };
        (*decal.cast::<AActor>()).draw_scale = 1.0;

        let unrelated = construct(access, "Engine.Decal", level.cast()).cast::<ADecal>();
        (*unrelated.cast::<AActor>()).texture = unrelated_texture.cast();
        let existing = generated::FDecal {
            vertices: [vec3(0.0, 0.0, 0.0); 4],
            actor: unrelated.cast(),
            nodes: TArrayRaw {
                data: ptr::null_mut(),
                num: 0,
                max: 0,
            },
        };
        let mut surface: FBspSurf = std::mem::zeroed();
        surface.texture = surface_texture.cast();
        surface.p_base = 0;
        surface.v_normal = 0;
        set_array(ptr::addr_of_mut!(surface.nodes).cast(), &[0_i32]);
        set_array(ptr::addr_of_mut!(surface.decals).cast(), &[existing]);

        let points = [
            vec3(10.0, -8.0, -8.0),
            vec3(10.0, 8.0, -8.0),
            vec3(10.0, 8.0, 8.0),
            vec3(10.0, -8.0, 8.0),
        ];
        let vectors = [vec3(1.0, 0.0, 0.0)];
        let verts = [0, 1, 2, 3].map(|p_vertex| FVert {
            p_vertex,
            i_side: 0,
        });
        let mut node: FBspNode = std::mem::zeroed();
        node.plane = FPlane {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 10.0,
        };
        node.i_vert_pool = 0;
        node.i_surf = 0;
        node.i_back = -1;
        node.i_front = -1;
        node.i_plane = -1;
        node.i_collision_bound = -1;
        node.i_render_bound = -1;
        node.num_vertices = 4;
        set_array(ptr::addr_of_mut!((*model).points).cast(), &points);
        set_array(ptr::addr_of_mut!((*model).vectors).cast(), &vectors);
        set_array(ptr::addr_of_mut!((*model).verts).cast(), &verts);
        set_array(ptr::addr_of_mut!((*model).nodes).cast(), &[node]);
        set_array(ptr::addr_of_mut!((*model).surfs).cast(), &[surface]);
        (*model.cast::<hp2_abi::engine::generated::UPrimitive>())
            .bounding_box
            .is_valid = 1;
        (*model).root_outside = 1;

        let attach = |how: Caller, decal: *mut ADecal, args: &[A<'_>]| invoke(access, how, decal.cast(), "Engine.Decal", "AttachDecal", args, Ret::Object)
            .unwrap_or_else(|error| panic!("{how:?} AttachDecal: {error:?}")).object;
        let detach = |how: Caller, decal: *mut ADecal| { invoke(access, how, decal.cast(), "Engine.Decal", "DetachDecal", &[], Ret::Void)
            .unwrap_or_else(|error| panic!("{how:?} DetachDecal: {error:?}")); };
        // The same scenario runs through interpreted bytecode (the marshalling bridge) and a compiled
        // caller; each pass leaves the surface holding only the unrelated decal.
        for how in [Caller::Interpreted, Caller::Compiled] {
        let tag = format!("{how:?}");
        (*decal.cast::<AActor>()).location = vec3(20.0, 0.0, 0.0);
        // Omitted optional FVector is decoded as zero, causing the real canonical
        // VRand callback; the result is the BSP surface's texture, not the decal's.
        let result = attach(how, decal, &[A::Float(20.0), A::Omit]);
        assert_eq!(
            result as *mut c_void,
            surface_texture.cast(),
            "{tag}: successful AttachDecal returns the hit BSP texture"
        );
        assert_eq!(
            ptr::addr_of!((*decal).multi_decal_level).read_unaligned(),
            0
        );
        let surfs = ptr::addr_of!((*model).surfs)
            .cast::<TArrayRaw>()
            .read_unaligned();
        let surface = &*surfs.data.cast::<FBspSurf>();
        assert_eq!(
            surface.decals.array_num, 2,
            "{tag}: the unrelated pre-existing decal remains beside the new decal"
        );
        let decals = std::slice::from_raw_parts(surface.decals.data.cast::<generated::FDecal>(), 2);
        assert_eq!(decals[0].actor, unrelated.cast());
        assert_eq!(decals[1].actor, decal.cast());
        assert_eq!(
            decals[1].nodes.num, 1,
            "{tag}: the real BSP node is attached to FDecal.Nodes"
        );
        assert_eq!(*decals[1].nodes.data.cast::<i32>(), 0);
        assert!(
            decals[1].vertices.iter().all(|vertex| vertex.x == 0.0),
            "{tag}: stored vertices are relative to the BSP surface base"
        );
        let surf_list = ptr::addr_of!((*decal).surf_list).read_unaligned();
        assert_eq!(surf_list.num, 1);
        assert_eq!(*surf_list.data.cast::<i32>(), 0);

        detach(how, decal);
        let surface_after = &*surfs.data.cast::<FBspSurf>();
        assert_eq!(
            surface_after.decals.array_num, 1,
            "{tag}: detach removes only this actor's FDecal"
        );
        let remaining = &*surface_after.decals.data.cast::<generated::FDecal>();
        assert_eq!(
            remaining.actor,
            unrelated.cast(),
            "{tag}: detach preserves another decal on the same surface"
        );
        assert_eq!(ptr::addr_of!((*decal).surf_list).read_unaligned().num, 0);

        // Exact polygon-vertex contact is inside the legacy coplanar boundary.
        (*decal.cast::<AActor>()).location = vec3(20.0, 8.0, 8.0);
        let boundary_result = attach(how, decal, &[A::Float(20.0), A::Vector(vec3(0.0, 1.0, 0.0))]);
        assert_eq!(
            boundary_result as *mut c_void,
            surface_texture.cast(),
            "{tag}: a trace at the BSP polygon corner remains a valid inclusive hit"
        );
        let surface_at_boundary = &*surfs.data.cast::<FBspSurf>();
        assert_eq!(surface_at_boundary.decals.array_num, 2);
        let entries = std::slice::from_raw_parts(
            surface_at_boundary.decals.data.cast::<generated::FDecal>(),
            2,
        );
        assert_eq!(entries[0].actor, unrelated.cast());
        assert_eq!(entries[1].actor, decal.cast());
        assert_eq!(entries[1].nodes.num, 1);
        detach(how, decal);
        let final_surface = &*surfs.data.cast::<FBspSurf>();
        assert_eq!(final_surface.decals.array_num, 1);
        assert_eq!(
            (*final_surface.decals.data.cast::<generated::FDecal>()).actor,
            unrelated.cast()
        );

        // The native writes NULL before early return when the client disables decals.
        (*client).set_decals(false);
        let disabled_result = attach(how, decal, &[A::Float(20.0), A::Omit]);
        assert_eq!(disabled_result, 0, "{tag}: disabled decals return NULL");
        assert_eq!(
            (*final_surface.decals.data.cast::<generated::FDecal>()).actor,
            unrelated.cast()
        );
        (*client).set_decals(true);

        // A finite segment that cannot reach the plane returns NULL without
        // mutating either live BSP array.
        let missed_result = attach(how, decal, &[A::Float(1.0), A::Omit]);
        assert_eq!(missed_result, 0, "{tag}: a missed trace returns NULL");
        let final_surface = &*surfs.data.cast::<FBspSurf>();
        assert_eq!(final_surface.decals.array_num, 1);
        assert_eq!(ptr::addr_of!((*decal).surf_list).read_unaligned().num, 0);
        }
    }
    owner
        .shutdown()
        .expect("destroy decal owner and all typed BSP storage");
}
