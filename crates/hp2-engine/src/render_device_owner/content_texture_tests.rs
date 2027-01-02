use super::*;
use hp2_core::core_access::CoreOptions;
use hp2_core::name_owner::FindName;
use hp2_core::package_archive::OwnedPackage;
use std::{fs, path::PathBuf};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

#[test]
#[ignore = "requires a real GPU, verified HP2_CORE_DATA_ROOT and HP2_ARTIFACT_DIR"]
fn retail_content_texture_reaches_gpu() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("HP2_CORE_DATA_ROOT"));
    let artifacts = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("HP2_ARTIFACT_DIR"));
    let root = artifacts.join(format!("content-texture-gpu-{}", std::process::id()));
    let user = root.join("user");
    let mod_root = root.join("mod");
    fs::create_dir_all(&user).unwrap();
    fs::create_dir_all(mod_root.join("Textures")).unwrap();
    let verified = hp2_bootstrap_paths::bootstrap_paths::validate(retail.as_os_str().as_encoded_bytes());
    assert!(verified.success, "{}", String::from_utf8_lossy(&verified.text[1]));
    let verified = verified.verified_retail.expect("fully verified retail index");

    fs::copy(retail.join("System/Default.ini"), root.join("Game.ini")).unwrap();
    fs::copy(retail.join("System/DefUser.ini"), root.join("User.ini")).unwrap();
    let original = OwnedPackage::open(retail.join("Textures/GenFX.utx")).unwrap();
    let palette_name: Vec<u32> = "Palette44".chars().map(u32::from).collect();
    let (row, export) = original
        .exports()
        .iter()
        .enumerate()
        .find(|(_, export)| original.name_text(export.object_name) == Some(palette_name.as_slice()))
        .expect("GenFX palette export");
    let mut archive = original.export_archive(row).unwrap();
    assert_eq!(archive.read_compact_index().unwrap(), 0, "palette property terminator");
    assert_eq!(archive.read_compact_index().unwrap(), 256, "palette color count");
    let color_offset = export.serial_offset as usize + archive.tell();
    assert_eq!(archive.len() - archive.tell(), 256 * 4, "palette color tail");
    let old_colors = archive.read(256 * 4).unwrap();
    let green = [17, 201, 17, 255];
    assert!(old_colors.as_chunks::<4>().0.iter().any(|c| *c != green), "retail palette must differ");
    let mut bytes = original.bytes().to_vec();
    for color in bytes[color_offset..color_offset + 1024].as_chunks_mut::<4>().0 {
        *color = green;
    }
    let replacement = mod_root.join("Textures/different-leaf.utx");
    fs::write(&replacement, &bytes).unwrap();
    fs::write(mod_root.join("mod.ini"), "[Mod]\nschema_version=1\nid=green-texture\nversion=1\n[TexturePackage.GenFX]\nfile=Textures/different-leaf.utx\n").unwrap();
    let content = crate::content_profile::LoadedContent::load(verified, &[mod_root], &user).unwrap();
    let fingerprint = content.profile().fingerprint().to_owned();
    for color in bytes[color_offset..color_offset + 1024].as_chunks_mut::<4>().0 {
        *color = [211, 17, 211, 255];
    }
    fs::write(&replacement, &bytes).unwrap();
    let owner = crate::EngineOwner::new_with_content(
        CoreOptions {
            content_profile: None,
            data_root: retail.clone(),
            system_ini: root.join("Game.ini"),
            user_ini: root.join("User.ini"),
            command_line: vec![],
            output,
            log_file: None,
        },
        content,
        None,
    )
    .unwrap();
    let access = owner.access();
    access.set_process_mode(hp2_core::core_access::CoreProcessMode {
        is_client: true,
        is_server: true,
        is_scriptable: true,
        ..access.process_mode()
    });
    // SAFETY: the owner remains alive and this is its verified retail Engine package.
    unsafe { access.load_package(&retail.join("System/Engine.u"), 1) }.unwrap();
    let path: Vec<u32> = "GenFX.LensFlar.Dot_C".chars().map(u32::from).collect();
    // SAFETY: the class belongs to this owner and the path remains live for the call.
    let texture = unsafe {
        access.static_load_object(access.native_class("Engine.Texture").unwrap(), ptr::null_mut(), &path, 1)
    }
    .unwrap();
    assert!(!texture.is_null(), "retail texture must resolve");
    let expected = access.intern_str("Dot_C", FindName::Find).unwrap();
    // SAFETY: static_load_object returned a live canonical texture and its outer.
    unsafe {
        assert_eq!(i32::from_ne_bytes((*texture).name), expected);
        let group = (*texture).outer.cast::<hp2_abi::engine::generated::UObject>();
        assert!(!group.is_null());
        assert_eq!(i32::from_ne_bytes((*group).name), access.intern_str("LensFlar", FindName::Find).unwrap());
    }
    // SAFETY: these ABI records contain only zero-valid scalar and pointer fields.
    let mut device: UWgpuRenderDevice = unsafe { std::mem::zeroed() };
    let mut info: FTextureInfo = unsafe { std::mem::zeroed() };
    let device_ptr = ptr::addr_of_mut!(device);
    let info_ptr = ptr::addr_of_mut!(info);
    let owner_state = state(access).unwrap();
    owner_state.register(device_ptr as usize).unwrap();
    owner_state.global_device.set(device_ptr.cast());
    let runtime = owner_state.runtime(device_ptr as usize).unwrap();
    let gpu =
        hp2_wgpu::create_device_sync(hp2_wgpu::BackendChoice::Auto, None::<hp2_wgpu::HeadlessSurfaceCreator>)
            .expect("a real GPU adapter is required");
    fs::write(
        root.join("provenance.txt"),
        format!(
            "adapter: {}\nbackend: {:?}\nfingerprint: {}\nobject: GenFX.LensFlar.Dot_C\n",
            gpu.adapter_name, gpu.backend, fingerprint
        ),
    )
    .unwrap();
    {
        let mut lease = runtime.lease().unwrap();
        lease.resources().created = Some(gpu);
    }
    // SAFETY: texture and info are live canonical records and device is registered.
    unsafe {
        crate::texture_owner::lock(access, texture.cast(), info_ptr, 0, -1, device_ptr.cast()).unwrap();
    }
    assert_eq!(info.format, 0, "GenFX texture must be P8");
    assert!(!info.palette.is_null());
    // SAFETY: Lock exposes a 256-color palette until Unlock.
    let palette =
        unsafe { std::slice::from_raw_parts(info.palette.cast::<hp2_wgpu::texture::FColor>(), 256) };
    assert!(
        palette.iter().all(|c| [c.r, c.g, c.b, c.a] == green),
        "loaded palette must use retained admitted bytes"
    );
    assert!(
        palette
            .iter()
            .zip(old_colors.as_chunks::<4>().0)
            .any(|(c, original)| [c.r, c.g, c.b, c.a] != *original),
        "loaded CPU palette must differ from retail"
    );
    let adapter = policy(access, device_ptr, ptr::null_mut(), 1, 1).unwrap();
    adapter.call.borrow_mut().info = info_ptr;
    let cache_id = with_policy(adapter.clone(), hp2_wgpu::driver_policy::Hp2WgpuDriverAction::UploadTexture)
        .unwrap() as u64;
    // SAFETY: the lock has completed and the upload has consumed its borrowed data.
    unsafe {
        crate::texture_owner::unlock(access, texture.cast(), info_ptr).unwrap();
    }
    drop(adapter);
    {
        let mut lease = runtime.lease().unwrap();
        let resources = lease.resources();
        let gpu = resources.created.as_ref().unwrap();
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("retail mod texture witness"),
            size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let render = &mut resources.loop_state;
        hp2_wgpu::begin_offscreen_frame(gpu, render, &target, wgpu::Color::BLUE);
        render.set_scene_node(
            &gpu.device,
            &gpu.queue,
            &hp2_wgpu::SceneFrame {
                coords_origin: [0.0; 3],
                coords_x_axis: [1.0, 0.0, 0.0],
                coords_y_axis: [0.0, 1.0, 0.0],
                coords_z_axis: [0.0, 0.0, 1.0],
                uncoords_origin: [0.0; 3],
                uncoords_x_axis: [1.0, 0.0, 0.0],
                uncoords_y_axis: [0.0, 1.0, 0.0],
                uncoords_z_axis: [0.0, 0.0, 1.0],
                fx: 100.0,
                fy: 100.0,
                effective_fov_angle: 90.0,
                viewport_fov_angle: 90.0,
                is_ortho: false,
                is_wireframe_zfar: false,
                far_plane_scale: 1.0,
                gamma: 1.0,
                light_color_intensity: 1.5,
                light_map_intensity: 4.0,
            },
        );
        let mut identity = [0u8; 64];
        for i in 0..4 {
            identity[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        gpu.queue.write_buffer(
            render.frame_uniforms_segment(render.frame_uniforms_segment_count() - 1).unwrap(),
            256,
            &identity,
        );
        render.queue_tile(hp2_wgpu::TileDrawRequest {
            cache_id,
            x: 0.0,
            y: 49.5,
            xl: 50.0,
            yl: 1.0,
            u: 0.0,
            v: 0.0,
            ul: 1.0,
            vl: 1.0,
            z: 1.0,
            color: [1.0; 4],
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            fx2: 50.0,
            fy2: 50.0,
        });
        assert!(hp2_wgpu::unlock_frame(gpu, render, false));
        let pixels = hp2_wgpu::capture::read_texture_rgba8(gpu, &target).expect("GPU readback");
        fs::write(root.join("readback.rgba"), &pixels).unwrap();
        let pixel = &pixels[8 * 4..8 * 4 + 4];
        assert_eq!(pixel, green, "uploaded real replacement texture must render green");
        assert_eq!(&pixels[56 * 4..56 * 4 + 4], &[0, 0, 255, 255], "offscreen clear");
    }
    {
        let mut lease = runtime.lease().unwrap();
        lease.resources().release_device();
    }
    owner_state.unregister(device_ptr as usize).unwrap();
    drop(runtime);
    drop(owner_state);
    owner.shutdown().unwrap();
}
