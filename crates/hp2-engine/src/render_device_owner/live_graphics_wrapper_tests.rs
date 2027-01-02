use super::*;
#[cfg(feature = "compiled-script-catalog")]
use hp2_core::core_access::CoreOptions;
#[cfg(feature = "compiled-script-catalog")]
fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

#[cfg(feature = "compiled-script-catalog")]
#[test]
fn bloom_strength_persistence_and_live_renderer() {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    if std::env::var_os("HP2_ISOLATED_BLOOM_TEST").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "render_device_owner::live_graphics_wrapper_tests::bloom_strength_persistence_and_live_renderer", "--nocapture"])
            .env("HP2_ISOLATED_BLOOM_TEST", "1").output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "hp2-bloom-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let ini = root.join("Game.ini");
    let open = || {
        crate::EngineOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: ini.clone(),
            user_ini: root.join("User.ini"),
            command_line: vec![],
            output,
            log_file: None,
        })
        .unwrap()
    };
    for (entry, expected) in [
        ("", 100),
        ("BloomStrength=bad\n", 100),
        ("BloomStrength=-20\n", 0),
        ("BloomStrength=120\n", 100),
        ("BloomStrength=25\n", 25),
    ] {
        fs::write(&ini, format!("[WgpuDrv.WgpuRenderDevice]\n{entry}")).unwrap();
        let owner = open();
        assert_eq!(bloom_strength(owner.access()), expected, "{entry}");
        assert!(!quality_settings(owner.access())[3]);
        owner.shutdown().unwrap();
    }
    fs::write(&ini, "[WgpuDrv.WgpuRenderDevice]\nBloom=False\nBloomStrength=100\n").unwrap();
    let owner = open();
    let access = owner.access();
    let mut device: UWgpuRenderDevice = unsafe { std::mem::zeroed() };
    let device_ptr = &mut device as *mut UWgpuRenderDevice;
    let owner_state = state(access).unwrap();
    owner_state.register(device_ptr as usize).unwrap();
    owner_state.global_device.set(device_ptr.cast());
    let runtime = owner_state.runtime(device_ptr as usize).unwrap();
    {
        let mut lease = runtime.lease().unwrap();
        let resources = lease.resources();
        resources.created = Some(
            hp2_wgpu::create_device_sync(
                hp2_wgpu::BackendChoice::Auto,
                None::<hp2_wgpu::HeadlessSurfaceCreator>,
            )
            .unwrap(),
        );
        resources.persisted_graphics_loaded = true;
        resources.loop_state.set_quality(wgpu_quality(quality_settings(access), bloom_strength(access)));
    }
    let selected = crate::ui_pages::tests::bloom_strength_widget_pointer_value() as u8;
    unsafe {
        set_bloom_strength(access, selected).unwrap();
    }
    assert_eq!(bloom_strength(access), selected);
    {
        let mut lease = runtime.lease().unwrap();
        let post = lease.resources().loop_state.world_post();
        assert_eq!(post.bloom_strength, selected);
        assert!(!post.bloom);
    }
    let mut quality = quality_settings(access);
    quality[3] = true;
    unsafe {
        set_global_quality(access, quality).unwrap();
    }
    assert_eq!(runtime.lease().unwrap().resources().loop_state.world_post().bloom_strength, selected);
    let displaced = root.with_extension("saved");
    fs::rename(&root, &displaced).unwrap();
    fs::write(&root, b"not a directory").unwrap();
    assert!(unsafe { set_bloom_strength(access, 75) }.is_err());
    assert_eq!(bloom_strength(access), selected);
    assert_eq!(runtime.lease().unwrap().resources().loop_state.world_post().bloom_strength, selected);
    fs::remove_file(&root).unwrap();
    fs::rename(&displaced, &root).unwrap();
    owner_state.unregister(device_ptr as usize).unwrap();
    owner.shutdown().unwrap();
    let reopened = open();
    assert_eq!(bloom_strength(reopened.access()), selected);
    let startup = wgpu_quality(quality_settings(reopened.access()), bloom_strength(reopened.access()));
    assert_eq!(startup.post.bloom_strength, selected);
    assert!(!startup.post.bloom);
    reopened.shutdown().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn startup_fallback_keeps_reasons_and_rejects_failed_fallbacks() {
    let mut attempted = Vec::new();
    let result = fallback_apply(4, 0, |value| {
        attempted.push(value);
        if value == 4 { Err("unsupported".into()) } else { Ok(()) }
    })
    .unwrap();
    assert_eq!(result, (0, Some("unsupported".into())));
    assert_eq!(attempted, [4, 0]);
    assert!(fallback_apply(4, 0, |_| Err("device lost".into())).unwrap_err().contains("fallback failed"));
    assert!(fallback_apply(0, 0, |_| Err("device lost".into())).is_err());
    // VSync Off/Adaptive -> FIFO; anisotropy/MSAA -> off; scale -> 100%.
    for (requested, fallback) in [(0, 1), (2, 1), (16, 0), (4, 0), (50, 100)] {
        let (effective, warning) = fallback_apply(requested, fallback, |v| {
            if v == requested { Err("unsupported".into()) } else { Ok(()) }
        })
        .unwrap();
        assert_eq!(effective, fallback);
        assert!(warning.is_some());
    }
}

#[test]
fn startup_graphics_rejects_invalid_values_and_matches_launcher_booleans() {
    let d = StartupGraphics { msaa: 4, anisotropy: 16, vsync: 0 };
    assert_eq!(
        parse_startup_graphics(d, Some("yes"), Some("2"), Some("8.000"), Some("On")).unwrap(),
        StartupGraphics { msaa: 2, anisotropy: 8, vsync: 1 }
    );
    assert_eq!(
        parse_startup_graphics(d, Some("Off"), Some("stale"), Some("0"), Some("Adaptive")).unwrap(),
        StartupGraphics { msaa: 0, anisotropy: 0, vsync: 2 }
    );
    assert_eq!(parse_startup_graphics(d, None, None, Some("2.000"), None).unwrap().anisotropy, 2);
    assert_eq!(
        parse_startup_graphics(StartupGraphics { anisotropy: 2, ..d }, None, None, None, None)
            .unwrap()
            .anisotropy,
        2
    );
    for args in [
        (Some("maybe"), None, None, None),
        (Some("true"), Some("3"), None, None),
        (None, None, Some("4.5"), None),
        (None, None, Some("NaN"), None),
        (None, None, Some("-2"), None),
        (None, None, Some("3"), None),
        (None, None, None, Some("invalid")),
    ] {
        assert!(parse_startup_graphics(d, args.0, args.1, args.2, args.3).is_err());
    }
}

#[test]
fn stale_graphics_settings_use_warned_fallbacks() {
    let defaults = StartupGraphics { msaa: 4, anisotropy: 8, vsync: 0 };
    let (settings, warnings) =
        tolerant_startup_graphics(defaults, Some("true"), Some("nonsense"), Some("4.5"), Some("stale"));
    assert_eq!(settings, StartupGraphics { msaa: 0, anisotropy: 4, vsync: 1 });
    assert!(warnings.msaa.is_some() && warnings.anisotropy.is_some() && warnings.vsync.is_some());
    for value in ["NaN", "inf", "junk"] {
        let (settings, warnings) = tolerant_startup_graphics(defaults, None, None, Some(value), None);
        assert_eq!(settings.anisotropy, 0);
        assert!(warnings.anisotropy.is_some());
    }
    for value in ["-3", "0.5", "1", "2", "4.5", "7", "16", "64"] {
        let (settings, _) = tolerant_startup_graphics(defaults, None, None, Some(value), None);
        let clamp = hp2_wgpu::texture::anisotropy_clamp(value.parse().unwrap());
        assert_eq!(settings.anisotropy, if clamp == 1 { 0 } else { clamp });
    }
    let (settings, warnings) = tolerant_startup_graphics(defaults, Some("stale"), None, None, None);
    assert_eq!(settings.msaa, 0);
    assert!(warnings.msaa.is_some());
}

#[cfg(feature = "compiled-script-catalog")]
#[test]
#[ignore = "requires GPU and HP2_ARTIFACT_DIR"]
fn persisted_graphics_reopen_and_gpu_reset_reapply_before_first_draw() {
    let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
        .join("persisted-graphics-restart");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("Game.ini"),
        "[WgpuDrv.WgpuRenderDevice]\nUseAA=True\nNumAASamples=4\nMaxAnisotropy=8\nUseVSync=On\n",
    )
    .unwrap();
    let open = || {
        crate::EngineOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("Game.ini"),
            user_ini: root.join("User.ini"),
            command_line: vec![],
            output,
            log_file: None,
        })
        .unwrap()
    };
    let defaults = StartupGraphics { msaa: 0, anisotropy: 0, vsync: 0 };
    let first = open();
    let saved = read_startup_graphics(first.access(), defaults).unwrap().0;
    assert_eq!(saved, StartupGraphics { msaa: 4, anisotropy: 8, vsync: 1 });
    first.shutdown().unwrap();
    let second = open();
    assert_eq!(read_startup_graphics(second.access(), defaults).unwrap().0, saved);
    let mut device: UWgpuRenderDevice = unsafe { std::mem::zeroed() };
    let mut resources = RenderResources::new();
    let target = |gpu: &hp2_wgpu::CreatedDevice| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("persisted graphics first draw"),
            size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    };
    for _ in 0..2 {
        resources.created = Some(
            hp2_wgpu::create_device_sync(
                hp2_wgpu::BackendChoice::Auto,
                None::<hp2_wgpu::HeadlessSurfaceCreator>,
            )
            .unwrap(),
        );
        let gpu = resources.created.as_ref().unwrap();
        let target = target(gpu);
        hp2_wgpu::begin_offscreen_frame(gpu, &mut resources.loop_state, &target, wgpu::Color::BLACK);
        unsafe {
            apply_startup_scene(&mut resources.loop_state, gpu, &mut device, saved).unwrap();
        }
        assert_eq!((resources.loop_state.msaa(), resources.loop_state.anisotropy_live()), (4, 8));
        assert_eq!((device.use_aa & 1, device.num_aa_samples, device.max_anisotropy), (1, 4, 8.0));
        assert!(resources.loop_state.begin_scaled_world(gpu).unwrap());
        resources.loop_state.end_scaled_world(gpu).unwrap();
        hp2_wgpu::unlock_frame(gpu, &mut resources.loop_state, false);
        resources.persisted_graphics = Some(saved);
        resources.persisted_graphics_loaded = true;
        resources.release_device();
        assert!(resources.persisted_graphics.is_none());
        assert!(!resources.persisted_graphics_loaded);
    }
    resources.created = Some(
        hp2_wgpu::create_device_sync(hp2_wgpu::BackendChoice::Auto, None::<hp2_wgpu::HeadlessSurfaceCreator>)
            .unwrap(),
    );
    // A rejected MSAA setting uses the safe off fallback while retaining
    // the independently supported anisotropy setting.
    let gpu = resources.created.as_ref().unwrap();
    let target = target(gpu);
    hp2_wgpu::begin_offscreen_frame(gpu, &mut resources.loop_state, &target, wgpu::Color::BLACK);
    device.num_aa_samples = 4;
    device.max_anisotropy = 12.0;
    let (anisotropy_warning, msaa_warning) = unsafe {
        apply_startup_scene(
            &mut resources.loop_state,
            gpu,
            &mut device,
            StartupGraphics { msaa: 3, anisotropy: 4, vsync: 1 },
        )
    }
    .unwrap();
    assert!(anisotropy_warning.is_none() && msaa_warning.is_some());
    assert_eq!((resources.loop_state.msaa(), resources.loop_state.anisotropy_live()), (0, 4));
    assert_eq!((device.num_aa_samples, device.max_anisotropy), (0, 4.0));
    let legacy = parse_startup_graphics(defaults, Some("False"), None, Some("2"), None).unwrap();
    let (warning, _) =
        unsafe { apply_startup_scene(&mut resources.loop_state, gpu, &mut device, legacy) }.unwrap();
    assert!(warning.is_some());
    assert_eq!(legacy.anisotropy, 2);
    assert_eq!(resources.loop_state.anisotropy_live(), 0);
    assert_eq!(device.max_anisotropy, 0.0);
    hp2_wgpu::unlock_frame(gpu, &mut resources.loop_state, false);
    second.shutdown().unwrap();
    let legacy_root = root.join("legacy-anisotropy");
    std::fs::create_dir_all(&legacy_root).unwrap();
    let legacy_ini = "[WgpuDrv.WgpuRenderDevice]\nMaxAnisotropy=2\n";
    std::fs::write(legacy_root.join("Game.ini"), legacy_ini).unwrap();
    let legacy_owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: legacy_root.clone(),
        system_ini: legacy_root.join("Game.ini"),
        user_ini: legacy_root.join("User.ini"),
        command_line: vec![],
        output,
        log_file: None,
    })
    .unwrap();
    assert_eq!(read_startup_graphics(legacy_owner.access(), defaults).unwrap().0.anisotropy, 2);
    legacy_owner.shutdown().unwrap();
    assert_eq!(std::fs::read_to_string(legacy_root.join("Game.ini")).unwrap(), legacy_ini);
    let stale_ini =
        "[WgpuDrv.WgpuRenderDevice]\nUseAA=True\nNumAASamples=garbage\nMaxAnisotropy=4.5\nUseVSync=broken\n";
    std::fs::write(legacy_root.join("Game.ini"), stale_ini).unwrap();
    let stale_owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: legacy_root.clone(),
        system_ini: legacy_root.join("Game.ini"),
        user_ini: legacy_root.join("User.ini"),
        command_line: vec![],
        output,
        log_file: None,
    })
    .unwrap();
    let (settings, warnings) = read_startup_graphics(stale_owner.access(), defaults).unwrap();
    assert_eq!(settings, StartupGraphics { msaa: 0, anisotropy: 4, vsync: 1 });
    assert!(warnings.msaa.is_some() && warnings.anisotropy.is_some() && warnings.vsync.is_some());
    stale_owner.shutdown().unwrap();
    assert_eq!(std::fs::read_to_string(legacy_root.join("Game.ini")).unwrap(), stale_ini);
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn startup_unsupported_gpu_format_falls_back_without_changing_request() {
    let gpu =
        hp2_wgpu::create_device_sync(hp2_wgpu::BackendChoice::Auto, None::<hp2_wgpu::HeadlessSurfaceCreator>)
            .unwrap();
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unsupported MSAA format"),
        size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Uint,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let mut renderer = hp2_wgpu::RenderLoop::new();
    hp2_wgpu::begin_offscreen_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    let request = StartupGraphics { msaa: 4, anisotropy: 0, vsync: 1 };
    let mut device: UWgpuRenderDevice = unsafe { std::mem::zeroed() };
    let (_, warning) = unsafe { apply_startup_scene(&mut renderer, &gpu, &mut device, request) }.unwrap();
    assert!(warning.is_some());
    assert_eq!(request.msaa, 4);
    assert_eq!(renderer.msaa(), 0);
    assert_eq!(device.num_aa_samples, 0);
    let requested_scale = 50;
    let (effective_scale, scale_warning) =
        fallback_apply(requested_scale, 100, |value| renderer.set_world_scale(&gpu, value)).unwrap();
    assert_eq!(requested_scale, 50);
    assert_eq!(effective_scale, 100);
    assert_eq!(renderer.world_scale(), 100);
    assert!(scale_warning.is_some());
    hp2_wgpu::unlock_frame(&gpu, &mut renderer, false);
}

#[cfg(feature = "compiled-script-catalog")]
#[test]
#[ignore = "requires GPU and HP2_ARTIFACT_DIR"]
fn snapshot_apply_and_restore_keep_reflection_and_gpu_distinct() {
    let root =
        std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap()).join("live-graphics-wrapper");
    std::fs::create_dir_all(&root).unwrap();
    let owner = crate::EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("Game.ini"),
        user_ini: root.join("User.ini"),
        command_line: vec![],
        output,
        log_file: None,
    })
    .unwrap();
    let access = owner.access();
    let mut device: UWgpuRenderDevice = unsafe { std::mem::zeroed() };
    device.use_aa = 2;
    device.num_aa_samples = 4;
    device.max_anisotropy = 12.0;
    let device_ptr = &mut device as *mut UWgpuRenderDevice;
    let owner_state = state(access).unwrap();
    owner_state.register(device_ptr as usize).unwrap();
    owner_state.global_device.set(device_ptr.cast());
    let runtime = owner_state.runtime(device_ptr as usize).unwrap();
    let gpu =
        hp2_wgpu::create_device_sync(hp2_wgpu::BackendChoice::Auto, None::<hp2_wgpu::HeadlessSurfaceCreator>)
            .unwrap();
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("wrapper test"),
        size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    {
        let mut lease = runtime.lease().unwrap();
        let resources = lease.resources();
        resources.loop_state.set_max_anisotropy(7.0);
        hp2_wgpu::begin_offscreen_frame(&gpu, &mut resources.loop_state, &target, wgpu::Color::BLACK);
        resources.created = Some(gpu);
    }
    assert!(unsafe { global_live_graphics_snapshot(access) }.is_err());
    assert!(unsafe { set_global_msaa(access, 4) }.is_err());
    {
        let mut lease = runtime.lease().unwrap();
        lease.resources().persisted_graphics_loaded = true;
    }
    let snapshot = unsafe { global_live_graphics_snapshot(access).unwrap() };
    assert_eq!((snapshot.msaa, snapshot.anisotropy), (0, 7));
    unsafe {
        set_global_msaa(access, 4).unwrap();
    }
    assert_eq!((device.use_aa, device.num_aa_samples), (3, 4));
    unsafe {
        restore_global_msaa(access, snapshot).unwrap();
    }
    assert_eq!((device.use_aa, device.num_aa_samples), (2, 4));
    assert_eq!(unsafe { global_live_graphics_snapshot(access).unwrap() }.msaa, 0);
    unsafe {
        set_global_anisotropy(access, 4).unwrap();
    }
    assert_eq!(device.max_anisotropy, 4.0);
    unsafe {
        restore_global_anisotropy(access, snapshot).unwrap();
    }
    assert_eq!(device.max_anisotropy, 12.0);
    assert_eq!(unsafe { global_live_graphics_snapshot(access).unwrap() }.anisotropy, 7);
    {
        let mut lease = runtime.lease().unwrap();
        let resources = lease.resources();
        resources.persisted_graphics = Some(StartupGraphics { msaa: 4, anisotropy: 16, vsync: 0 });
        resources.startup_requested_scale = Some(50);
        resources.startup_warnings.msaa = Some("unsupported".into());
        resources.startup_warnings.scale = Some("allocation failed".into());
    }
    let state = unsafe { global_live_graphics_snapshot(access).unwrap() };
    assert_eq!(
        (state.requested_msaa, state.msaa, state.requested_scale, state.effective_scale),
        (4, 0, 50, 100)
    );
    assert!(state.startup_msaa_fallback && state.startup_scale_fallback);
    unsafe {
        commit_global_graphics_preference(access, 0).unwrap();
    }
    let committed = unsafe { global_live_graphics_snapshot(access).unwrap() };
    assert_eq!(committed.requested_msaa, 0);
    assert!(!committed.startup_msaa_fallback && committed.startup_scale_fallback);
    {
        let mut lease = runtime.lease().unwrap();
        lease.resources().release_device();
    }
    assert!(unsafe { restore_global_msaa(access, snapshot) }.is_err());
    owner_state.unregister(device_ptr as usize).unwrap();
    // A new renderer can reuse the same canonical address. Its new
    // generation must reject rollback into that replacement.
    owner_state.register(device_ptr as usize).unwrap();
    owner_state.global_device.set(device_ptr.cast());
    assert!(unsafe { restore_global_msaa(access, snapshot) }.is_err());
    owner_state.unregister(device_ptr as usize).unwrap();
    owner.shutdown().unwrap();
}
