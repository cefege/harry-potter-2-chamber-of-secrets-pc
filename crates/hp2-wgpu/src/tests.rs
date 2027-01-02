#[test]
fn discarded_frame_clears_readers_but_retains_capacity() {
    let mut state = super::RenderLoop::new();
    state.encoded_texture_reads.insert(42, 2);
    let capacity = state.encoded_texture_reads.capacity();
    state.discard_in_progress_frame();
    assert!(state.encoded_texture_reads.is_empty());
    assert_eq!(state.encoded_texture_reads.capacity(), capacity);
}

#[test]
fn texture_input_fingerprint_covers_all_parts() {
    assert_eq!(super::texture_input_fingerprint([b"hello".as_slice()]), 0xa430d84680aabd0b);
    assert_eq!(
        super::texture_input_fingerprint([b"he".as_slice(), b"llo".as_slice()]),
        super::texture_input_fingerprint([b"hello".as_slice()])
    );
    assert_ne!(
        super::texture_input_fingerprint([b"hello".as_slice()]),
        super::texture_input_fingerprint([b"hellp".as_slice()])
    );
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn fullscreen_target_preflight_applies_rejects_and_restores_on_real_gpu() {
    let created =
        super::create_device_sync(super::BackendChoice::Auto, None::<super::HeadlessSurfaceCreator>)
            .expect("GPU adapter");
    let mut state = super::RenderLoop::new();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let dimensions = |s: &super::RenderLoop| {
        let color = &s.scene_target.as_ref().unwrap().0;
        let depth = &s.depth_target.as_ref().unwrap().0;
        (color.width(), color.height(), depth.width(), depth.height())
    };
    let initial = state.prepare_logical_targets(&created.device, format, 640, 480).unwrap();
    assert!(state.scene_target.is_none());
    state.commit_logical_targets(initial);
    assert_eq!(dimensions(&state), (640, 480, 640, 480));
    let canceled = state.prepare_logical_targets(&created.device, format, 800, 600).unwrap();
    assert_eq!(dimensions(&state), (640, 480, 640, 480));
    drop(canceled);
    assert_eq!(dimensions(&state), (640, 480, 640, 480));
    let next = state.prepare_logical_targets(&created.device, format, 800, 600).unwrap();
    state.commit_logical_targets(next);
    assert_eq!(dimensions(&state), (800, 600, 800, 600));
    let too_large = created.device.limits().max_texture_dimension_2d + 1;
    assert!(state.prepare_logical_targets(&created.device, format, too_large, 1).is_err());
    assert_eq!(dimensions(&state), (800, 600, 800, 600));
    // BC1 cannot be a render attachment. This reaches WGPU validation,
    // rather than only exercising the size guard above.
    assert!(state.prepare_logical_targets(&created.device, wgpu::TextureFormat::Bc1RgbaUnorm, 8, 8).is_err());
    assert_eq!(dimensions(&state), (800, 600, 800, 600));
    let revert = state.prepare_logical_targets(&created.device, format, 640, 480).unwrap();
    assert_eq!(dimensions(&state), (800, 600, 800, 600));
    state.commit_logical_targets(revert);
    assert_eq!(dimensions(&state), (640, 480, 640, 480));
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn fullscreen_postprocess_letterbox_and_windowed_transition_on_gpu() {
    let created =
        super::create_device_sync(super::BackendChoice::Auto, None::<super::HeadlessSurfaceCreator>).unwrap();
    let device = &created.device;
    let queue = &created.queue;
    let texture = |width, height, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        })
    };
    let source = texture(4, 4, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
    let output = texture(8, 4, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let source_view = source.create_view(&Default::default());
    let output_view = output.create_view(&Default::default());
    let mut uniforms: super::FrameUniforms = bytemuck::Zeroable::zeroed();
    uniforms.gamma = 1.0;
    uniforms.y_scale = 1.0;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: std::mem::size_of_val(&uniforms) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&uniforms));
    let pipeline = super::draw::PostProcessPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 1024,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for fullscreen in [true, false, true] {
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &source_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        pipeline.record_with_viewport(
            device,
            &mut encoder,
            &buffer,
            &source_view,
            &output_view,
            fullscreen.then(|| super::aspect_fit(8, 4, 4, 4)),
            None,
        );
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &output,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(4),
                },
            },
            wgpu::Extent3d { width: 8, height: 4, depth_or_array_layers: 1 },
        );
        queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = slice.get_mapped_range().unwrap();
        let row = &bytes[256..];
        assert_eq!(&row[0..4], if fullscreen { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
        assert_eq!(&row[12..16], &[255, 0, 0, 255]);
        assert_eq!(&row[28..32], if fullscreen { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
        drop(bytes);
        readback.unmap();
    }
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn capture_only_matches_surface_letterboxing_on_gpu() {
    let gpu =
        super::create_device_sync(super::BackendChoice::Auto, None::<super::HeadlessSurfaceCreator>).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut capture = super::RenderLoop::new();
    let mut surface = super::RenderLoop::new();
    let output = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("simulated acquired surface"),
        size: wgpu::Extent3d { width: 8, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    for logical in [Some((4, 4)), None, Some((4, 4))] {
        capture.set_logical_scene_size(logical);
        surface.set_logical_scene_size(logical);
        super::begin_capture_only_frame(&gpu, &mut capture, 8, 4, format, wgpu::Color::RED);
        let (width, height) = logical.unwrap_or((8, 4));
        let scene = surface.ensure_scene_target(&gpu.device, width, height, format);
        surface.present_viewport = logical.map(|_| super::aspect_fit(8, 4, width, height));
        super::begin_offscreen_frame(&gpu, &mut surface, &scene, wgpu::Color::RED);
        surface.in_progress.as_mut().unwrap().output = Some(output.create_view(&Default::default()));
        assert!(super::unlock_frame(&gpu, &mut surface, true));
        assert!(super::unlock_frame(&gpu, &mut capture, true));
        let actual =
            super::capture::read_texture_rgba8(&gpu, capture.capture_target.as_ref().unwrap()).unwrap();
        let expected = super::capture::read_texture_rgba8(&gpu, &output).unwrap();
        assert_eq!(actual, expected);
        let pixel = |x: usize, y: usize| &actual[(y * 8 + x) * 4..(y * 8 + x + 1) * 4];
        assert_eq!(pixel(0, 1), if logical.is_some() { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
        assert_eq!(pixel(3, 1), &[255, 0, 0, 255]);
        assert_eq!(pixel(7, 1), if logical.is_some() { &[0, 0, 0, 255] } else { &[255, 0, 0, 255] });
        assert_eq!(
            (
                capture.scene_target.as_ref().unwrap().0.width(),
                capture.scene_target.as_ref().unwrap().0.height()
            ),
            (width, height)
        );
    }
}

#[test]
fn fullscreen_aspect_fit_centers_logical_scene() {
    assert_eq!(super::aspect_fit(1920, 1080, 800, 600), (240.0, 0.0, 1440.0, 1080.0));
    assert_eq!(super::aspect_fit(800, 1200, 800, 600), (0.0, 300.0, 800.0, 600.0));
    assert_eq!(super::aspect_fit(1600, 1200, 800, 600), (0.0, 0.0, 1600.0, 1200.0));
}
use super::*;

// Real reference scene, loosely matching a typical in-game FSceneNode:
// identity Coords/Uncoords, a square viewport, a 90-degree FOV --
// chosen for round, easy-to-verify numbers, not copied from any
// particular real capture.
fn reference_perspective_scene() -> SceneFrame {
    SceneFrame {
        coords_origin: [0.0, 0.0, 0.0],
        coords_x_axis: [1.0, 0.0, 0.0],
        coords_y_axis: [0.0, 1.0, 0.0],
        coords_z_axis: [0.0, 0.0, 1.0],
        uncoords_origin: [0.0, 0.0, 0.0],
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
    }
}

#[test]
fn draw_2d_line_screen_to_coords_matches_the_real_source_formula() {
    // reference_perspective_scene(): fx=fy=100 -> aspect=1.0,
    // effective_fov_angle=90 -> r_proj_z=tan(45 deg)=1.0 ->
    // rfx2=rfy2=2.0*1.0/100.0=0.02, fx2=fy2=50.0. P=(0, 50, 1):
    // x = 0.02*1*(0-50) = -1.0, y = 0.02*1*(50-50) = 0.0, z = 1.0
    // -- DrawSimple.cpp:80's own real formula, hand-computed
    // independently of draw_2d_line_screen_to_coords's own
    // implementation.
    let out = draw_2d_line_screen_to_coords(&reference_perspective_scene(), 50.0, 50.0, [0.0, 50.0, 1.0]);
    assert!((out[0] - (-1.0)).abs() < 1e-5, "expected x ~= -1.0, got {}", out[0]);
    assert!((out[1] - 0.0).abs() < 1e-5, "expected y ~= 0.0, got {}", out[1]);
    assert_eq!(out[2], 1.0, "expected z to pass through P.Z unchanged");
}

#[test]
fn draw_2d_line_screen_to_coords_uses_viewport_fov_angle_only_on_the_ortho_path() {
    // SetOrthoProjection (XOpenGL.cpp:1821) reads Viewport->Actor
    // ->FovAngle (viewport_fov_angle); SetProjection (1868) reads
    // Frame->EffectiveFovAngle (effective_fov_angle) -- a real,
    // deliberate difference between the two paths (SceneFrame's
    // own doc already notes this), not interchangeable. Exact
    // expected values, not just `assert_ne!` (an earlier version
    // of this test used `assert_ne!`, which would still pass if
    // the two branches were swapped -- caught on review): with
    // fx=fy=100, viewport_fov_angle=60, effective_fov_angle=90,
    // P=(0,50,1), fx2=fy2=50 -- ortho: r_proj_z=tan(30deg),
    // rfx2=2*tan(30deg)/100, x=rfx2*(0-50)=-tan(30deg)=-0.57735;
    // perspective: r_proj_z=tan(45deg)=1.0, rfx2=0.02,
    // x=0.02*(-50)=-1.0. Hand-verified independently before
    // relying on it, not just read off the implementation.
    let mut scene = reference_perspective_scene();
    scene.viewport_fov_angle = 60.0;
    scene.effective_fov_angle = 90.0;
    scene.is_ortho = true;
    let ortho_out = draw_2d_line_screen_to_coords(&scene, 50.0, 50.0, [0.0, 50.0, 1.0]);
    scene.is_ortho = false;
    let perspective_out = draw_2d_line_screen_to_coords(&scene, 50.0, 50.0, [0.0, 50.0, 1.0]);
    assert!(
        (ortho_out[0] - (-0.57735)).abs() < 1e-4,
        "expected ortho x ~= -tan(30deg) ~= -0.57735, got {}",
        ortho_out[0]
    );
    assert!(
        (perspective_out[0] - (-1.0)).abs() < 1e-5,
        "expected perspective x ~= -1.0, got {}",
        perspective_out[0]
    );
}

#[test]
fn draw_2d_line_screen_to_coords_uses_the_passed_fx2_fy2_not_scene_fx_fy_times_half() {
    // Every other test in this file passes fx2/fy2 ==
    // scene.fx*0.5/scene.fy*0.5 (the value they'd coincidentally
    // equal if the real Draw2DLine call's own Frame happens to be
    // the same one the last SetSceneNode call cached) -- none of
    // them would catch a regression back to the earlier, wrong
    // version of this function that derived fx2/fy2 internally
    // from scene.fx/fy instead of using its own parameters
    // (6de550c's real bug). This test deliberately picks fx2/fy2
    // that differ from scene.fx*0.5/scene.fy*0.5 so the two
    // interpretations produce different, distinguishable outputs.
    //
    // reference_perspective_scene(): fx=fy=100 (so scene.fx*0.5 =
    // scene.fy*0.5 = 50.0, deliberately NOT passed here),
    // effective_fov_angle=90 -> r_proj_z=tan(45deg)=1.0 ->
    // rfx2=rfy2=2.0*1.0/100.0=0.02. P=(0, 50, 1), fx2=30.0,
    // fy2=70.0 (both != 50.0): x = 0.02*1*(0-30) = -0.6,
    // y = 0.02*1*(50-70) = -0.4 -- hand-computed independently,
    // not read off the implementation. The old, wrong, scene-
    // derived behavior would instead ignore these and compute
    // x = -1.0, y = 0.0 (the same result the first test above
    // gets with fx2=fy2=50.0), a clearly different value.
    let out = draw_2d_line_screen_to_coords(&reference_perspective_scene(), 30.0, 70.0, [0.0, 50.0, 1.0]);
    assert!(
        (out[0] - (-0.6)).abs() < 1e-5,
        "expected x ~= -0.6 (from the passed fx2=30.0, not scene.fx*0.5=50.0), got {}",
        out[0]
    );
    assert!(
        (out[1] - (-0.4)).abs() < 1e-5,
        "expected y ~= -0.4 (from the passed fy2=70.0, not scene.fy*0.5=50.0), got {}",
        out[1]
    );
}

#[test]
fn resolve_point_z_matches_the_real_draw_2d_point_z_adjustment() {
    // Real DrawSimple.cpp:170-173: ortho always forces Z=1.0
    // regardless of the input Z's own sign or magnitude; non-
    // ortho negates a negative Z, leaves a non-negative Z alone.
    assert_eq!(resolve_point_z(true, -7.0), 1.0, "ortho must force Z=1.0 even when the input Z is negative");
    assert_eq!(
        resolve_point_z(true, 7.0),
        1.0,
        "ortho must force Z=1.0 even when the input Z is already positive"
    );
    assert_eq!(resolve_point_z(false, -7.0), 7.0, "non-ortho must negate a negative Z");
    assert_eq!(resolve_point_z(false, 7.0), 7.0, "non-ortho must leave a non-negative Z unchanged");
}

#[test]
fn frame_uniforms_view_and_model_mat_match_the_real_fixed_source_values() {
    let out = compute_frame_uniforms(&reference_perspective_scene());
    // XOpenGL.cpp's own Init: glm::scale(mat4(1), vec3(1,-1,-1)),
    // set once and never recomputed per frame -- not derived from
    // any SceneFrame field, so this must hold regardless of input.
    assert_eq!(out.view_mat, glam::Mat4::from_scale(glam::Vec3::new(1.0, -1.0, -1.0)));
    assert_eq!(out.model_mat, glam::Mat4::IDENTITY);
    // modelview_mat = view_mat * model_mat, modelviewproj_mat =
    // proj_mat * modelview_mat -- SetOrthoProjection/SetProjection's
    // own real composition order ("yes, this is right" in the
    // source's own comment), checked here by reconstructing it
    // independently from the three returned factors rather than
    // trusting the function got its own multiplication right.
    assert_eq!(out.modelview_mat, out.view_mat * out.model_mat);
    assert_eq!(out.modelviewproj_mat, out.proj_mat * out.modelview_mat);
}

#[test]
fn frame_uniforms_frame_coords_use_the_real_column_order() {
    let mut scene = reference_perspective_scene();
    scene.coords_origin = [1.0, 2.0, 3.0];
    scene.coords_x_axis = [4.0, 5.0, 6.0];
    scene.coords_y_axis = [7.0, 8.0, 9.0];
    scene.coords_z_axis = [10.0, 11.0, 12.0];
    let out = compute_frame_uniforms(&scene);
    // UpdateCoords: FrameCoords[0..3] = Origin, XAxis, YAxis, ZAxis,
    // each a glm column (glam::Mat4::from_cols matches glm's own
    // column-major convention) with w=0, not w=1 -- these are
    // direction-like basis vectors, not a translated point, in the
    // real source.
    assert_eq!(out.frame_coords.col(0), glam::Vec4::new(1.0, 2.0, 3.0, 0.0));
    assert_eq!(out.frame_coords.col(1), glam::Vec4::new(4.0, 5.0, 6.0, 0.0));
    assert_eq!(out.frame_coords.col(2), glam::Vec4::new(7.0, 8.0, 9.0, 0.0));
    assert_eq!(out.frame_coords.col(3), glam::Vec4::new(10.0, 11.0, 12.0, 0.0));
}

#[test]
fn frame_uniforms_perspective_z_range_is_zero_to_one_not_negative_one_to_one() {
    let out = compute_frame_uniforms(&reference_perspective_scene());
    // A point straight down the view axis at the real near/far
    // planes (PERSPECTIVE_Z_NEAR=1.0, Z_FAR_NORMAL=65336.0) must
    // land at clip-space z/w == 0.0 / 1.0 respectively under
    // WebGPU's convention -- -1.0/1.0 under GL's, the exact bug
    // this function's whole job is to avoid (simple.wgsl's own
    // depth-range-contract note). glam's RH view-space convention
    // (`camera::rh`'s own doc: "the negative Z axis pointing
    // forward") puts visible points at *negative* view-space Z;
    // view_mat flips Z (`vec3(1,-1,-1)`), so a world point needs
    // *positive* Z to land in front of the camera after that flip
    // (verified by hand before relying on it, not assumed from
    // the sign alone -- an earlier version of this test got this
    // backwards, caught before committing by deriving it
    // numerically rather than trusting intuition).
    let near_world = glam::Vec4::new(0.0, 0.0, 1.0, 1.0);
    let far_world = glam::Vec4::new(0.0, 0.0, 65336.0, 1.0);
    let near_clip = out.modelviewproj_mat * near_world;
    let far_clip = out.modelviewproj_mat * far_world;
    assert!(
        (near_clip.z / near_clip.w).abs() < 1e-4,
        "expected near-plane NDC z ~= 0.0 (WebGPU convention), got {}",
        near_clip.z / near_clip.w
    );
    assert!(
        ((far_clip.z / far_clip.w) - 1.0).abs() < 1e-4,
        "expected far-plane NDC z ~= 1.0 (WebGPU convention), got {}",
        far_clip.z / far_clip.w
    );
}

#[test]
fn draw_distance_extends_perspective_clip_without_changing_editor_views() {
    let point = glam::Vec4::new(0.0, 0.0, 100_000.0, 1.0);
    let mut scene = reference_perspective_scene();
    let original = compute_frame_uniforms(&scene).modelviewproj_mat * point;
    assert!(original.z > original.w, "original clips at 65336 units");
    scene.far_plane_scale = 2.0;
    let extended = compute_frame_uniforms(&scene).modelviewproj_mat * point;
    assert!(extended.z < extended.w, "2x must retain geometry at 100000 units");
    scene.is_ortho = true;
    let extended_ortho = compute_frame_uniforms(&scene).proj_mat;
    scene.far_plane_scale = 1.0;
    assert_eq!(extended_ortho, compute_frame_uniforms(&scene).proj_mat);
}

#[test]
fn frame_uniforms_perspective_fov_matches_the_real_frustum_edges() {
    // 90-degree FOV, square viewport (fx==fy, aspect==1): RProjZ =
    // tan(45 deg) == 1.0, so the horizontal AND vertical frustum
    // half-angles at any given depth both equal that depth --
    // view-space (depth, depth, -depth) should land exactly on
    // the clip-space x==w / y==w edge (NDC x==1.0, y==1.0).
    // view_mat (`vec3(1,-1,-1)`) leaves X unchanged and flips
    // Y/Z, so the matching world-space point is (depth, -depth,
    // +depth) -- positive world Z, same forward-direction fix as
    // the z-range test above, verified numerically, not assumed.
    let out = compute_frame_uniforms(&reference_perspective_scene());
    let depth = 10.0;
    let edge_world = glam::Vec4::new(depth, -depth, depth, 1.0);
    let edge_clip = out.modelviewproj_mat * edge_world;
    assert!(
        (edge_clip.x / edge_clip.w - 1.0).abs() < 1e-4,
        "expected the 90-degree-FOV horizontal edge at NDC x ~= 1.0, got {}",
        edge_clip.x / edge_clip.w
    );
    assert!(
        (edge_clip.y / edge_clip.w - 1.0).abs() < 1e-4,
        "expected the 90-degree-FOV vertical edge at NDC y ~= 1.0, got {}",
        edge_clip.y / edge_clip.w
    );
}

#[test]
fn frame_uniforms_ortho_path_is_selected_and_z_range_is_zero_to_one() {
    let mut scene = reference_perspective_scene();
    scene.is_ortho = true;
    let out = compute_frame_uniforms(&scene);
    // Same WebGPU-convention check as the perspective test, but
    // for SetOrthoProjection's own real glm::ortho(-RProjZ,
    // +RProjZ, ..., -zFar, +zFar) call -- note the real source
    // passes a *negative* near (-zFar), confirmed to not panic
    // glam's own `directx::orthographic` (unlike `frustum`, its
    // documented panic conditions never require a positive near).
    //
    // Asserts a specific point-to-extreme pairing, not just that
    // the two extremes land somewhere in {0.0, 1.0} in either
    // order (caught on review: an earlier version of this test
    // only checked the sorted range, which is genuinely order-
    // independent but for the wrong reason -- it would still pass
    // if ortho depth came out reversed, mapping the forward
    // direction toward 0 instead of 1; that is not a cosmetic
    // difference, it would make the editor's orthographic views
    // depth-test backwards, back geometry winning under a `Less`
    // compare). `forward_world` (world Z = +65336) is forward
    // under `view_mat`'s real `vec3(1,-1,-1)` Z-flip -- matching
    // the perspective test's own same derivation above -- and
    // must land at NDC z ~= 1.0 (far), not 0.0; `backward_world`
    // must land at ~= 0.0 (near). This project's own real run
    // already produces exactly that pairing (verified empirically
    // before writing this assertion, not assumed from the
    // formula) -- an earlier version of this same test got this
    // backwards once already (caught on a real run, see this
    // test's own prior history), so the fix here is a real,
    // checked assertion, not a guess repeated a second time.
    let forward_world = glam::Vec4::new(0.0, 0.0, 65336.0, 1.0);
    let backward_world = glam::Vec4::new(0.0, 0.0, -65336.0, 1.0);
    let forward_ndc_z = (out.modelviewproj_mat * forward_world).z;
    let backward_ndc_z = (out.modelviewproj_mat * backward_world).z;
    assert!(
        (forward_ndc_z - 1.0).abs() < 1e-3,
        "expected the forward ortho direction (UE Z=+65336) to land at NDC z ~= 1.0 (far), \
             got {forward_ndc_z}"
    );
    assert!(
        backward_ndc_z.abs() < 1e-3,
        "expected the backward ortho direction (UE Z=-65336) to land at NDC z ~= 0.0 \
             (near), got {backward_ndc_z}"
    );
}

#[test]
fn frame_uniforms_wireframe_zfar_changes_the_far_plane() {
    // Real bug, caught on review: an earlier version of this test
    // checked a world point at the real wireframe zFar (131072)
    // against a 1e-3 NDC-z tolerance -- that passes even when
    // is_wireframe_zfar is silently ignored and the matrix always
    // uses 65336, because perspective depth is hyperbolic: with
    // near=1, far=65336, a point at z=131072 already projects to
    // NDC z ~= 1.0000077 (empirically computed before relying on
    // it, not assumed), well inside that tolerance regardless of
    // which real zFar the matrix was built with. Comparing
    // proj_mat directly between the two flag settings sidesteps
    // the whole precision trap: the matrices must differ at all
    // if is_wireframe_zfar has any effect, with no NDC-precision
    // question involved.
    let normal = compute_frame_uniforms(&reference_perspective_scene());
    let mut wireframe_scene = reference_perspective_scene();
    wireframe_scene.is_wireframe_zfar = true;
    let wireframe = compute_frame_uniforms(&wireframe_scene);
    assert_ne!(
        normal.proj_mat, wireframe.proj_mat,
        "expected is_wireframe_zfar to produce a genuinely different projection matrix \
             (different zFar), not an identical one"
    );
}

#[test]
fn frame_uniforms_passes_through_scalar_fields_unmodified() {
    let mut scene = reference_perspective_scene();
    scene.gamma = 2.2;
    scene.light_color_intensity = 1.5;
    scene.light_map_intensity = 4.0;
    let out = compute_frame_uniforms(&scene);
    assert_eq!(out.gamma, 2.2);
    assert_eq!(out.light_color_intensity, 1.5);
    assert_eq!(out.light_map_intensity, 4.0);
    // Hardcoded 1.0 unconditionally -- the real source's DXGI
    // interop branch is Windows-GL-only, unreachable here.
    assert_eq!(out.y_scale, 1.0);
    // Not yet populated; see this function's own doc.
    assert_eq!(out.light_space_mat, glam::Mat4::IDENTITY);
}

#[test]
fn frame_uniforms_byte_size_matches_common_wgsl_and_the_buffer_size_comment() {
    // 8 mat4x4<f32> (64 bytes each) + 4 f32 (4 bytes each) = 528,
    // matching common.wgsl's FrameUniforms exactly -- checked here
    // so RenderLoop::set_scene_node's buffer-size doc comment
    // cannot silently drift from the real struct size if a field
    // is ever added or removed.
    assert_eq!(std::mem::size_of::<FrameUniforms>(), 8 * 64 + 4 * 4);
    assert_eq!(std::mem::size_of::<FrameUniforms>(), 528);
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn set_scene_node_creates_and_writes_a_real_uniform_buffer() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device on this machine");
    let mut loop_state = RenderLoop::new();
    assert_eq!(
        loop_state.frame_uniforms_segment_count(),
        0,
        "no segment should exist before the first set_scene_node call"
    );
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    assert_eq!(loop_state.frame_uniforms_segment_count(), 1);
    let buffer_size = loop_state
        .frame_uniforms_segment(0)
        .expect("expected segment 0 to exist after one set_scene_node call")
        .size();
    assert_eq!(buffer_size, std::mem::size_of::<FrameUniforms>() as u64);
    // Real proof the write actually reached the GPU with the
    // right bytes, not just that create_buffer/write_buffer/
    // submit didn't error (caught on review: an earlier version
    // of this test only submitted an empty encoder and polled,
    // which only proves the device didn't error -- it says
    // nothing about whether the uploaded bytes are what
    // compute_frame_uniforms actually produced, and would not
    // have caught a wrong offset/size in queue.write_buffer's own
    // call, or a bug in the unsafe FrameUniforms-to-bytes
    // reinterpretation that call depends on). Copies the real
    // buffer into a MAP_READ staging buffer and compares the
    // mapped bytes against compute_frame_uniforms's own output
    // computed independently here, byte for byte.
    let expected = compute_frame_uniforms(&reference_perspective_scene());
    let expected_bytes = bytemuck::bytes_of(&expected);
    let readback = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame uniforms readback"),
        size: buffer_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_buffer_to_buffer(
        loop_state.frame_uniforms_segment(0).unwrap(),
        0,
        &readback,
        0,
        buffer_size,
    );
    created.queue.submit(std::iter::once(encoder.finish()));
    let (tx, rx) = std::sync::mpsc::channel();
    readback.slice(..).map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed while mapping the readback buffer");
    rx.recv()
        .expect("map_async callback should have fired")
        .expect("mapping the readback buffer should succeed");
    let mapped_bytes: Vec<u8> = readback
        .slice(..)
        .get_mapped_range()
        .expect("buffer should be mapped after a successful map_async")
        .to_vec();
    assert_eq!(
        mapped_bytes, expected_bytes,
        "expected the bytes actually uploaded to the GPU buffer to match \
             compute_frame_uniforms's own real output exactly"
    );
    readback.unmap();
    // A second call must append a *new* segment, not reuse the
    // first one -- the real fix this per-segment redesign exists
    // for (RenderLoop::frame_uniforms_segments's own doc has the
    // full real bug reusing a single shared buffer caused once
    // real draw calls existed). `Buffer: Clone + PartialEq`
    // (confirmed against wgpu's own source,
    // `impl_eq_ord_hash_proxy!(Buffer => .inner)`, before relying
    // on it -- an earlier version of this test tried a
    // `global_id()` method that does not exist on wgpu 30.0.1's
    // real `Buffer` at all, caught by actually building it, not
    // assumed from memory of a different wgpu version's API).
    let first_buffer = loop_state.frame_uniforms_segment(0).unwrap().clone();
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    assert_eq!(loop_state.frame_uniforms_segment_count(), 2);
    assert_eq!(
        loop_state.frame_uniforms_segment(0).unwrap(),
        &first_buffer,
        "expected the first segment to still exist, unchanged, after a second \
             set_scene_node call"
    );
    assert_ne!(
        loop_state.frame_uniforms_segment(1).unwrap(),
        &first_buffer,
        "expected the second set_scene_node call to create a genuinely new segment buffer, \
             not reuse the first one -- the real bug this redesign fixes"
    );
}

// The real test the review that caught the clear-vs-draw-ordering
// bug asked for (Finding B): draw.rs's own
// record_composites_correctly_into_a_shared_unsubmitted_encoder
// only manually *replicates* lock_frame/unlock_frame's own
// reasoning -- it proves SimpleLinePipeline::record composites
// correctly into a hand-built encoder, not that RenderLoop's own
// real lock/unlock/queue code actually does the right thing. This
// test instead drives the real production functions end to end:
// begin_offscreen_frame (the real lock_frame logic, against a
// caller-owned offscreen texture instead of a real OS-backed
// surface -- no literal "offscreen surface" exists in wgpu, and a
// real Surface-backed lock_frame needs a real window, unavailable
// to a Rust #[test] on macOS), RenderLoop::queue_line (the real
// Draw2DLine accumulation path), and unlock_frame (the real flush
// + single combined submit). Only the SceneFrame -> identity
// matrix substitution below is not the literal real path end to
// end -- matching the same known-good technique
// record_composites_correctly_into_a_shared_unsubmitted_encoder's
// own manual replica already uses, for the same reason: a real
// perspective SceneFrame's own modelviewproj_mat is not a simple
// number to predict screen position from by hand, and that is not
// what this test exists to check (compute_frame_uniforms's own
// tests already cover that math).
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_flushes_queued_line_draws_through_the_real_lock_unlock_path() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    // Real lock_frame logic (clear recorded, not submitted).
    // Must come *before* set_scene_node: begin_offscreen_frame
    // clears frame_uniforms_segments at its own start, matching
    // the real engine's own real call order (SetSceneNode always
    // runs between Lock and Unlock, never before Lock) -- an
    // earlier version of this test called set_scene_node first,
    // which begin_offscreen_frame's own clear then silently wiped
    // out, making queue_line drop the line entirely (no segment
    // to tag it with) and the final assertion below fail with the
    // real clear color instead of the real drawn line -- a real
    // bug in this test's own ordering, not in the production
    // code, caught by this test's own failure.
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    // Real production call: creates frame_uniforms_segments[0]
    // via the same real path a real SetSceneNode call uses.
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    // Overwrite modelviewproj_mat (bytes [256..320), the last of
    // FrameUniforms' five leading Mat4 fields -- proj_mat/
    // view_mat/model_mat/modelview_mat/modelviewproj_mat, each 64
    // bytes) with an identity matrix: diagonal floats at relative
    // offsets 0, 20, 40, 60 (column-major Mat4: col0 row0, col1
    // row1, col2 row2, col3 row3), matching the exact technique
    // draw.rs's own manual replica test already uses, for the
    // same reason -- predictable screen-space geometry instead of
    // a real lens projection's own math.
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );

    // Real Draw2DLine accumulation path, raw screen-space points
    // (not pre-transformed -- queue_line's own doc has the real
    // transform). With reference_perspective_scene()'s fx=fy=100,
    // effective_fov_angle=90 (so aspect=1.0, r_proj_z=tan(45)=1.0,
    // rfx2=rfy2=0.02, fx2=fy2=50.0): P1=(0, 50, 1) transforms to
    // (0.02*1*(0-50), 0.02*1*(50-50), 1) = (-1.0, 0.0, 1.0); P2=
    // (50, 50, 1) transforms to (0.0, 0.0, 1.0) -- a green line
    // spanning NDC x in [-1.0, 0.0] once the identity-matrix-
    // substituted modelviewproj_mat above passes those coords
    // straight through to clip space, the left half of the
    // 64px-wide target (Z is irrelevant: the pipeline has no
    // depth attachment).
    loop_state.queue_line([0.0, 50.0, 1.0], [50.0, 50.0, 1.0], 50.0, 50.0, [0.0, 1.0, 0.0, 1.0], 0);
    // Real unlock_frame: flushes the queued line into the frame's
    // own still-unsubmitted encoder (Load mode, after the clear),
    // then submits exactly once. present=false: no real surface
    // to present to anyway (FramePresentable::Offscreen), and
    // this matches a real hit-testing-style Unlock(Blit=0) call.
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    assert_eq!(
        loop_state.counts().presented,
        0,
        "present=false must not count as presented, and Offscreen frames never call \
             queue.present regardless"
    );
    // A second unlock_frame call with no matching lock must report
    // no frame in progress -- proves the first call actually took
    // loop_state.in_progress, not left it behind.
    assert!(!unlock_frame(&created, &mut loop_state, false));

    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    // Left half (inside the queued line's span): must be green --
    // proves RenderLoop::queue_line's real accumulation plus
    // unlock_frame's real flush-then-submit actually reached the
    // GPU, through the real production RenderLoop API, not a
    // manual replica of it.
    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[0u8, 255, 0, 255],
        "expected the line queued via RenderLoop::queue_line and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
    );
    // Right half: must still be the real begin_offscreen_frame
    // clear color -- proves the clear (recorded first, same as a
    // real lock_frame) survived the combined submit alongside the
    // later-recorded draw, through the real production code path.
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected begin_offscreen_frame's own clear pass to survive the real unlock_frame's \
             combined submit outside the drawn line's span, got {right_pixel:?}"
    );
    println!(
        "RenderLoop's real begin_offscreen_frame/queue_line/unlock_frame path confirmed \
             empirically to composite a queued line draw correctly on top of its own clear, in \
             one combined submit, on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_queue_tile_renders_a_real_tile_through_the_real_lock_unlock_path() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop tile offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    // Same real call order and identity-modelviewproj substitution
    // as render_loop_flushes_queued_line_draws_through_the_real_
    // lock_unlock_path above -- that test's own doc has the full
    // reasoning for both.
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );

    // A real 1x1 opaque white texture: with draw_flags=0 (no
    // PF_Masked/PF_Highlighted), tile.wgsl's own fs_main computes
    // apply_poly_flags(texel, 0) * draw_color == texel * draw_color
    // unchanged (common.wgsl's own apply_poly_flags is a no-op
    // passthrough when draw_flags has neither bit set, confirmed
    // by reading it directly) -- a white texel makes the final
    // pixel exactly draw_color, isolating this test from needing
    // to also reason about texture-color multiplication.
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[255, 255, 255, 255],
        crate::texture::TextureOptions::default(),
    );

    // Same real rfx2=rfy2=0.02/fx2=fy2=50.0 derivation as the
    // line test above: X=0,XL=50 -> NDC x in [-1.0, 0.0] (left
    // half of the 64px target), matching that test's own P1/P2
    // exactly so both tests share one hand-verified geometry
    // derivation. Y=49.5,YL=1.0 -> NDC y in [-0.01, 0.01],
    // straddling the single render row's own center symmetrically
    // regardless of wgpu's NDC-to-viewport Y-flip convention
    // (unlike the line test, a *filled* quad needs its own Y-span
    // to actually cover that row's center, not just a degenerate
    // zero-height line at it).
    loop_state.queue_tile(TileDrawRequest {
        cache_id: 99,
        x: 0.0,
        y: 49.5,
        xl: 50.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 1.0,
        vl: 1.0,
        z: 1.0,
        color: [0.0, 1.0, 0.0, 1.0],
        poly_flags: 0,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    });
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop tile offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop tile offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[0u8, 255, 0, 255],
        "expected the tile queued via RenderLoop::queue_tile and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             tile's span, got {right_pixel:?}"
    );
    println!(
        "RenderLoop's real upload_texture/queue_tile/unlock_frame path confirmed \
             empirically to composite a queued tile draw correctly on top of its own clear, on \
             adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_mid_frame_texture_reupload_does_not_retroactively_change_earlier_queued_draws() {
    // The real regression test flush_pending_batches exists for
    // (this crate's own todo list: "re-upload/bRealtimeChanged
    // in-place update path"). Caught on review before Info.
    // bRealtimeChanged-triggered re-upload was ever wired through
    // any real caller, not discovered after it shipped: this
    // crate's own BatchPayload stores a cache_id, resolved against
    // self.texture_cache only later, at actual dispatch time
    // (dispatch_batches's own doc). Without a real flush-before-
    // replace safeguard (SetTexture.cpp:508-515's own real
    // "Shaders[ActiveProgram]->Flush(false);", quoted in flush_
    // pending_batches's own doc), re-uploading a texture under the
    // SAME cache_id mid-frame would let an EARLIER-queued draw
    // retroactively pick up the LATER re-upload's new content.
    // This test queues a real tile against cache_id 99 while it is
    // still red, re-uploads cache_id 99 as blue, then queues a
    // SECOND real tile against the same cache_id 99 -- the
    // earlier tile must still read back red, the later one blue.
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop mid-frame reupload offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::GREEN);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );

    // Same real white draw_color convention as the plain tile test
    // above -- isolates this test from needing to also reason
    // about texture-color multiplication, white * texel == texel.
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    // Same real X=0,XL=50 -> NDC x in [-1.0, 0.0] (left half)
    // geometry as render_loop_queue_tile_renders_a_real_tile_
    // through_the_real_lock_unlock_path's own hand-verified
    // derivation above.
    loop_state.queue_tile(TileDrawRequest {
        cache_id: 99,
        x: 0.0,
        y: 49.5,
        xl: 50.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 1.0,
        vl: 1.0,
        z: 1.0,
        color: [1.0, 1.0, 1.0, 1.0],
        poly_flags: 0,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    });

    // Real mid-frame re-upload under the SAME cache_id -- the one
    // call this whole test exists to prove is safe. Must trigger
    // RenderLoop::flush_pending_batches internally (cache_id 99 is
    // already resident), dispatching the tile queued above using
    // the still-red texture before this call's own blue bytes ever
    // reach self.texture_cache.
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[0, 0, 255, 255],
        crate::texture::TextureOptions::default(),
    );

    // Same real symmetric formula as the left half, X=50,XL=50 ->
    // NDC x in [0.0, 1.0] (right half): rfx2*(px-fx2) with
    // rfx2=0.02, fx2=50.0 gives 0.02*(50-50)=0 at the left edge
    // and 0.02*(100-50)=1.0 at the right edge.
    loop_state.queue_tile(TileDrawRequest {
        cache_id: 99,
        x: 50.0,
        y: 49.5,
        xl: 50.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 1.0,
        vl: 1.0,
        z: 1.0,
        color: [1.0, 1.0, 1.0, 1.0],
        poly_flags: 0,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    });

    loop_state.clear_texture_cache(&created);
    assert!(
        !loop_state.is_texture_cached(99),
        "renderer flush must evict the resident texture after draining queued draws"
    );

    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop mid-frame reupload offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop mid-frame reupload offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected the EARLIER-queued tile (left half) to still read back red -- the texture \
             it referenced at queue time, not the blue it was later re-uploaded as mid-frame, \
             got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected the LATER-queued tile (right half), queued after the mid-frame re-upload, \
             to read back blue, got {right_pixel:?}"
    );
    println!(
        "RenderLoop::flush_pending_batches confirmed empirically: a real mid-frame texture \
             re-upload under the same cache_id does not retroactively change an earlier-queued \
             draw's own already-resolved texture content -- earlier geometry stayed red, later \
             geometry became blue, on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_queue_point_renders_a_real_point_through_the_real_lock_unlock_path() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop point offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    // Same real call order and identity-modelviewproj substitution
    // as render_loop_flushes_queued_line_draws_through_the_real_
    // lock_unlock_path above.
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );

    // Same real rfx2=rfy2=0.02/fx2=fy2=50.0 derivation as the
    // line/tile tests above. X1=0.5,X2=49.5 -> (after the real
    // +-0.5 inset/expansion point_quad_corners applies) NDC x in
    // [-1.0, 0.0], the same left-half span every other offscreen
    // test in this file uses, not a coincidence: X1-0.5=0,
    // X2+0.5=50, matching the line test's own raw P1.X=0/P2.X=50
    // exactly. Y1=Y2=50 -> Y1-0.5=49.5/Y2+0.5=50.5, straddling the
    // single render row's own center the same way the tile test's
    // own Y=49.5/YL=1.0 does. Hand-computed independently (scratch
    // Python) before relying on it: top_left=(-1.0,-0.01,1),
    // top_right=(0.0,-0.01,1), bottom_right=(0.0,0.01,1),
    // bottom_left=(-1.0,0.01,1).
    loop_state.queue_point(0.5, 50.0, 49.5, 50.0, 1.0, 50.0, 50.0, [0.0, 1.0, 0.0], 0);
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop point offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop point offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[0u8, 255, 0, 255],
        "expected the point queued via RenderLoop::queue_point and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             point's span, got {right_pixel:?}"
    );
    println!(
        "RenderLoop's real queue_point/unlock_frame path confirmed empirically to \
             composite a queued point draw correctly on top of its own clear, on adapter {:?} \
             backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
fn flash_quad_corners_cover_the_viewport_at_any_size() {
    // scene_rfx2_rfy2 with effective_fov 90 gives RProjZ = 1 and
    // aspect = fy / fx (XOpenGL.cpp:1820). flash_quad_corners scales by
    // the viewport size, which cancels against rfx2/rfy2, so the corners
    // are (+-1, +-aspect, 1) for any size. A square and a wide viewport:
    // a viewport term that fails to cancel shows up as a corner mismatch.
    let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
    for (fx, fy) in [(100.0_f32, 100.0_f32), (200.0, 100.0)] {
        let scene = SceneFrame { fx, fy, ..reference_perspective_scene() };
        let (rfx2, rfy2) = scene_rfx2_rfy2(&scene);
        let aspect = fy / fx;
        let c = draw::flash_quad_corners(rfx2, rfy2, fx, fy);
        let check = |name: &str, got: [f32; 3], want: [f32; 3]| {
            assert!(close(got, want), "fx={fx} fy={fy} {name}: got {got:?}, want {want:?}");
        };
        check("top_left", c.top_left, [-1.0, -aspect, 1.0]);
        check("top_right", c.top_right, [1.0, -aspect, 1.0]);
        check("bottom_right", c.bottom_right, [1.0, aspect, 1.0]);
        check("bottom_left", c.bottom_left, [-1.0, aspect, 1.0]);
    }
}

#[test]
fn queue_end_flash_without_an_open_frame_queues_nothing_and_reports_false() {
    // The C++ caller counts and logs only a true return, so a rejected
    // flash must return false and leave no batch or segment behind.
    // last_scene is set, so only the open-frame gate can reject it.
    let mut loop_state = RenderLoop::new();
    loop_state.last_scene = Some(reference_perspective_scene());
    assert!(!loop_state.queue_end_flash([1.0, 0.0, 0.0, 0.5]));
    assert!(loop_state.batches.is_empty());
    assert_eq!(loop_state.frame_uniforms_segment_count(), 0);
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_2d_point_in_a_frame_without_set_scene_node_matches_the_frame_that_set_it() {
    // XOpenGL reuses the last SetSceneNode projection for 2D draws in
    // frames that skip DrawWorld. Frame 2 never calls set_scene_node, so
    // its point must render exactly as frame 1's point did. Before the
    // frame-start seed, frame 2 silently dropped the point.
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop 2D cross-frame test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let draw_point = |loop_state: &mut RenderLoop| {
        loop_state.queue_point(0.5, 50.0, 49.5, 50.0, 1.0, 50.0, 50.0, [0.0, 1.0, 0.0], 0);
    };

    // Frame 1 sets the scene and draws the point.
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    draw_point(&mut loop_state);
    assert!(unlock_frame(&created, &mut loop_state, false), "expected unlock_frame to end frame 1");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");
    let frame_with_scene = read_64px_row(&created, &render_target);

    // Frame 2 never calls set_scene_node; it inherits frame 1's projection.
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    draw_point(&mut loop_state);
    assert!(unlock_frame(&created, &mut loop_state, false), "expected unlock_frame to end frame 2");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");
    let frame_without_scene = read_64px_row(&created, &render_target);

    let is_green = |px: &[u8; 4]| px[1] >= 250 && px[0] <= 5 && px[2] <= 5;
    let green_in_frame_1 = frame_with_scene.as_chunks::<4>().0.iter().filter(|px| is_green(px)).count();
    assert!(green_in_frame_1 > 0, "frame 1 point must cover at least one pixel, or this test proves nothing");
    assert_eq!(
        frame_without_scene, frame_with_scene,
        "a 2D point drawn in a frame without set_scene_node must match the frame that set it"
    );
}

/// Clears a 64x1 target to blue, queues one EndFlash quad through the
/// real `set_scene_node` projection (no matrix substitution: XOpenGL's
/// simple shader also applies `modelviewprojMat`, DrawSimple_GLSL.cpp:38),
/// and returns the row as RGBA8 bytes.
fn flash_row_over_blue_clear(color: [f32; 4]) -> Vec<u8> {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop end_flash blend test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    assert!(
        loop_state.queue_end_flash(color),
        "expected queue_end_flash to queue with a scene and an open frame"
    );
    assert!(
        unlock_frame(&created, &mut loop_state, false),
        "expected unlock_frame to find the frame begin_offscreen_frame began"
    );
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    read_64px_row(&created, &render_target)
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_end_flash_blends_fog_over_the_frame_with_one_minus_src_alpha() {
    // Fog (1,0,0) at alpha 0.5 over the blue clear. PF_Highlighted is
    // (One, OneMinusSrcAlpha), so dst = src + dst * (1 - a) = (1, 0, 0.5).
    // A SrcAlpha blend would give (0.5, 0, 0.5); ignoring alpha, (1, 0, 0).
    // Every pixel, including the edges at x=0 and x=63, must be covered.
    let row = flash_row_over_blue_clear([1.0, 0.0, 0.0, 0.5]);
    for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
        assert!(
            px[0] >= 253 && px[1] <= 2 && (126..=130).contains(&px[2]),
            "pixel {x} expected fog-over-blue (255, 0, ~128), got {px:?}"
        );
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_end_flash_with_zero_fog_halves_the_frame_at_alpha_half() {
    // Zero fog at alpha 0.5: dst = 0 + dst * (1 - 0.5) = (0, 0, ~128).
    // Confirms the blend multiplies the frame rather than replacing it.
    let row = flash_row_over_blue_clear([0.0, 0.0, 0.0, 0.5]);
    for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
        assert!(
            px[0] <= 2 && px[1] <= 2 && (126..=130).contains(&px[2]),
            "pixel {x} expected blue halved to (0, 0, ~128), got {px:?}"
        );
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_end_flash_without_set_scene_node_this_frame_uses_last_scene() {
    // DrawWorld can be skipped on a frame while EndFlash still fires.
    // The previous frame's SetSceneNode projection is what XOpenGL reuses
    // (stored RProjZ), so the flash must still queue and blend here.
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop end_flash last_scene test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    // Frame 1 sets a 60-degree scene, then ends. This records last_scene.
    // RProjZ = tan(30 deg) ~= 0.577: the real projection maps the flash
    // quad corners to NDC +-1 exactly; identity would not.
    let mut scene = reference_perspective_scene();
    scene.effective_fov_angle = 60.0;
    scene.viewport_fov_angle = 60.0;
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &scene);
    assert!(unlock_frame(&created, &mut loop_state, false), "expected unlock_frame to end frame 1");

    // Frame 2 has no set_scene_node. The frame-start seed must give the
    // flash frame 1's real projection. At 60 degrees RProjZ ~= 0.577, so
    // an identity matrix would leave the screen edges blue; the real
    // projection covers every pixel. No test-side matrix override.
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    assert!(
        loop_state.queue_end_flash([1.0, 0.0, 0.0, 0.5]),
        "expected queue_end_flash to queue from the frame-start seed"
    );
    assert!(unlock_frame(&created, &mut loop_state, false), "expected unlock_frame to end frame 2");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let row = read_64px_row(&created, &render_target);
    for x in 0..64 {
        let px = &row[x * 4..x * 4 + 4];
        assert!(
            px[0] >= 253 && px[1] <= 2 && (126..=130).contains(&px[2]),
            "pixel {x} expected fog-over-blue (255, 0, ~128), got {px:?}"
        );
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_queue_triangles_renders_a_real_mesh_through_the_real_lock_unlock_path() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop triangles offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    // Same real call order and identity-modelviewproj substitution
    // as the tile/point tests above -- light_color_intensity at
    // byte 520 set to 1.0 (neutral), same real reasoning as
    // gouraud_pipeline_renders_a_real_textured_triangle_mesh_
    // into_an_offscreen_texture's own doc (draw.rs).
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        520,
        &1.0f32.to_le_bytes(),
    );
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );

    // Real GouraudVertex coords pass straight through to
    // modelviewproj_mat with no RFX2/FX2 screen-to-clip transform
    // at all (unlike Tile/Point/Line) -- queue_triangles' own doc
    // and GouraudVertex's own doc both have the full real
    // citation for why. Direct NDC quad (two triangles, matching
    // the real BufferVert's own per-vertex extraction shape):
    // left half of the 64px target, same established visual
    // convention as every other RenderLoop end-to-end test here.
    let light_color = [1.0, 1.0, 1.0, 1.0];
    let fog_color = [0.0, 0.0, 0.0, 0.0];
    let vertices = [
        draw::GouraudVertexInput {
            coords: [-1.0, -1.0, 0.0],
            tex_coords: [0.0, 1.0],
            light_color,
            fog_color,
        },
        draw::GouraudVertexInput { coords: [0.0, -1.0, 0.0], tex_coords: [1.0, 1.0], light_color, fog_color },
        draw::GouraudVertexInput { coords: [0.0, 1.0, 0.0], tex_coords: [1.0, 0.0], light_color, fog_color },
        draw::GouraudVertexInput {
            coords: [-1.0, -1.0, 0.0],
            tex_coords: [0.0, 1.0],
            light_color,
            fog_color,
        },
        draw::GouraudVertexInput { coords: [0.0, 1.0, 0.0], tex_coords: [1.0, 0.0], light_color, fog_color },
        draw::GouraudVertexInput { coords: [-1.0, 1.0, 0.0], tex_coords: [0.0, 0.0], light_color, fog_color },
    ];
    loop_state.queue_triangles(
        TrianglesDrawRequest {
            cache_id: 99,
            poly_flags: 0,
            u_scale: 1.0,
            v_scale: 1.0,
            texture_alpha: None,
            diffuse: None,
        },
        &vertices,
    );
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop triangles offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop triangles offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected the mesh queued via RenderLoop::queue_triangles and flushed by the real \
             unlock_frame to actually render, got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             mesh's span, got {right_pixel:?}"
    );
    println!(
        "RenderLoop's real upload_texture/queue_triangles/unlock_frame path confirmed \
             empirically to composite a queued triangle mesh draw correctly on top of its own \
             clear, on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_queue_complex_surface_renders_a_real_surface_through_the_real_lock_unlock_path() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop complex offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let newest_segment = loop_state.frame_uniforms_segment_count() - 1;
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(newest_segment).unwrap(),
        256,
        &identity_diagonal,
    );
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(newest_segment).unwrap(),
        520,
        &1.0f32.to_le_bytes(),
    );
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );

    // No real light-map/fog-map (request.light_map/fog_map both
    // None below) -- deliberately exercises RenderLoop::dummy_
    // texture's own real lazy-creation path, not just the
    // already-proven-elsewhere real-texture path. Same trivial
    // identity x_axis/y_axis UV mapping as the draw.rs-level
    // ComplexPipeline test above (a 1x1 texture makes the exact
    // UV value irrelevant to the sampled color).
    let vertices = [
        draw::ComplexVertexInput { coords: [-1.0, -1.0, 0.0] },
        draw::ComplexVertexInput { coords: [0.0, -1.0, 0.0] },
        draw::ComplexVertexInput { coords: [0.0, 1.0, 0.0] },
        draw::ComplexVertexInput { coords: [-1.0, -1.0, 0.0] },
        draw::ComplexVertexInput { coords: [0.0, 1.0, 0.0] },
        draw::ComplexVertexInput { coords: [-1.0, 1.0, 0.0] },
    ];
    loop_state.queue_complex_surface(
        ComplexSurfaceDrawRequest {
            diffuse: ComplexTextureLayer { cache_id: 99, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0 },
            light_map: None,
            fog_map: None,
            poly_flags: 0,
            texture_fields: Some((1.0, 0.0, 1.0)),
            c_alpha: 255,
            x_axis: [1.0, 0.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0, 0.0],
        },
        &vertices,
    );
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop complex offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop complex offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected the surface queued via RenderLoop::queue_complex_surface and flushed by \
             the real unlock_frame to actually render (including the real dummy-texture path \
             for the absent light-map/fog-map), got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected begin_offscreen_frame's own clear pass to survive outside the drawn \
             surface's span, got {right_pixel:?}"
    );
    println!(
        "RenderLoop's real upload_texture/queue_complex_surface/unlock_frame path (no real \
             light-map/fog-map -- exercising the real dummy-texture path) confirmed \
             empirically to composite a queued complex surface draw correctly on top of its \
             own clear, on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// The real regression test the ordered Vec<Batch> design exists
// for (this crate's own todo list: "use one ordered Vec<Batch...>
// ... not separate per-primitive-type queues flushed in a fixed
// order -- interleaved real draw calls must composite in real
// call order"). Queues a tile FIRST, then a line SECOND, both
// opaque, both covering the identical screen-space region --
// real call order means the line (queued later) must win the
// overlap, painting over the tile, not the other way around. A
// hypothetical fixed-kind-order flush (all tiles, then all lines,
// or vice versa, regardless of real queue order) would get this
// backwards for exactly this input. Negative control: temporarily
// sorted RenderLoop::batches by kind (Lines before Tiles) before
// the flush loop, confirmed this test then fails (red, not
// green), reverted.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_composites_interleaved_line_and_tile_draws_in_real_call_order() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop interleave offscreen test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[255, 255, 255, 255],
        crate::texture::TextureOptions::default(),
    );

    // Queued first: an opaque RED tile, same geometry as render_
    // loop_queue_tile_renders_a_real_tile_through_the_real_lock_
    // unlock_path above (NDC x in [-1.0, 0.0], y straddling 0).
    loop_state.queue_tile(TileDrawRequest {
        cache_id: 99,
        x: 0.0,
        y: 49.5,
        xl: 50.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 1.0,
        vl: 1.0,
        z: 1.0,
        color: [1.0, 0.0, 0.0, 1.0],
        poly_flags: 0,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    });
    // Queued second: an opaque GREEN line covering the identical
    // NDC x in [-1.0, 0.0] region (same P1/P2 as the plain line
    // test above). Both SimpleLinePipeline and TilePipeline use
    // blend: None (replace, not blend) -- whichever actually
    // renders *last* wins the overlap outright, an unambiguous
    // test oracle for real call-order compositing.
    loop_state.queue_line([0.0, 50.0, 1.0], [50.0, 50.0, 1.0], 50.0, 50.0, [0.0, 1.0, 0.0, 1.0], 0);
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock);
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop interleave offscreen test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop interleave offscreen test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let overlap_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        overlap_pixel,
        &[0u8, 255, 0, 255],
        "expected the line (queued SECOND) to win the overlap with the tile (queued \
             FIRST), proving real call order, not primitive kind, decides final compositing; \
             got {overlap_pixel:?} -- red here would mean tiles are being flushed after lines \
             regardless of real queue order"
    );
    println!(
        "RenderLoop confirmed empirically to composite interleaved tile-then-line draws in \
             real call order (the line queued second wins the overlap), on adapter {:?} \
             backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// The real regression test the per-segment redesign exists for:
// two SetSceneNode calls in one frame, each with a genuinely
// different modelviewproj_mat, with one line queued under each --
// proving each line is drawn with *its own* segment's matrices,
// not whichever SetSceneNode call happened to run last (the real
// bug this redesign fixes: RenderLoop::frame_uniforms_segments's
// own doc has the full reasoning).
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_draws_each_queued_line_with_its_own_segments_matrices() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("multi-segment test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    // Real lock_frame logic, clear BLACK (distinct from both
    // lines' own real colors below).
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLACK);

    // Segment 0: identity modelviewproj_mat (same real technique
    // as render_loop_flushes_queued_line_draws_through_the_real_
    // lock_unlock_path above).
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );
    // Green line queued under segment 0: P1=(0,50,1), P2=(50,50,1)
    // -> pre-matrix coords (-1,0,1)-(0,0,1) (same real derivation
    // as the single-segment test above) -> under identity, spans
    // NDC x in [-1.0, 0.0] (left half, pixels 0-31).
    loop_state.queue_line([0.0, 50.0, 1.0], [50.0, 50.0, 1.0], 50.0, 50.0, [0.0, 1.0, 0.0, 1.0], 0);

    // Segment 1: a genuinely different modelviewproj_mat -- same
    // identity diagonal except m00 = -1.0 instead of 1.0 (flips X
    // only; m33 stays 1.0, so the homogeneous divide is still by
    // w=1, not also flipped -- confirmed by hand before relying
    // on it: a point at pre-matrix x=-1 maps to x=-1*-1=1, a point
    // at x=0 maps to x=0*-1=0, so a line spanning [-1,0] under
    // identity spans [0,1] under this matrix instead).
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut x_flip_diagonal = identity_diagonal;
    x_flip_diagonal[0..4].copy_from_slice(&(-1.0f32).to_le_bytes());
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &x_flip_diagonal,
    );
    // Red line queued under segment 1: the exact same raw screen
    // coords as the green line above -- only the segment's own
    // matrix differs, isolating this test to that one real
    // variable. Under the X-flip matrix, spans NDC x in [0.0,
    // 1.0] (right half, pixels 32-63).
    loop_state.queue_line([0.0, 50.0, 1.0], [50.0, 50.0, 1.0], 50.0, 50.0, [1.0, 0.0, 0.0, 1.0], 0);

    unlock_frame(&created, &mut loop_state, false);
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("multi-segment test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("multi-segment test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[0u8, 255, 0, 255],
        "expected the segment-0 (identity matrix) line to render green in the left half, \
             got {left_pixel:?} -- a wrong value here means it was drawn with the wrong \
             segment's matrix"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[255u8, 0, 0, 255],
        "expected the segment-1 (X-flip matrix) line to render red in the right half, got \
             {right_pixel:?} -- a wrong value here means it was drawn with the wrong segment's \
             matrix"
    );
    println!(
        "RenderLoop confirmed empirically to draw each queued line with its own real \
             segment's matrices, not whichever SetSceneNode call happened to run last, on \
             adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// The real regression test the MAX_DRAWS chunking fix exists for:
// queues draw::MAX_DRAWS (256) "filler" lines, all landing on the
// left half of the target, forcing unlock_frame's own flush to
// chunk -- then one more line (the 257th, the real first line of
// the second chunk) at a distinct, non-overlapping position.
// Proves the 257th line actually renders (an earlier version of
// this crate's own flush logic silently dropped every line past
// MAX_DRAWS in a given segment -- caught on review, fixed, this
// is the real regression test for that fix, not present before).
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn render_loop_chunks_more_than_max_draws_lines_instead_of_dropping_them() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("max-draws chunking test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLACK);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );
    // draw::MAX_DRAWS (256, private to the draw module) filler
    // lines, all P1=(0,50,1)-P2=(50,50,1) (left half, NDC x in
    // [-1.0, 0.0], same real derivation as the other RenderLoop
    // tests above) -- forces exactly one chunk flush inside
    // unlock_frame.
    for _ in 0..draw::MAX_DRAWS {
        loop_state.queue_line([0.0, 50.0, 1.0], [50.0, 50.0, 1.0], 50.0, 50.0, [0.0, 0.0, 1.0, 1.0], 0);
    }
    // The 257th line: P1=(50,50,1)-P2=(100,50,1) -> NDC x in
    // [0.0, 1.0] (right half, hand-verified independently before
    // relying on it, not assumed from the left-half case alone),
    // a genuinely different, non-overlapping position from every
    // filler line above.
    loop_state.queue_line([50.0, 50.0, 1.0], [100.0, 50.0, 1.0], 50.0, 50.0, [0.0, 1.0, 0.0, 1.0], 0);
    unlock_frame(&created, &mut loop_state, false);
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("max-draws chunking test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("max-draws chunking test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let filler_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        filler_pixel,
        &[0u8, 0, 255, 255],
        "expected a filler-line pixel (left half) to read back blue, got {filler_pixel:?}"
    );
    let chunked_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        chunked_pixel,
        &[0u8, 255, 0, 255],
        "expected the 257th line (the real first line of the second chunk) to actually \
             render green, got {chunked_pixel:?} -- a black (clear-color) result here would \
             mean lines past MAX_DRAWS are still being silently dropped"
    );
    println!(
        "RenderLoop confirmed empirically to chunk more than MAX_DRAWS queued lines into \
             multiple record() calls instead of dropping the excess, on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
fn windows_prefers_hardware_dx12_then_vulkan_and_keeps_software_renderers_last() {
    use wgpu::{Backend, DeviceType};
    let rank =
        |name: &str, vendor, device, kind, backend| windows_adapter_rank(name, vendor, device, kind, backend);
    let mut adapters = [
        (
            "Microsoft Basic Render Driver",
            rank("Microsoft Basic Render Driver", 0x1414, 0x8c, DeviceType::Cpu, Backend::Dx12),
        ),
        // OpenGL over the D3D12 software rasterizer reports itself as "Other".
        ("GL on WARP", rank("D3D12 (Microsoft Basic Render Driver)", 0, 0, DeviceType::Other, Backend::Gl)),
        (
            "integrated Vulkan",
            rank("Intel(R) UHD Graphics", 0x8086, 0x9a49, DeviceType::IntegratedGpu, Backend::Vulkan),
        ),
        (
            "discrete GL",
            rank("NVIDIA GeForce RTX 4070/PCIe/SSE2", 0x10de, 0x2786, DeviceType::Other, Backend::Gl),
        ),
        (
            "discrete Vulkan",
            rank("NVIDIA GeForce RTX 4070", 0x10de, 0x2786, DeviceType::DiscreteGpu, Backend::Vulkan),
        ),
        (
            "integrated DX12",
            rank("Intel(R) UHD Graphics", 0x8086, 0x9a49, DeviceType::IntegratedGpu, Backend::Dx12),
        ),
        (
            "discrete DX12",
            rank("NVIDIA GeForce RTX 4070", 0x10de, 0x2786, DeviceType::DiscreteGpu, Backend::Dx12),
        ),
        (
            "virtual DX12",
            rank("Parallels Display Adapter (WDDM)", 0x1ab8, 0x10, DeviceType::VirtualGpu, Backend::Dx12),
        ),
    ];
    adapters.sort_by_key(|(_, rank)| *rank);
    let order: Vec<&str> = adapters.iter().map(|(label, _)| *label).collect();
    assert_eq!(
        order,
        [
            "discrete DX12",
            "discrete Vulkan",
            "integrated DX12",
            "integrated Vulkan",
            "virtual DX12",
            "discrete GL",
            "Microsoft Basic Render Driver",
            "GL on WARP",
        ]
    );
    assert!(
        rank("llvmpipe (LLVM 17.0.6, 256 bits)", 0x10005, 0, DeviceType::Other, Backend::Vulkan).software
    );
}

// Needs a real GPU adapter. CI runners (ci.yml) have none. Run with
// `cargo test -p hp2-wgpu -- --ignored`. Don't make it pass when no
// adapter is found: that would hide real failures on machines that
// do have one.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn request_adapter_sync_finds_a_real_adapter_on_this_machine() {
    let result = request_adapter_sync(BackendChoice::Auto);
    assert!(result.is_some(), "expected a real GPU adapter to be available");
    let (name, backend) = result.unwrap();
    assert!(!name.is_empty(), "adapter name should not be empty");
    println!("found adapter {name:?} backend {}", backend_name(backend));
}

// Same #[ignore] reasoning as above. Proves genuine device
// communication, not just that a handle type-checks: device.limits()
// is asserted equal to the adapter's own limits (not merely nonzero
// -- a nonzero check alone would pass for the fixed Limits::default()
// baseline too, proving nothing hardware-specific), and a real (if
// empty) command buffer is submitted and polled for actual
// completion.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn create_device_sync_produces_a_working_device() {
    let result = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>);
    assert!(result.is_some(), "expected a real device to be created");
    let created = result.unwrap();
    assert!(!created.adapter_name.is_empty());
    assert_eq!(
        created.device.limits(),
        created.adapter_limits,
        "the device must report exactly the limits it was created with"
    );
    let encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    created.queue.submit(std::iter::once(encoder.finish()));
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    println!(
        "created device on adapter {:?} backend {}, max_texture_dimension_2d={}, \
             TEXTURE_COMPRESSION_BC granted={}",
        created.adapter_name,
        backend_name(created.backend),
        created.adapter_limits.max_texture_dimension_2d,
        created.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    );
}

// Proves an explicit BackendChoice is genuinely honored end to
// end, not silently treated as Auto -- discriminates correctly
// on this machine regardless of whether a real GL adapter exists
// here or not (caught on review: an earlier version of this test
// used `BackendChoice::Metal`, which this machine's `Auto` would
// also pick, so it could not tell "the choice was honored" apart
// from "Auto happened to land on the same backend anyway"; a
// second version then tried `enumerate_adapters` to work around
// that, more complex than necessary). The real, simpler proof:
// `BackendChoice::Gl` is a backend `Auto` (`Backends::PRIMARY |
// Backends::GL`) would only ever fall back to, never prefer over
// Metal on this machine -- so if the explicit choice were
// silently ignored and treated as Auto, this call would return
// `Some(Metal)`. `None` (genuinely no GL adapter) or
// `Some(Gl)` (a GL adapter that really exists) both correctly
// prove the choice reached `to_wgpu`/`build_instance`; only
// `Some(Metal)` (or any other backend) would mean it did not.
// This machine genuinely has no GL adapter (confirmed by
// actually running this test and reading the real `None` result,
// not assumed): not because Apple removed OpenGL -- the
// framework still ships on macOS -- but because wgpu's own GL
// backend goes through EGL/ANGLE on every platform, and macOS has
// neither present by default (an earlier version of this comment
// said "Apple deprecated and removed OpenGL support", which
// overstated the real cause -- corrected on review). This also
// means the real `Backends::GL`-only retry inside
// `create_device_sync` genuinely runs and genuinely fails here
// too (`choice` is `Gl` already, so the retry is skipped per its
// own doc -- this call exercises the no-retry-when-already-Gl
// branch specifically, not the retry path itself).
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn create_device_sync_honors_an_explicit_backend_choice() {
    let result = create_device_sync(BackendChoice::Gl, None::<HeadlessSurfaceCreator>);
    match result {
        None => println!(
            "BackendChoice::Gl genuinely found no adapter on this machine -- correct \
                 discriminating result: Auto would have returned Some(Metal) instead if the \
                 explicit choice had been silently ignored"
        ),
        Some(created) => {
            assert_eq!(
                created.backend,
                wgpu::Backend::Gl,
                "expected BackendChoice::Gl to either find no adapter at all, or a real Gl \
                     one -- Some(Metal) specifically would mean the explicit choice was \
                     silently ignored and treated as Auto instead"
            );
            println!(
                "BackendChoice::Gl honored: created device on adapter {:?} backend {}",
                created.adapter_name,
                backend_name(created.backend)
            );
        }
    }
}

#[test]
fn backend_name_covers_every_plan_named_backend() {
    assert_eq!(backend_name(wgpu::Backend::Metal), "Metal");
    assert_eq!(backend_name(wgpu::Backend::Vulkan), "Vulkan");
    assert_eq!(backend_name(wgpu::Backend::Dx12), "Dx12");
    assert_eq!(backend_name(wgpu::Backend::Gl), "Gl");
    assert_eq!(backend_name(wgpu::Backend::BrowserWebGpu), "BrowserWebGpu");
}

#[test]
fn resolve_present_mode_uses_the_requested_mode_when_supported() {
    let supported = [wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate, wgpu::PresentMode::FifoRelaxed];
    assert_eq!(resolve_present_mode(wgpu::PresentMode::Immediate, &supported), wgpu::PresentMode::Immediate);
    assert_eq!(
        resolve_present_mode(wgpu::PresentMode::FifoRelaxed, &supported),
        wgpu::PresentMode::FifoRelaxed
    );
    assert_eq!(resolve_present_mode(wgpu::PresentMode::Fifo, &supported), wgpu::PresentMode::Fifo);
}

#[test]
fn resolve_present_mode_falls_back_to_fifo_when_unsupported() {
    // A real, not hypothetical, case: Fifo is the only mode wgpu
    // guarantees everywhere, so a surface whose own real
    // capabilities list only Fifo is a real condition, not a
    // contrived empty slice.
    let fifo_only = [wgpu::PresentMode::Fifo];
    assert_eq!(
        resolve_present_mode(wgpu::PresentMode::Immediate, &fifo_only),
        wgpu::PresentMode::Fifo,
        "expected an unsupported Immediate request to fall back to Fifo"
    );
    assert_eq!(
        resolve_present_mode(wgpu::PresentMode::FifoRelaxed, &fifo_only),
        wgpu::PresentMode::Fifo,
        "expected an unsupported FifoRelaxed request to fall back to Fifo"
    );
    // Even an empty supported list (degenerate, but not a panic
    // case) must fall back, not index out of bounds or crash.
    assert_eq!(resolve_present_mode(wgpu::PresentMode::Fifo, &[]), wgpu::PresentMode::Fifo);
}

#[test]
fn surface_color_format_is_linear_unless_srgb_is_requested() {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba16Float};
    // Preferred sRGB format, linear twin available: linear by default.
    let caps = [Bgra8UnormSrgb, Bgra8Unorm, Rgba16Float];
    assert_eq!(surface_color_format(&caps, false), Some(Bgra8Unorm));
    assert_eq!(surface_color_format(&caps, true), Some(Bgra8UnormSrgb));
    // Preferred linear format: sRGB twin chosen only on request.
    let caps = [Bgra8Unorm, Bgra8UnormSrgb];
    assert_eq!(surface_color_format(&caps, false), Some(Bgra8Unorm));
    assert_eq!(surface_color_format(&caps, true), Some(Bgra8UnormSrgb));
    // Wanted twin unsupported: keep the preferred format.
    assert_eq!(surface_color_format(&[Bgra8UnormSrgb], false), Some(Bgra8UnormSrgb));
    assert_eq!(surface_color_format(&[Rgba16Float], true), Some(Rgba16Float));
    assert_eq!(surface_color_format(&[], false), None);
}

// Pins the Rust half of the real C++/Rust FFI contract
// (`BackendChoice::from_ffi_discriminant`'s own doc: `WgpuDrv.cpp`'s
// `StaticConstructor` registers a UEnum with members in exactly
// this order, 0=Auto..4=Gl). This test only exercises the Rust
// side -- it cannot by itself catch a future reorder of
// `WgpuDrv.cpp`'s own `Backends->Names` array, which would still
// pass this test while silently selecting the wrong backend from
// a correctly-set ini value (an earlier version of this comment
// overclaimed "either side"; corrected on review). Keep the two
// orders in sync by hand; no automated cross-language check exists
// for this. No GPU needed.
#[test]
fn from_ffi_discriminant_matches_the_real_ue1_enum_order() {
    assert_eq!(BackendChoice::from_ffi_discriminant(0), Some(BackendChoice::Auto));
    assert_eq!(BackendChoice::from_ffi_discriminant(1), Some(BackendChoice::Metal));
    assert_eq!(BackendChoice::from_ffi_discriminant(2), Some(BackendChoice::Vulkan));
    assert_eq!(BackendChoice::from_ffi_discriminant(3), Some(BackendChoice::Dx12));
    assert_eq!(BackendChoice::from_ffi_discriminant(4), Some(BackendChoice::Gl));
    assert_eq!(
        BackendChoice::from_ffi_discriminant(5),
        None,
        "expected an out-of-range discriminant (one past the real UEnum's last member) to \
             return None, not silently wrap to a valid variant"
    );
    assert_eq!(BackendChoice::from_ffi_discriminant(u32::MAX), None);
}

// Plan's own V2 verification: "cargo test -p hp2-wgpu validates
// every .wgsl via naga". No GPU adapter needed -- parsing and
// validating WGSL is pure CPU-side work naga does without touching
// any backend, so this runs in CI (ci.yml's runners have no GPU)
// unlike the two #[ignore]d tests above. Iterates
// `src/shaders/*.wgsl` by directory listing rather than naming
// `simple.wgsl` specifically, so a future shader file can't skip
// validation just by existing without a matching test update; a
// non-empty-directory assertion guards against an empty glob
// silently "passing".
//
// Capabilities::empty(), not ::default(): checked naga's own
// source (naga-30.0.1/src/valid/mod.rs's `impl Default for
// Capabilities`) before relying on either -- `default()` is
// `MULTISAMPLED_SHADING | CUBE_ARRAY_TEXTURES`, not an
// empty/no-extensions baseline as an earlier version of this
// comment wrongly claimed (caught on review). `empty()` is the
// real conservative choice, and the right one for this plan: it
// matches baseline WebGPU with no optional capabilities assumed,
// so a shader that accidentally relies on a native-only capability
// fails here instead of surfacing later as a Phase 8 web-target
// regression.
#[test]
fn every_wgsl_shader_parses_and_validates() {
    fn validate(label: &str, source: &str) {
        let module =
            naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{label} failed to parse: {e}"));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::default(),
            naga::valid::Capabilities::empty(),
        );
        validator.validate(&module).unwrap_or_else(|e| panic!("{label} failed naga validation: {e}"));
    }

    let shader_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/shaders");
    let mut checked = 0usize;
    for entry in std::fs::read_dir(shader_dir).unwrap_or_else(|e| panic!("failed to list {shader_dir}: {e}"))
    {
        let path = entry.unwrap_or_else(|e| panic!("failed to list {shader_dir}: {e}")).path();
        if path.extension().and_then(|e| e.to_str()) != Some("wgsl") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_else(|| panic!("non-UTF-8 shader filename: {}", path.display()));
        if stem == "common" {
            // common.wgsl has no @vertex/@fragment entry points and
            // is never a standalone shader -- validated here on its
            // own (naga accepts a module of only unused helper
            // functions) rather than via shader_source(), which
            // would concatenate it with itself.
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            validate("common.wgsl", &source);
        } else if stem.starts_with("world_post") {
            // Fragments composed by draw::world_post_source (feature consts
            // prepended, the AO helper appended); validated as composed. Every
            // feature combination is covered in world_scale's tests.
            let all = draw::WorldPost {
                bloom: true,
                bloom_strength: 100,
                ambient_occlusion: true,
                color_grading: true,
                sharpen: true,
                fxaa: true,
            };
            validate(&format!("{stem}.wgsl (composed)"), &draw::world_post_source(all, 1));
        } else {
            // Every other shader is validated the same way real
            // pipeline creation will eventually build it --
            // common.wgsl concatenated in front, via the same
            // shader_source() helper, not a second ad hoc
            // concatenation that could drift out of sync with it.
            validate(&format!("{stem}.wgsl (+ common.wgsl)"), &shader_source(stem));
        }
        checked += 1;
    }
    assert!(
        checked > 0,
        "expected at least one .wgsl file under {shader_dir}, found none -- an empty \
             directory must not make this test vacuously pass"
    );
}

// Settles, empirically, what the DrawComplex_GLSL.cpp scoping
// paragraph above said about `textureSample` inside non-uniform
// control flow (a loop whose exit depends on a per-fragment
// texture-read value) -- rather than leaving it an unverified
// expectation, or (worse) restating it as a "fact" without ever
// actually trying it, which is what happened before this was
// caught on review. Real, surprising result: naga's validator
// accepts this. It does not implement (or does not apply here)
// WGSL's full uniformity-analysis restriction on implicit-
// derivative texture sampling the way the spec describes it --
// confirmed by running this exact repro, not assumed from how
// strict WGSL/Tint's rules are described in general. This means
// `every_wgsl_shader_parses_and_validates`'s naga-based CI check
// cannot be relied on to catch a parallax loop ported with plain
// `textureSample` left in -- a real backend (Metal/Tint, or
// whatever a web build's WebGPU implementation uses) may still
// reject it, or worse, silently produce wrong derivatives, but
// naga validation passing is not evidence either way. The
// `textureSampleGrad`/`textureSampleLevel` porting note in that
// scoping paragraph still stands on its own correctness grounds
// (matching the WGSL spec's own written restriction), just not on
// "naga will catch it if we get it wrong". Not real shader code
// from this crate -- a minimal, self-contained repro of the exact
// shape the parallax loops have, small enough to keep inline
// rather than as a separate `.wgsl` fixture file.
#[test]
fn naga_accepts_texture_sample_in_non_uniform_control_flow() {
    let source = r#"
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;

@fragment
fn f(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    var c = vec4<f32>(0.0);
    var h = 1.0;
    loop {
        if h <= 0.0 {
            break;
        }
        c = textureSample(t, s, uv);
        h -= c.r;
    }
    return c;
}
"#;
    let module =
        naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("repro shader failed to parse: {e}"));
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::default(),
        naga::valid::Capabilities::empty(),
    );
    let result = validator.validate(&module);
    assert!(
        result.is_ok(),
        "expected naga to accept textureSample inside non-uniform control flow (this test \
             exists to document and pin that real, surprising behavior -- if naga now rejects \
             it, a naga upgrade changed this and every_wgsl_shader_parses_and_validates can \
             newly be relied on to catch it; update the doc paragraph this test references, \
             don't just loosen this assertion): {result:?}"
    );
}

// `every_wgsl_shader_parses_and_validates`'s naga Capabilities::empty()
// check validated `simple.wgsl` even while it still used
// `var<storage, read>` for its draw-parameters array -- naga
// capabilities gate *language features* (e.g. a binding-array
// extension), not per-limit numeric caps like "zero storage
// buffers", so that check alone cannot catch a limit regression
// like the one this test exists to catch (caught on review).
// This creates a real device with `required_limits:
// wgpu::Limits::downlevel_webgl2_defaults()` -- not the adapter's
// own limits the way `create_device_sync` does for its normal
// callers -- and builds the exact same pipeline
// `simple_wgsl_builds_a_render_pipeline_on_a_real_adapter` does.
// wgpu validates a created pipeline against the *device's* limits,
// not the adapter's (confirmed by this test actually running,
// same Metal backend as every other real-GPU test here -- there is
// no WebGL2/Gl backend available to run this on in this
// environment, so this proves the shader survives WebGL2's binding
// limits on whatever backend is actually present, not that it
// runs correctly under a real WebGL2/Gl backend, which remains
// unverified), so a storage binding (or any other
// downlevel-incompatible requirement) fails pipeline creation here
// even on a desktop GPU that would otherwise happily support it.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn simple_wgsl_pipeline_builds_under_webgl2_downlevel_limits() {
    let instance = build_instance(BackendChoice::Auto);
    let adapter = request_adapter_raw(&instance, None).expect("expected a real GPU adapter to exist");
    let downlevel_limits = wgpu::Limits::downlevel_webgl2_defaults();
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("hp2-wgpu device (WebGL2 downlevel limits)"),
        required_limits: downlevel_limits,
        ..Default::default()
    }))
    .unwrap_or_else(|e| {
        panic!(
            "expected this adapter to support WebGL2's downlevel limits (it supports \
                     strictly more than a real WebGL2 backend would): {e}"
        )
    });
    // Proves the constraint is actually in force on this device,
    // not merely requested -- wgpu's own docs describe
    // required_limits as a *minimum* the device must support, not
    // a hard ceiling every backend enforces downward, so without
    // this check a backend that silently granted more than asked
    // could make the rest of this test pass for the wrong reason
    // (plenty of real storage buffers available) rather than the
    // one it claims to prove (the shader has none to begin with).
    assert_eq!(
        device.limits().max_storage_buffers_per_shader_stage,
        0,
        "expected the device to actually report zero storage buffers under \
             downlevel_webgl2_defaults -- if this fails, the device granted more than \
             requested and the rest of this test no longer proves what its name claims"
    );
    let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("simple.wgsl (WebGL2 downlevel limits)"),
        source: wgpu::ShaderSource::Wgsl(shader_source("simple").into()),
    });
    let vertex_attributes = [
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },
    ];
    let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("simple.wgsl pipeline (WebGL2 downlevel limits)"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 16,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let internal_err = pollster::block_on(internal_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(internal_err) {
        panic!(
            "simple.wgsl's pipeline failed to build under WebGL2 downlevel limits -- this \
                 is exactly the bug class the storage-buffer-vs-uniform-array fix exists to \
                 prevent: {err}"
        );
    }
    println!("simple.wgsl's pipeline built successfully under wgpu::Limits::downlevel_webgl2_defaults()");
}

// Negative control for the two real-GPU pipeline tests below: proves
// the push_error_scope/pop_error_scope mechanism they both rely on
// actually catches a real failure, rather than only ever observing
// `None` regardless of whether anything went wrong (which an error
// scope that silently never captures anything would also produce).
// Deliberately creates a pipeline whose vertex buffer layout
// declares only one Float32x3 attribute at location 0 while
// simple.wgsl's vs_main also requires a location-1 `u32` --
// asserts the resulting pipeline creation reports a real error
// through the Validation-filtered scope.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn mismatched_vertex_layout_is_caught_by_the_error_scope() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let scope = created.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = created.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("simple.wgsl (negative control)"),
        source: wgpu::ShaderSource::Wgsl(shader_source("simple").into()),
    });
    // Only location 0 (coords) -- vs_main's location 1 (draw_id) is
    // left undeclared on purpose.
    let incomplete_attributes =
        [wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 }];
    let _pipeline = created.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("simple.wgsl pipeline (negative control)"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &incomplete_attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        // Real fragment stage + color target, identical to the
        // passing pipeline test below -- the *only* difference
        // from that test is the incomplete vertex attributes
        // above, so a caught error here can only be attributed
        // to that mismatch, not (as an earlier draft of this
        // test did, caught by actually reading its real error
        // message instead of trusting `is_some()`) to an
        // unrelated "no render target specified" error from
        // `fragment: None`.
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let err = pollster::block_on(scope.pop());
    let err = err.unwrap_or_else(|| {
        panic!(
            "expected a real validation error for a vertex buffer layout missing the \
                 shader's location-1 input -- if this is None, the error-scope mechanism the \
                 other real-GPU pipeline tests rely on is not actually catching failures"
        )
    });
    let message = format!("{err:?}");
    assert!(
        message.contains("location: 1") && message.contains("Missing"),
        "expected the caught error to specifically mention the missing location-1 \
             input, not some unrelated validation failure -- got: {message}"
    );
    println!("negative control confirmed: error scope caught {err:?}");
}

// Stronger than naga validation alone -- and stronger than only
// calling `create_shader_module`, which an earlier version of this
// test did and wrongly described as proving a Metal compile
// (caught on review): reading wgpu-hal's own Metal backend
// (wgpu-hal-30.0.1/src/metal/device.rs's `create_shader_module`)
// shows the `ShaderInput::Naga` case -- what `ShaderSource::Wgsl`
// actually produces -- only wraps the naga IR
// (`ShaderModuleSource::Naga(naga)`), no MSL text, no
// `device.newLibraryWithSource_options_error` call (the real
// Metal shader compiler) at all. That real call only happens for
// the separate `ShaderInput::Msl` case. The real MSL translation
// and compiler invocation for a WGSL-sourced module happens later,
// inside `create_render_pipeline` -- so this test creates a real
// (if minimal) pipeline, not just a shader module, to actually
// exercise that path. `layout: None` lets wgpu derive the bind
// group layout from `simple.wgsl`'s own `@group`/`@binding`
// declarations instead of this test hand-constructing one that
// could itself drift out of sync with the shader and mask a real
// mismatch.
//
// Two nested error scopes, not one: a failed MSL translation or
// Metal compile inside create_render_pipeline could in principle
// surface as an Internal error rather than a Validation error, and
// a Validation-only scope would silently miss it -- so this pops
// both and fails on either.
//
// push_error_scope(Validation)/pop_error_scope: wgpu's
// create_shader_module/create_render_pipeline return their handles
// unconditionally (not a Result), with any real compile error
// surfacing later through this out-of-band error-scope mechanism
// instead -- confirmed by reading their real signatures before
// relying on this, not assumed from create_device_sync's own
// device.poll pattern. The negative-control test above proves this
// mechanism actually catches a real failure rather than only ever
// observing `None`. Same #[ignore] reasoning as the other
// real-GPU tests above: needs a real adapter, CI runners have
// none.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn simple_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let validation_scope = created.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = created.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("simple.wgsl"),
        source: wgpu::ShaderSource::Wgsl(shader_source("simple").into()),
    });
    // Matches VertexInput: @location(0) coords: vec3<f32>,
    // @location(1) draw_id: u32.
    let vertex_attributes = [
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint32,
            offset: 12, // size_of::<[f32; 3]>()
            shader_location: 1,
        },
    ];
    let _pipeline = created.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("simple.wgsl pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 16, // 3 * size_of::<f32>() + size_of::<u32>()
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let internal_err = pollster::block_on(internal_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(internal_err) {
        panic!(
            "simple.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }
    println!(
        "simple.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised) on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// Same reasoning as simple_wgsl_builds_a_render_pipeline_on_a_real_adapter
// (real MSL translation + Metal compiler invocation, not just naga
// validation) applied to tile.wgsl, which actually exercises a
// texture/sampler bind group (group 2) that simple.wgsl has no
// equivalent of -- this is the first test in this crate to prove a
// texture+sampler binding declared in WGSL, with `layout: None`
// deriving the group-2 bind group layout from the shader itself,
// actually survives a real Metal pipeline creation.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn tile_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let validation_scope = created.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = created.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tile.wgsl"),
        source: wgpu::ShaderSource::Wgsl(shader_source("tile").into()),
    });
    // Matches VertexInput: @location(0) coords: vec3<f32>,
    // @location(1) draw_id: u32, @location(2) tex_coords: vec2<f32>.
    let vertex_attributes = [
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 16, shader_location: 2 },
    ];
    let _pipeline = created.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("tile.wgsl pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 24, // 3*f32 + u32 + 2*f32 = 12 + 4 + 8
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let internal_err = pollster::block_on(internal_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(internal_err) {
        panic!(
            "tile.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }
    println!(
        "tile.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, including a real texture/sampler bind group) \
             on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// Same reasoning as the other real-GPU pipeline tests (real MSL
// translation + Metal compiler invocation, not just naga
// validation) applied to gouraud.wgsl, which is the first shader
// in this crate with real per-vertex interpolated (not flat)
// varyings (light_color/fog_color/tex_coords) alongside the one
// flat draw_id -- proving a real pipeline with a mix of
// interpolation modes on the same vertex output survives real
// Metal pipeline creation.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn gouraud_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let validation_scope = created.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = created.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gouraud.wgsl"),
        source: wgpu::ShaderSource::Wgsl(shader_source("gouraud").into()),
    });
    // Matches VertexInput: @location(0) coords: vec3<f32>,
    // @location(1) draw_id: u32, @location(2) tex_coords: vec2<f32>,
    // @location(3) light_color: vec4<f32>, @location(4) fog_color: vec4<f32>.
    let vertex_attributes = [
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 16, shader_location: 2 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 24, shader_location: 3 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 40, shader_location: 4 },
    ];
    let _pipeline = created.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("gouraud.wgsl pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 56, // 12 + 4 + 8 + 16 + 16
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let internal_err = pollster::block_on(internal_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(internal_err) {
        panic!(
            "gouraud.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }
    println!(
        "gouraud.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, including mixed flat/interpolated varyings) \
             on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// Same reasoning as the other real-GPU pipeline tests applied to
// complex.wgsl, the fourth and most complex shader in this crate so
// far: the first test here to prove a pipeline with *three* texture/
// sampler pairs (diffuse/lightmap/fogmap, all in one bind group)
// alongside the shared frame uniform and the draw-parameters array.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn complex_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let validation_scope = created.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = created.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("complex.wgsl"),
        source: wgpu::ShaderSource::Wgsl(shader_source("complex").into()),
    });
    // Matches VertexInput: @location(0) coords: vec3<f32>,
    // @location(1) draw_id: u32.
    let vertex_attributes = [
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
        wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },
    ];
    let _pipeline = created.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("complex.wgsl pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 16, // 3*f32 + u32
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let internal_err = pollster::block_on(internal_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(internal_err) {
        panic!(
            "complex.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }
    println!(
        "complex.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, including three texture/sampler pairs in one \
             bind group) on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// Same reasoning as the other real-GPU pipeline tests, applied to
// postprocess.wgsl -- the first and only pipeline test in this
// crate with zero vertex buffers: the real shader (and this port of
// it) derives everything from @builtin(vertex_index) alone, a
// well-established fullscreen-triangle-strip idiom, so `vertex.
// buffers` is an empty slice here, not a placeholder.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn postprocess_wgsl_builds_a_render_pipeline_on_a_real_adapter() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let validation_scope = created.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal_scope = created.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let module = created.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("postprocess.wgsl"),
        source: wgpu::ShaderSource::Wgsl(shader_source("postprocess").into()),
    });
    let _pipeline = created.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("postprocess.wgsl pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let internal_err = pollster::block_on(internal_scope.pop());
    let validation_err = pollster::block_on(validation_scope.pop());
    if let Some(err) = validation_err.or(internal_err) {
        panic!(
            "postprocess.wgsl's pipeline failed to compile on real adapter {:?} backend {}: {err}",
            created.adapter_name,
            backend_name(created.backend)
        );
    }
    println!(
        "postprocess.wgsl's pipeline compiled successfully (real MSL translation + Metal \
             compiler invocation exercised, zero vertex buffers) on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// Proves the UV-flip fix empirically, not just reasoned from the
// WebGPU spec (the other postprocess.wgsl test only proves the
// pipeline compiles, not that it samples the right texel). Uploads
// a real 2x2 source texture, red on top row (y=0 in upload order,
// which is WebGPU's top-left texel per the spec facts documented in
// postprocess.wgsl's own header), blue on bottom row; renders
// through the real postprocess pipeline into a 2x2 render target
// with gamma=1/y_scale=1 (so GammaCorrect and the YScale multiply
// are both no-ops, isolating the UV computation as the only thing
// under test); reads the render target back and asserts its own
// top row is red -- if the UV flip were wrong (the literal GLSL
// formula), the top row would read back blue instead. Also doubles
// as this crate's first real render-to-texture + readback path,
// the same mechanism frame capture and editor hit-testing will
// need later.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn postprocess_wgsl_samples_the_top_row_at_ndc_y_plus_one() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    // 2x2 RGBA8 source texture: row 0 (first in upload order, i.e.
    // WebGPU's top texel row) is red, row 1 is blue.
    let source_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uv flip test source"),
        size: wgpu::Extent3d { width: 2, height: 2, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    #[rustfmt::skip]
    let source_pixels: [u8; 16] = [
        255, 0, 0, 255,   255, 0, 0, 255, // row 0: red, red
        0, 0, 255, 255,   0, 0, 255, 255, // row 1: blue, blue
    ];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &source_texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &source_pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(2) },
        wgpu::Extent3d { width: 2, height: 2, depth_or_array_layers: 1 },
    );
    let source_view = source_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let source_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

    // frame: FrameUniforms -- only gamma (byte offset 512) and
    // y_scale (byte offset 524) matter to postprocess.wgsl; both
    // set to 1.0 (a no-op gamma correct, no vertical flip from
    // YScale) so the UV computation is the only thing under test.
    // 8 mat4x4<f32> (64 bytes each) + 4 f32 = 528 bytes total,
    // matching common.wgsl's real FrameUniforms layout.
    let mut frame_bytes = [0u8; 528];
    frame_bytes[512..516].copy_from_slice(&1.0f32.to_le_bytes()); // gamma
    frame_bytes[524..528].copy_from_slice(&1.0f32.to_le_bytes()); // y_scale
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uv flip test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("postprocess.wgsl"),
        source: wgpu::ShaderSource::Wgsl(shader_source("postprocess").into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("uv flip test pipeline"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("uv flip test frame bind group"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: frame_buffer.as_entire_binding() }],
    });
    let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("uv flip test source bind group"),
        layout: &pipeline.get_bind_group_layout(1),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&source_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&source_sampler) },
        ],
    });

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uv flip test render target"),
        size: wgpu::Extent3d { width: 2, height: 2, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("uv flip test render pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &render_target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &frame_bind_group, &[]);
        pass.set_bind_group(1, &source_bind_group, &[]);
        pass.draw(0..4, 0..1);
    }

    // Readback buffer: copy_texture_to_buffer requires bytes_per_row
    // to be a multiple of 256 (unlike write_texture), so this pads
    // each 8-byte real row out to 256 bytes.
    let padded_bytes_per_row = 256u32;
    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uv flip test readback buffer"),
        size: (padded_bytes_per_row as u64) * 2,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row),
                rows_per_image: Some(2),
            },
        },
        wgpu::Extent3d { width: 2, height: 2, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");
    let top_row_red_pixel = &mapped[0..4];
    assert_eq!(
        top_row_red_pixel,
        &[255u8, 0, 0, 255],
        "expected the render target's top row to read back red (sampling the source \
             texture's top row at NDC y=+1) -- if this reads blue instead, the UV flip fix \
             regressed back to the literal GLSL formula; got {top_row_red_pixel:?}"
    );
    // Row 1 starts at the padded offset 256 (padded_bytes_per_row
    // above), not immediately after the 4-byte top-left pixel --
    // checking only the top row would let a degenerate result pass
    // (e.g. a UV that is constant 0 everywhere would sample red for
    // every pixel, top and bottom, and still pass the assertion
    // above); checking that the bottom row is genuinely blue is
    // what actually proves the orientation, not just "some pixel
    // somewhere is red".
    let bottom_row_blue_pixel = &mapped[256..260];
    assert_eq!(
        bottom_row_blue_pixel,
        &[0u8, 0, 255, 255],
        "expected the render target's bottom row to read back blue (sampling the source \
             texture's bottom row at NDC y=-1) -- got {bottom_row_blue_pixel:?}"
    );
    println!(
        "postprocess.wgsl's UV flip confirmed empirically: top row of the render target \
             sampled red, bottom row sampled blue, matching the source texture's real \
             orientation, not a degenerate constant UV, on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn capture_presented_frame_writes_the_rendered_frame_and_meta() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let dir = std::env::temp_dir().join(format!("hp2-capture-lib-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
    let mut loop_state = RenderLoop::new();
    loop_state.capture = Some(capture::FrameCapture::new(dir.clone(), "Entry".to_string(), Some(30)));
    loop_state.set_backing_scale(2.0);
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("capture_presented_frame test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );
    loop_state.upload_texture(
        &created,
        99,
        1,
        1,
        &[255, 255, 255, 255],
        crate::texture::TextureOptions::default(),
    );
    // Left half of the 64px target: green over the blue clear.
    loop_state.queue_tile(TileDrawRequest {
        cache_id: 99,
        x: 0.0,
        y: 49.5,
        xl: 50.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 1.0,
        vl: 1.0,
        z: 1.0,
        color: [0.0, 1.0, 0.0, 1.0],
        poly_flags: 0,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    });
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    capture_presented_frame(&created, &mut loop_state, &render_target);

    let mut reader = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(dir.join("frame_000000.png")).expect("expected frame_000000.png to be written"),
    ))
    .read_info()
    .expect("expected a readable PNG header");
    assert_eq!(reader.info().color_type, png::ColorType::Rgb);
    assert_eq!((reader.info().width, reader.info().height), (64, 1));
    let mut buffer = vec![0; reader.output_buffer_size().expect("expected a PNG buffer size")];
    reader.next_frame(&mut buffer).expect("expected the PNG pixel data to decode");
    assert_eq!(&buffer[8 * 3..8 * 3 + 3], &[0u8, 255, 0], "expected green at pixel 8");
    assert_eq!(&buffer[56 * 3..56 * 3 + 3], &[0u8, 0, 255], "expected the blue clear at pixel 56");
    let meta =
        std::fs::read_to_string(dir.join("frame_meta.json")).expect("expected frame_meta.json to be written");
    assert_eq!(
        meta,
        format!(
            "{{\"captures\":[{{\"width_px\":64,\"height_px\":1,\"backing_scale_factor\":2.000000,\"renderer\":\"{}\",\"ticks\":30,\"map\":\"Entry\"}}]}}\n",
            created.adapter_name
        )
    );
    std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn capture_presented_frame_disables_capture_when_texture_lacks_copy_src() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let dir = std::env::temp_dir().join(format!("hp2-capture-lib-test-{}-nocopy", std::process::id()));
    std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
    let mut loop_state = RenderLoop::new();
    loop_state.capture = Some(capture::FrameCapture::new(dir.clone(), String::new(), None));
    let texture = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("capture_presented_frame no COPY_SRC test texture"),
        size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    capture_presented_frame(&created, &mut loop_state, &texture);

    assert!(
        loop_state.capture.is_none(),
        "expected capture to be disabled when the presented texture lacks COPY_SRC"
    );
    assert!(
        !dir.join("frame_000000.png").exists(),
        "expected no frame to be written when capture is disabled"
    );
    std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly"]
fn capture_only_frame_initializes_png_capture_without_a_surface() {
    const CHILD: &str = "HP2_CAPTURE_ONLY_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
            .expect("expected a real device");
        let mut renderer = RenderLoop::new();
        assert_eq!(
            lock_capture_only_frame_rgba(&created, &mut renderer, 4, 2, [1.0, 0.0, 0.0, 1.0]),
            FrameOutcome::CaptureOnly,
        );
        assert!(unlock_frame(&created, &mut renderer, true));
        assert_eq!(renderer.counts().presented, 0);
        assert_eq!(renderer.counts().occluded, 1);
        return;
    }
    // Environment configuration belongs to a child, not parallel libtests.
    let directory = std::env::var_os("HP2_ARTIFACT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!(
            "headless-capture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
        ));
    std::fs::create_dir_all(&directory).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::capture_only_frame_initializes_png_capture_without_a_surface",
            "--ignored",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HP2_CAPTURE_FRAMES", &directory)
        .env_remove("HP2_CAPTURE_FRAME_INDICES")
        .output()
        .expect("launching isolated capture test");
    assert!(
        output.status.success(),
        "capture child failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let mut reader = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(directory.join("frame_000000.png")).expect("headless frame capture"),
    ))
    .read_info()
    .unwrap();
    assert_eq!((reader.info().width, reader.info().height), (4, 2));
    assert_eq!(reader.info().color_type, png::ColorType::Rgb);
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut pixels).unwrap();
    for pixel in pixels[..frame.buffer_size()].as_chunks::<3>().0 {
        assert_eq!(*pixel, [255, 0, 0]);
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn capture_only_frame_is_captured_but_never_presented() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let dir = std::env::temp_dir().join(format!(
        "hp2_capture_only_frame_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
    let mut loop_state = RenderLoop::new();
    loop_state.capture = Some(capture::FrameCapture::new(dir.clone(), "Entry".into(), None));
    loop_state.set_backing_scale(2.0);

    // Bgra8Unorm: the real macOS swapchain format family, so the
    // capture's BGRA->RGBA swap is exercised too.
    begin_capture_only_frame(
        &created,
        &mut loop_state,
        4,
        2,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::Color::RED,
    );
    assert!(unlock_frame(&created, &mut loop_state, true));
    let first_target =
        loop_state.capture_target.clone().expect("expected the capture target to be kept for reuse");
    // Blit=0: no capture point, same as a surface frame.
    begin_capture_only_frame(
        &created,
        &mut loop_state,
        4,
        2,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::Color::RED,
    );
    assert!(unlock_frame(&created, &mut loop_state, false));
    assert_eq!(
        loop_state.capture_target.as_ref(),
        Some(&first_target),
        "expected a same-shape capture-only frame to reuse its target"
    );

    assert_eq!(loop_state.counts.presented, 0, "a capture-only frame is never presented");
    assert!(!dir.join("frame_000001.png").exists(), "Blit=0 must not capture");
    let mut reader = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(dir.join("frame_000000.png")).expect("expected frame_000000.png to be written"),
    ))
    .read_info()
    .expect("expected a valid PNG header");
    assert_eq!((reader.info().width, reader.info().height), (4, 2));
    let mut buffer = vec![0; reader.output_buffer_size().expect("expected a frame size")];
    reader.next_frame(&mut buffer).expect("expected the PNG pixel data to decode");
    assert_eq!(buffer, [255, 0, 0].repeat(8), "expected the red clear color, RGB order");
    let meta =
        std::fs::read_to_string(dir.join("frame_meta.json")).expect("expected frame_meta.json to be written");
    assert_eq!(
        meta,
        format!(
            "{{\"captures\":[{{\"width_px\":4,\"height_px\":2,\"backing_scale_factor\":2.000000,\"renderer\":\"{}\",\"ticks\":null,\"map\":\"Entry\"}}]}}\n",
            created.adapter_name
        )
    );
    std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn tile_uvs_past_the_texture_edge_repeat_instead_of_clamping() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let render_target = created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop tile repeat test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    begin_offscreen_frame(&created, &mut loop_state, &render_target, wgpu::Color::BLUE);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    created.queue.write_buffer(
        loop_state.frame_uniforms_segment(loop_state.frame_uniforms_segment_count() - 1).unwrap(),
        256,
        &identity_diagonal,
    );
    // 2x1 texture: texel 0 red, texel 1 blue. Nearest filtering, Repeat on U.
    loop_state.upload_texture(
        &created,
        99,
        2,
        1,
        &[255, 0, 0, 255, 0, 0, 255, 255],
        crate::texture::TextureOptions {
            srgb: false,
            sampler_key: crate::texture::SamplerKey { clamp_u: false, clamp_v: false, no_smooth: true },
        },
    );
    // fx2=50 maps x in 0..100 onto NDC -1..1, so xl=100 covers the whole
    // 64px target. u_mult = 1 / (u_scale * 2) = 0.5, so ul=4.0 samples
    // texture U 0..2 across the tile: two repeats. A clamped sampler
    // would show blue at columns 36 and 52; a repeating one shows red
    // at 36 and blue at 52.
    loop_state.queue_tile(TileDrawRequest {
        cache_id: 99,
        x: 0.0,
        y: 49.5,
        xl: 100.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 4.0,
        vl: 1.0,
        z: 1.0,
        color: [1.0, 1.0, 1.0, 1.0],
        poly_flags: 0,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    });
    let did_unlock = unlock_frame(&created, &mut loop_state, false);
    assert!(did_unlock, "expected unlock_frame to find the frame begin_offscreen_frame began");
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real unlock_frame submit");

    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop tile repeat test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop tile repeat test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &render_target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");
    let row = &mapped[..256];
    let pixel = |column: usize| &row[column * 4..column * 4 + 4];
    assert_eq!(pixel(4), &[255u8, 0, 0, 255], "expected texel 0 (red) at column 4, full row {row:?}");
    assert_eq!(pixel(20), &[0u8, 0, 255, 255], "expected texel 1 (blue) at column 20, full row {row:?}");
    assert_eq!(pixel(36), &[255u8, 0, 0, 255], "expected U to repeat: red at column 36, full row {row:?}");
    assert_eq!(pixel(52), &[0u8, 0, 255, 255], "expected U to repeat: blue at column 52, full row {row:?}");
}

/// Creates the 64x1 `Rgba8Unorm` target the tile blend/depth tests draw into.
fn new_64px_target(created: &CreatedDevice) -> wgpu::Texture {
    created.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_loop tile blend/depth test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// `begin_offscreen_frame` plus the reference scene and an identity
/// modelviewproj (frame uniforms offset 256), so a tile's `(x, y, z)`
/// reaches clip space unchanged and its depth is `z`.
fn begin_identity_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    target: &wgpu::Texture,
    clear_color: wgpu::Color,
) {
    begin_offscreen_frame(created, loop_state, target, clear_color);
    loop_state.set_scene_node(&created.device, &created.queue, &reference_perspective_scene());
    let mut identity_diagonal = [0u8; 64];
    for i in 0..4 {
        identity_diagonal[i * 20..i * 20 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    // Queued draws use the newest segment, which is the one set_scene_node
    // just pushed. With a frame-start seed that is not index 0.
    let segment = loop_state.frame_uniforms_segment_count() - 1;
    created.queue.write_buffer(loop_state.frame_uniforms_segment(segment).unwrap(), 256, &identity_diagonal);
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn draw_arena_texture_overwrite_preserves_encoded_and_unrelated_pending_draws() {
    let gpu =
        create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).expect("real GPU adapter");
    let options = texture::TextureOptions::default();
    for encode_first in [false, true] {
        let mut renderer = RenderLoop::new();
        let target = new_64px_target(&gpu);
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        renderer.upload_texture(&gpu, 1, 1, 1, &[255, 0, 0, 255], options);
        renderer.upload_texture(&gpu, 2, 1, 1, &[0, 255, 0, 255], options);
        let mut left = full_row_tile(1, 1.0, 0);
        left.xl = 50.0;
        renderer.queue_tile(left);
        if encode_first {
            renderer.clear_z(&gpu);
            assert!(renderer.batches.is_empty());
        }
        // Updating a different resource must not force a submission.
        renderer.upload_texture(&gpu, 2, 1, 1, &[0, 0, 255, 255], options);
        if encode_first {
            assert!(renderer.encoded_texture_reads.contains_key(&1));
        } else {
            assert!(!renderer.batches.is_empty());
        }
        // The earlier red reader, whether pending or encoded, must submit
        // before the same texture's blue queue write.
        renderer.upload_texture(&gpu, 1, 1, 1, &[0, 0, 255, 255], options);
        assert!(renderer.batches.is_empty());
        assert!(renderer.encoded_texture_reads.is_empty());
        let mut right = full_row_tile(1, 1.0, 0);
        right.x = 50.0;
        right.xl = 50.0;
        renderer.queue_tile(right);
        assert!(unlock_frame(&gpu, &mut renderer, false));
        let row = read_64px_row(&gpu, &target);
        assert_eq!(&row[16 * 4..16 * 4 + 4], &[255, 0, 0, 255], "encoded={encode_first}");
        assert_eq!(&row[48 * 4..48 * 4 + 4], &[0, 0, 255, 255], "encoded={encode_first}");
    }
}

/// Tile over the whole 64-column row (`fx2=50`, `xl=100`, `y=49.5`,
/// `yl=1`), sampling texel (0,0) of `cache_id`. Its coverage scales with `z`,
/// so 0.5 covers the middle 32 columns, including column 32.
fn full_row_tile(cache_id: u64, z: f32, poly_flags: u32) -> TileDrawRequest {
    TileDrawRequest {
        cache_id,
        x: 0.0,
        y: 49.5,
        xl: 100.0,
        yl: 1.0,
        u: 0.0,
        v: 0.0,
        ul: 1.0,
        vl: 1.0,
        z,
        color: [1.0, 1.0, 1.0, 1.0],
        poly_flags,
        u_scale: 1.0,
        v_scale: 1.0,
        texture_alpha: None,
        fx2: 50.0,
        fy2: 50.0,
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a Metal GPU adapter"]
fn world_scale_vsync_real_metal_surface_transaction() {
    use std::ffi::c_void;
    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const i8) -> *mut c_void;
        fn sel_registerName(name: *const i8) -> *mut c_void;
        fn objc_msgSend();
    }
    // A detached layer provides a real Metal surface without opening or
    // presenting a window on the display used by the running UI test.
    unsafe {
        let send: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        let class = objc_getClass(c"CAMetalLayer".as_ptr());
        assert!(!class.is_null());
        let allocated = send(class, sel_registerName(c"alloc".as_ptr()));
        let layer = send(allocated, sel_registerName(c"init".as_ptr()));
        assert!(!layer.is_null());
        let make_surface = |instance: &wgpu::Instance| {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
        };
        let gpu = try_create_device_once(BackendChoice::Metal, Some(&make_surface))
            .expect("Metal surface and adapter");
        let caps = gpu.surface.as_ref().unwrap().get_capabilities(&gpu.adapter);
        if let Some(dir) = std::env::var_os("HP2_ARTIFACT_DIR") {
            std::fs::write(
                std::path::PathBuf::from(dir).join("metal-present-modes.txt"),
                format!("{:?}\n", caps.present_modes),
            )
            .unwrap();
        }
        let mut renderer = RenderLoop::new();
        configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 1).unwrap();
        assert_eq!(renderer.vsync_mode_live(), Some(1));
        if caps.present_modes.contains(&wgpu::PresentMode::Immediate) {
            configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 0).unwrap();
            assert_eq!(renderer.vsync_mode_live(), Some(0));
            configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 1).unwrap();
        }
        if !caps.present_modes.contains(&wgpu::PresentMode::FifoRelaxed) {
            assert!(configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, 2).is_err());
            assert_eq!(renderer.vsync_mode_live(), Some(1));
        }
        let sync_enabled: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i8 =
            std::mem::transmute(objc_msgSend as *const ());
        let sync_selector = sel_registerName(c"displaySyncEnabled".as_ptr());
        assert_ne!(sync_enabled(layer, sync_selector), 0);
        for (setting, mode) in [(0, wgpu::PresentMode::Immediate), (2, wgpu::PresentMode::FifoRelaxed)] {
            let result = renderer.set_vsync_mode_live(&gpu, setting);
            if caps.present_modes.contains(&mode) {
                result.unwrap();
                assert_eq!(renderer.vsync_mode_live(), Some(setting));
                if setting == 0 {
                    assert_eq!(sync_enabled(layer, sync_selector), 0);
                }
                renderer.set_vsync_mode_live(&gpu, 1).unwrap();
                assert_eq!(renderer.vsync_mode_live(), Some(1));
                assert_ne!(sync_enabled(layer, sync_selector), 0);
            } else {
                assert!(result.is_err());
                assert_eq!(renderer.vsync_mode_live(), Some(1));
            }
        }
        assert!(renderer.set_vsync_mode_live(&gpu, 3).is_err());
        assert_eq!(renderer.vsync_mode_live(), Some(1));
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("VSync frame boundary test"),
            size: wgpu::Extent3d { width: 8, height: 8, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        begin_offscreen_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        assert!(renderer.set_vsync_live(&gpu, false).is_err());
        assert_eq!(renderer.vsync_mode_live(), Some(1));
        unlock_frame(&gpu, &mut renderer, false);
        drop(renderer);
        drop(gpu);
        // Recreate both renderer and GPU device, then reapply the saved
        // mode before acquiring the replacement surface's first frame.
        let gpu = try_create_device_once(BackendChoice::Metal, Some(&make_surface))
            .expect("replacement Metal surface and adapter");
        let mut renderer = RenderLoop::new();
        let saved = if caps.present_modes.contains(&wgpu::PresentMode::Immediate) { 0 } else { 1 };
        configure_surface_for_vsync_strict(&gpu, &mut renderer, 64, 64, saved).unwrap();
        assert_eq!(renderer.vsync_mode_live(), Some(saved));
        assert_eq!(sync_enabled(layer, sync_selector) != 0, saved == 1);
        drop(renderer);
        drop(gpu);
        let release: unsafe extern "C" fn(*mut c_void, *mut c_void) =
            std::mem::transmute(objc_msgSend as *const ());
        release(layer, sel_registerName(c"release".as_ptr()));
    }
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn world_scale_and_msaa_availability_are_independent_across_scopes() {
    let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("multi scope availability"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut renderer = RenderLoop::new();
    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    renderer.upload_texture(&gpu, 1, 1, 1, &[255, 0, 0, 255], texture::TextureOptions::default());
    renderer.set_msaa(&gpu, 4).unwrap();
    assert!(renderer.begin_scaled_world(&gpu).unwrap());
    renderer.queue_tile(full_row_tile(1, 0.5, 0));
    renderer.end_scaled_world(&gpu).unwrap();
    assert!(!renderer.begin_scaled_world(&gpu).unwrap());
    assert!(!renderer.msaa_observed(), "availability publishes only at frame completion");
    unlock_frame(&gpu, &mut renderer, false);
    assert!(renderer.msaa_unavailable());
    assert!(!renderer.world_scale_unavailable(), "100% scale is not unavailable when only MSAA is blocked");
    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    renderer.set_msaa(&gpu, 0).unwrap();
    renderer.set_world_scale(&gpu, 50).unwrap();
    assert!(renderer.begin_scaled_world(&gpu).unwrap());
    renderer.queue_tile(full_row_tile(1, 0.5, 0));
    renderer.end_scaled_world(&gpu).unwrap();
    assert!(!renderer.begin_scaled_world(&gpu).unwrap());
    unlock_frame(&gpu, &mut renderer, false);
    assert!(renderer.world_scale_unavailable());
    assert!(!renderer.msaa_unavailable());
    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    assert!(renderer.begin_scaled_world(&gpu).unwrap());
    renderer.end_scaled_world(&gpu).unwrap();
    unlock_frame(&gpu, &mut renderer, false);
    assert!(!renderer.world_scale_unavailable(), "a clean next frame clears the prior fallback");
    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    unlock_frame(&gpu, &mut renderer, false);
    assert!(!renderer.msaa_observed(), "a completed frame without world scopes is unobserved");
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn world_scale_unsupported_scene_falls_back_without_crashing() {
    let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
    let mut renderer = RenderLoop::new();
    let initial = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sampleable world"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    begin_identity_frame(&gpu, &mut renderer, &initial, wgpu::Color::BLACK);
    renderer.set_world_scale(&gpu, 50).unwrap();
    unlock_frame(&gpu, &mut renderer, false);
    let target = new_64px_target(&gpu); // no TEXTURE_BINDING usage
    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    assert!(!renderer.begin_scaled_world(&gpu).unwrap());
    unlock_frame(&gpu, &mut renderer, false);
    assert!(renderer.world_scale_unavailable());
    assert!(!renderer.msaa_unavailable());
    assert_eq!(renderer.world_scale(), 50);
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn world_scale_live_graphics_sampler_transaction() {
    let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
    let mut renderer = RenderLoop::new();
    assert_eq!(renderer.anisotropy_live(), 0);
    assert!(renderer.set_anisotropy_live(&gpu, 3).is_err());
    assert_eq!(renderer.anisotropy_live(), 0);
    assert!(renderer.set_vsync_live(&gpu, true).is_err()); // headless
    if gpu.adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING) {
        renderer.set_anisotropy_live(&gpu, 4).unwrap();
        assert_eq!(renderer.anisotropy_live(), 4);
        assert_eq!(renderer.samplers.len(), 8);
        assert!(renderer.set_anisotropy_live(&gpu, 3).is_err());
        assert_eq!(renderer.anisotropy_live(), 4);
        assert_eq!(renderer.samplers.len(), 8);
        renderer.set_anisotropy_live(&gpu, 0).unwrap();
        assert_eq!(renderer.anisotropy_live(), 0);
        assert_eq!(renderer.samplers.len(), 8);
    } else {
        assert!(renderer.set_anisotropy_live(&gpu, 4).is_err());
        assert_eq!(renderer.anisotropy_live(), 0);
    }
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn world_scale_msaa_scope_draws_resolves_and_restores_ui() {
    let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
    let mut renderer = RenderLoop::new();
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("MSAA world scope test"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
    renderer.upload_texture(&gpu, 1, 1, 1, &[255, 0, 0, 255], texture::TextureOptions::default());
    renderer.upload_texture(&gpu, 2, 1, 1, &[0, 255, 0, 255], texture::TextureOptions::default());
    renderer.set_msaa(&gpu, 4).unwrap();
    assert!(renderer.set_msaa(&gpu, 3).is_err());
    assert_eq!(renderer.msaa(), 4);
    assert!(!renderer.msaa_observed());
    match renderer.set_msaa(&gpu, 2) {
        Ok(()) => {
            assert_eq!(renderer.msaa(), 2);
            renderer.set_msaa(&gpu, 4).unwrap();
        }
        Err(_) => assert_eq!(renderer.msaa(), 4),
    }
    assert!(renderer.begin_scaled_world(&gpu).unwrap());
    assert!(!renderer.msaa_observed());
    assert_eq!(renderer.depth_target.as_ref().unwrap().0.sample_count(), 4);
    assert!(renderer.set_msaa(&gpu, 0).is_err());
    assert_eq!(renderer.msaa(), 4);
    renderer.end_scaled_world(&gpu).unwrap();
    renderer.set_world_scale(&gpu, 50).unwrap();
    assert!(renderer.begin_scaled_world(&gpu).unwrap());
    assert_eq!(renderer.in_progress.as_ref().unwrap().samples, 4);
    let mut world = full_row_tile(1, 0.5, 0);
    world.y = 0.0;
    world.yl = 100.0;
    renderer.queue_tile(world);
    renderer.end_scaled_world(&gpu).unwrap();
    assert_eq!(renderer.in_progress.as_ref().unwrap().samples, 1);
    renderer.set_msaa(&gpu, 0).unwrap();
    assert_eq!(renderer.msaa(), 0);
    renderer.set_msaa(&gpu, 4).unwrap();
    assert_eq!(renderer.msaa(), 4);
    assert!(!renderer.msaa_observed());
    renderer.clear_z(&gpu);
    let mut ui = full_row_tile(2, 0.5, 0);
    ui.y = 0.0;
    ui.yl = 100.0;
    ui.xl = 30.0;
    renderer.queue_tile(ui);
    assert!(!renderer.begin_scaled_world(&gpu).unwrap());
    assert!(!renderer.msaa_observed());
    unlock_frame(&gpu, &mut renderer, false);
    assert!(renderer.msaa_observed());
    assert!(renderer.msaa_unavailable());
    let row = read_64px_row(&gpu, &target);
    // The world tile covers only half of this one-pixel-high target.
    // A multisample resolve therefore produces partial red coverage.
    assert!(row.as_chunks::<4>().0.iter().any(|p| p[0] > 0 && p[0] < 255 && p[1] == 0), "row: {row:?}");
    assert!(row.as_chunks::<4>().0.contains(&[0, 255, 0, 255]), "row: {row:?}");
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn world_scale_preserves_prior_ui_and_order_across_flushes() {
    let gpu = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).unwrap();
    let render = |scale, flush_prior, world_flags| {
        let mut renderer = RenderLoop::new();
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("prior UI world-scale target"),
            size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
        for (id, rgba) in [(1, [200, 100, 50, 255]), (2, [80, 160, 220, 128]), (3, [0, 255, 0, 255])] {
            renderer.upload_texture(&gpu, id, 1, 1, &rgba, texture::TextureOptions::default());
        }
        renderer.set_world_scale(&gpu, scale).unwrap();
        renderer.queue_tile(full_row_tile(1, 0.5, 0));
        if flush_prior {
            renderer.clear_z(&gpu);
        }
        let scaled = renderer.begin_scaled_world(&gpu).unwrap();
        assert!(!scaled, "prior UI requires a full-resolution fallback");
        let stats = renderer.world_scale_observations();
        assert_eq!((stats.scopes, stats.prior_color, stats.scaled), (1, 1, 0));
        assert_eq!(stats.unavailable, u64::from(scale < 100));
        assert!(!renderer.world_scale_unavailable()); // publish only at frame completion
        renderer.clear_z(&gpu);
        renderer.queue_tile(full_row_tile(2, 0.5, world_flags));
        renderer.end_scaled_world(&gpu).unwrap();
        renderer.clear_z(&gpu);
        let mut ui = full_row_tile(3, 0.5, 0);
        ui.xl = 30.0;
        renderer.queue_tile(ui);
        unlock_frame(&gpu, &mut renderer, false);
        assert_eq!(renderer.world_scale_unavailable(), scale < 100);
        read_64px_row(&gpu, &target)
    };
    // Opaque occlusion, modulation, and source-alpha blending.
    for flags in [0, 0x0000_0040, 0x1000_0004] {
        for flushed in [false, true] {
            let reference = render(100, flushed, flags);
            assert_eq!(render(50, flushed, flags), reference);
            assert!(reference.as_chunks::<4>().0.contains(&[0, 255, 0, 255]));
            assert!(reference.as_chunks::<4>().0.iter().any(|pixel| pixel[0] != 0 && pixel[0] != 200));
        }
    }
}

/// Copies the 64x1 target's row back to the CPU (256 bytes, RGBA8).
fn read_64px_row(created: &CreatedDevice, target: &wgpu::Texture) -> Vec<u8> {
    let readback_buffer = created.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render_loop tile blend/depth test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render_loop tile blend/depth test readback encoder"),
    });
    readback_encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback_buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    created.queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    created
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");
    mapped[..256].to_vec()
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn translucent_tile_blends_one_one_minus_src_color() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color { r: 0.0, g: 0.0, b: 0.5, a: 1.0 });
    loop_state.upload_texture(
        &created,
        301,
        1,
        1,
        &[128, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    // PF_Translucent (0x4) -> DF_TRANSLUCENT; no alpha test, so the
    // fragment is texel * draw_color = (128/255, 0, 0, 1). SetBlend's
    // translucent case is ONE, ONE_MINUS_SRC_COLOR, per channel:
    //   R: 0.502 * 1 + dst.r * (1 - 0.502), dst.r = 0    -> 128
    //   G: 0 * 1 + dst.g * 1, dst.g = 0                  -> 0
    //   B: 0 * 1 + dst.b * (1 - 0), dst.b = 0.5 (clear)  -> 128
    //   A: 1 * 1 + dst.a * (1 - 1), dst.a = 1            -> 255
    loop_state.queue_tile(full_row_tile(301, 1.0, 0x4));
    assert!(
        unlock_frame(&created, &mut loop_state, false),
        "expected unlock_frame to find the frame begin_offscreen_frame began"
    );
    let row = read_64px_row(&created, &target);
    let pixel = &row[32 * 4..32 * 4 + 4];
    println!("translucent tile pixel 32 = {pixel:?}");
    for (channel, (got, want)) in pixel.iter().copied().zip([128u8, 0, 128, 255]).enumerate() {
        assert!(
            got.abs_diff(want) <= 2,
            "channel {channel}: expected {want} +-2, got {got}, full row {row:?}"
        );
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn lumos_complex_surface_blend_and_depth_readback() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    loop_state.upload_texture(
        &created,
        401,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    loop_state.upload_texture(
        &created,
        402,
        1,
        1,
        &[0, 255, 0, 255],
        crate::texture::TextureOptions::default(),
    );

    let vertices = |z| {
        [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ]
    };
    let request = |cache_id, poly_flags, c_alpha| ComplexSurfaceDrawRequest {
        diffuse: ComplexTextureLayer { cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0 },
        light_map: None,
        fog_map: None,
        poly_flags,
        texture_fields: Some((1.0, 0.0, 1.0)),
        c_alpha,
        x_axis: [1.0, 0.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0, 0.0],
    };

    // A blue background makes the inverse-alpha blend visible. The later
    // green surface probes depth independently of color. An equal-depth
    // control demonstrates order dependence under LessEqual; it does not
    // establish that the affected map has coplanar geometry.
    for (flags, alpha, probe_z, expected) in [
        (0x8080_0048, 0, Some(0.9), [255u8, 0, 0, 0]),
        (0x8080_0048, 0, Some(0.5), [0, 255, 0, 255]),
        (0x8080_0048, 128, Some(0.9), [127, 0, 128, 192]),
        (0x0080_0048, 128, None, [127, 0, 128, 192]),
        (0x0080_0048, 128, Some(0.9), [0, 255, 0, 255]),
    ] {
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLUE);
        loop_state.queue_complex_surface(request(401, flags, alpha), &vertices(0.5));
        if let Some(z) = probe_z {
            loop_state.queue_complex_surface(request(402, 0, 255), &vertices(z));
        }
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        let pixel = &row[32 * 4..32 * 4 + 4];
        for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
            assert!(
                got.abs_diff(want) <= 2,
                "flags={flags:#010x} alpha={alpha} probe_z={probe_z:?} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires a real GPU adapter"]
fn draw_arena_complex_light_and_fog_overwrites_preserve_prior_pixels() {
    let gpu =
        create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>).expect("real GPU adapter");
    let options = texture::TextureOptions::default();
    let layer =
        |cache_id| ComplexTextureLayer { cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0 };
    let request = |id, light| ComplexSurfaceDrawRequest {
        diffuse: layer(1),
        light_map: if light { Some(layer(id)) } else { None },
        fog_map: if light { None } else { Some(layer(id)) },
        poly_flags: 0,
        texture_fields: Some((1.0, 0.0, 1.0)),
        c_alpha: 255,
        x_axis: [1.0, 0.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0, 0.0],
    };
    let vertices = |left, right| {
        [
            draw::ComplexVertexInput { coords: [left, -1.0, 0.5] },
            draw::ComplexVertexInput { coords: [right, -1.0, 0.5] },
            draw::ComplexVertexInput { coords: [right, 1.0, 0.5] },
            draw::ComplexVertexInput { coords: [left, -1.0, 0.5] },
            draw::ComplexVertexInput { coords: [right, 1.0, 0.5] },
            draw::ComplexVertexInput { coords: [left, 1.0, 0.5] },
        ]
    };
    for light in [true, false] {
        for encoded in [false, true] {
            let render = |overwrite| {
                let mut renderer = RenderLoop::new();
                let target = new_64px_target(&gpu);
                begin_identity_frame(&gpu, &mut renderer, &target, wgpu::Color::BLACK);
                let diffuse = if light { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
                renderer.upload_texture(&gpu, 1, 1, 1, &diffuse, options);
                renderer.upload_texture(&gpu, 2, 1, 1, &[127, 0, 0, 0], options);
                renderer.upload_texture(&gpu, 3, 1, 1, &[0, 127, 0, 0], options);
                renderer.queue_complex_surface(request(2, light), &vertices(-1.0, 0.0));
                if encoded {
                    renderer.clear_z(&gpu);
                }
                if overwrite {
                    renderer.upload_texture(&gpu, 2, 1, 1, &[0, 127, 0, 0], options);
                }
                renderer.queue_complex_surface(
                    request(if overwrite { 2 } else { 3 }, light),
                    &vertices(0.0, 1.0),
                );
                assert!(unlock_frame(&gpu, &mut renderer, false));
                read_64px_row(&gpu, &target)
            };
            let reference = render(false);
            let updated = render(true);
            let left = &reference[16 * 4..16 * 4 + 4];
            let right = &reference[48 * 4..48 * 4 + 4];
            assert_ne!(left, right, "light={light} encoded={encoded}");
            assert_eq!(&updated[16 * 4..16 * 4 + 4], left, "old light={light} encoded={encoded}");
            assert_eq!(&updated[48 * 4..48 * 4 + 4], right, "new light={light} encoded={encoded}");
        }
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn lumos_appear_untriggered_complex_surface_readback() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    for (id, texel) in [
        (411, [255, 0, 0, 255]),
        (412, [255, 0, 0, 128]),
        (413, [255, 0, 0, 64]),
        (414, [0, 0, 0, 32]),
        (415, [0, 255, 0, 255]),
    ] {
        loop_state.upload_texture(&created, id, 1, 1, &texel, crate::texture::TextureOptions::default());
    }
    let vertices = |z| {
        [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ]
    };
    let layer =
        |cache_id| ComplexTextureLayer { cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0 };
    let request = |cache_id, flags, fog_map| ComplexSurfaceDrawRequest {
        diffuse: layer(cache_id),
        light_map: None,
        fog_map,
        poly_flags: flags,
        texture_fields: Some((1.0, 0.0, 1.0)),
        c_alpha: 255,
        x_axis: [1.0, 0.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0, 0.0],
    };
    // LumosAppear | LumosAffected | NotSolid, optionally Occlude.
    // cAlpha=255 does not replace sampled alpha: 128-alpha red leaks
    // over blue. A fog-map alpha of 32 is doubled and added to the
    // 64-alpha diffuse, giving approximately the same effective alpha.
    for (diffuse, occlude, fog, probe, expected) in [
        (411, false, false, false, [0u8, 0, 255, 255]),
        (412, false, false, false, [127, 0, 128, 192]),
        (413, false, true, false, [127, 0, 128, 192]),
        (411, true, false, true, [0, 0, 255, 255]),
        (411, false, false, true, [0, 255, 0, 255]),
    ] {
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLUE);
        let flags = 0x00a0_0048 | if occlude { 0x8000_0000 } else { 0 };
        loop_state.queue_complex_surface(
            request(diffuse, flags, if fog { Some(layer(414)) } else { None }),
            &vertices(0.5),
        );
        if probe {
            loop_state.queue_complex_surface(request(415, 0, None), &vertices(0.9));
        }
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        let pixel = &row[32 * 4..32 * 4 + 4];
        for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
            assert!(
                got.abs_diff(want) <= 2,
                "diffuse={diffuse} occlude={occlude} fog={fog} probe={probe} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}"
            );
        }
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn lumos_disappear_pretrigger_opaque_candidate_readback() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    for (id, texel) in
        [(421, [128, 0, 0, 255]), (422, [64, 64, 64, 255]), (423, [0, 16, 0, 0]), (424, [0, 0, 255, 255])]
    {
        loop_state.upload_texture(&created, id, 1, 1, &texel, crate::texture::TextureOptions::default());
    }
    let vertices = |z| {
        [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ]
    };
    let layer =
        |cache_id| ComplexTextureLayer { cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0 };
    let request = |cache_id, flags, alpha, light_map, fog_map| ComplexSurfaceDrawRequest {
        diffuse: layer(cache_id),
        light_map,
        fog_map,
        poly_flags: flags,
        texture_fields: Some((1.0, 0.0, 1.0)),
        c_alpha: alpha,
        x_axis: [1.0, 0.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0, 0.0],
    };
    // Existing untriggered disappearing draw: Lumos+Occlude, alpha 0.
    // Candidate: clear both Lumos marker bits, alpha 255, keep Occlude.
    // Probe both with and without a farther surface to check depth.
    for candidate in [false, true] {
        for light in [false, true] {
            for fog in [false, true] {
                for probe in [false, true] {
                    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
                    let segment = loop_state.frame_uniforms_segment_count() - 1;
                    created.queue.write_buffer(
                        loop_state.frame_uniforms_segment(segment).unwrap(),
                        std::mem::offset_of!(FrameUniforms, light_map_intensity) as u64,
                        &1.0f32.to_le_bytes(),
                    );
                    let flags = if candidate { 0x8000_0008 } else { 0x8080_0048 };
                    loop_state.queue_complex_surface(
                        request(
                            421,
                            flags,
                            if candidate { 255 } else { 0 },
                            if light { Some(layer(422)) } else { None },
                            if fog { Some(layer(423)) } else { None },
                        ),
                        &vertices(0.5),
                    );
                    if probe {
                        loop_state.queue_complex_surface(request(424, 0, 255, None, None), &vertices(0.9));
                    }
                    assert!(unlock_frame(&created, &mut loop_state, false));
                    let row = read_64px_row(&created, &target);
                    let pixel = &row[32 * 4..32 * 4 + 4];
                    let expected = [
                        if candidate && light { 64u8 } else { 128 },
                        if fog { 32 } else { 0 },
                        0,
                        if candidate { 255 } else { 0 },
                    ];
                    for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
                        assert!(
                            got.abs_diff(want) <= 2,
                            "candidate={candidate} light={light} fog={fog} probe={probe} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn lumos_overlay_is_not_transparent_at_zero_alpha() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    for (id, texel) in [(431, [0, 0, 255, 255]), (432, [255, 0, 0, 128]), (433, [0, 16, 0, 32])] {
        loop_state.upload_texture(&created, id, 1, 1, &texel, crate::texture::TextureOptions::default());
    }
    let vertices = |z| {
        [
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, -1.0, z] },
            draw::ComplexVertexInput { coords: [1.0, 1.0, z] },
            draw::ComplexVertexInput { coords: [-1.0, 1.0, z] },
        ]
    };
    let layer =
        |cache_id| ComplexTextureLayer { cache_id, u_scale: 1.0, v_scale: 1.0, pan_x: 0.0, pan_y: 0.0 };
    let request = |cache_id, flags, alpha, fog_map| ComplexSurfaceDrawRequest {
        diffuse: layer(cache_id),
        light_map: None,
        fog_map,
        poly_flags: flags,
        texture_fields: Some((1.0, 0.0, 1.0)),
        c_alpha: alpha,
        x_axis: [1.0, 0.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0, 0.0],
    };
    // Two distinct, coincident draws model a possible overlay, not a
    // claim that any particular map contains this geometry. The base is
    // blue; the overlay has red RGB, half texture alpha, and green fog.
    // Inverse-alpha Lumos blend makes cAlpha=0 select overlay RGB fully.
    for (flags, alpha, z, expected) in [
        (0x8080_0048, 0, 0.5, [255u8, 32, 0, 0]),
        (0x8000_0008, 255, 0.5, [255, 32, 0, 192]),
        (0x0080_0048, 128, 0.5, [159, 20, 96, 156]),
        (0x8080_0048, 0, 0.9, [0, 0, 255, 255]),
    ] {
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        loop_state.queue_complex_surface(request(431, 0, 255, None), &vertices(0.5));
        loop_state.queue_complex_surface(request(432, flags, alpha, Some(layer(433))), &vertices(z));
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        let pixel = &row[32 * 4..32 * 4 + 4];
        for (channel, (&got, want)) in pixel.iter().zip(expected).enumerate() {
            assert!(
                got.abs_diff(want) <= 2,
                "flags={flags:#010x} alpha={alpha} z={z} channel={channel}: expected {want} +-2, got {got}; pixel={pixel:?}"
            );
        }
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn opaque_tiles_depth_test_less_equal() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
    loop_state.upload_texture(
        &created,
        302,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    loop_state.upload_texture(
        &created,
        303,
        1,
        1,
        &[0, 0, 255, 255],
        crate::texture::TextureOptions::default(),
    );
    // Depth is z (identity modelviewproj), cleared to 1.0. Smaller z is
    // nearer. The near red tile (0.5) writes depth; the far blue tile
    // (0.9) fails LessEqual against it, so red stays.
    loop_state.queue_tile(full_row_tile(302, 0.5, 0));
    loop_state.queue_tile(full_row_tile(303, 0.9, 0));
    assert!(
        unlock_frame(&created, &mut loop_state, false),
        "expected unlock_frame to find the frame begin_offscreen_frame began"
    );
    let row = read_64px_row(&created, &target);
    assert_eq!(
        &row[32 * 4..32 * 4 + 4],
        &[255u8, 0, 0, 255],
        "expected the nearer red tile at column 32 to survive the farther blue one, full row {row:?}"
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn clear_z_lets_later_far_tiles_draw_over_earlier_near_ones() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
    loop_state.upload_texture(
        &created,
        304,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    loop_state.upload_texture(
        &created,
        305,
        1,
        1,
        &[0, 0, 255, 255],
        crate::texture::TextureOptions::default(),
    );
    // Same tiles as opaque_tiles_depth_test_less_equal, with ClearZ
    // between them: the depth buffer is back at 1.0, so the far blue
    // tile passes LessEqual and overwrites the red one.
    loop_state.queue_tile(full_row_tile(304, 0.5, 0));
    loop_state.clear_z(&created);
    loop_state.queue_tile(full_row_tile(305, 0.9, 0));
    assert!(
        unlock_frame(&created, &mut loop_state, false),
        "expected unlock_frame to find the frame begin_offscreen_frame began"
    );
    let row = read_64px_row(&created, &target);
    assert_eq!(
        &row[32 * 4..32 * 4 + 4],
        &[0u8, 0, 255, 255],
        "expected blue to overwrite red at column 32 after clear_z, full row {row:?}"
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn blit_frames_are_gamma_corrected_by_the_last_scene_gamma() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let dir = std::env::temp_dir().join(format!(
        "hp2_blit_gamma_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("expected a writable temp directory");
    let mut loop_state = RenderLoop::new();
    loop_state.capture = Some(capture::FrameCapture::new(dir.clone(), String::new(), None));

    // Scene cleared to 64/255 gray; the last SetSceneNode's gamma is
    // 2.0, so the blit must output (64/255)^(1/2) = 0.501 -> 128.
    let gray = 64.0 / 255.0;
    begin_capture_only_frame(
        &created,
        &mut loop_state,
        2,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::Color { r: gray, g: gray, b: gray, a: 1.0 },
    );
    let mut scene = reference_perspective_scene();
    scene.gamma = 2.0;
    loop_state.set_scene_node(&created.device, &created.queue, &scene);
    assert!(unlock_frame(&created, &mut loop_state, true));

    let mut reader = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(dir.join("frame_000000.png")).expect("expected frame_000000.png to be written"),
    ))
    .read_info()
    .expect("expected a valid PNG header");
    let mut buffer = vec![0; reader.output_buffer_size().expect("expected a frame size")];
    reader.next_frame(&mut buffer).expect("expected the PNG pixel data to decode");
    for (index, channel) in buffer.iter().enumerate() {
        assert!(
            channel.abs_diff(128) <= 1,
            "byte {index}: expected gamma-corrected 128, got {channel} (full {buffer:?})"
        );
    }
    std::fs::remove_dir_all(&dir).expect("expected the temp capture dir to be removable");
}

/// One native-text glyph (8x1 raster, all 255) drawn through the atlas.
fn native_text_test_layout(clip: bool, clip_x: f32) -> native_text::NativeTextLayout {
    native_text::NativeTextLayout {
        start_x: 0,
        start_y: 0,
        origin_x: 0.0,
        origin_y: 49.5,
        clip_x,
        clip_y: 100.0,
        clip,
        poly_flags: 0,
        color: [1.0, 1.0, 1.0, 1.0],
    }
}

fn native_text_test_glyph(draw_left: f64) -> native_text::NativeTextGlyph {
    native_text::NativeTextGlyph {
        key: text_atlas::GlyphKey {
            font_identity: "native-text-test-font".to_owned(),
            glyph: 7,
            raster_point_size_64: 64 * 12,
            antialias: true,
            subpixel: false,
        },
        draw_left,
        draw_top: 0.0,
        raster_width: 8,
        raster_height: 1,
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn native_text_glyph_draws_through_the_atlas() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    let glyphs = [native_text_test_glyph(0.0)];
    let layout = native_text_test_layout(false, 100.0);

    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
    let mut calls = 0usize;
    let mut rasterize = |_index: usize| {
        calls += 1;
        Some(vec![255u8; 8])
    };
    assert!(loop_state.draw_native_text(&created, &layout, &glyphs, &[], 50.0, 50.0, &mut rasterize,));
    assert_eq!(calls, 1, "a cache miss must rasterize exactly once");
    assert!(unlock_frame(&created, &mut loop_state, false));
    let row = read_64px_row(&created, &target);
    assert!(row[2 * 4] > 200, "glyph column 2 should be lit: {row:?}");
    assert_eq!(row[60 * 4], 0, "column 60 is past the glyph and must stay black");

    // Second frame, same glyph: the atlas hit must not rasterize again.
    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
    let mut calls = 0usize;
    let mut rasterize = |_index: usize| {
        calls += 1;
        Some(vec![255u8; 8])
    };
    assert!(loop_state.draw_native_text(&created, &layout, &glyphs, &[], 50.0, 50.0, &mut rasterize,));
    assert_eq!(calls, 0, "a cache hit must not rasterize");
    assert!(unlock_frame(&created, &mut loop_state, false));
    let row = read_64px_row(&created, &target);
    assert!(row[2 * 4] > 200, "cached glyph column 2 should still be lit");
}

#[test]
#[ignore = "needs a real GPU adapter"]
fn native_text_survives_live_mipmap_changes() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    let glyphs = [native_text_test_glyph(0.0)];
    let layout = native_text_test_layout(false, 100.0);
    // Reuse the same glyph across both transitions: stale atlas hits must not hide it.
    for mipmaps in [true, false, true] {
        loop_state.set_quality(Quality {
            mipmaps,
            alpha_to_coverage: true,
            smooth_lightmaps: true,
            post: draw::WorldPost::default(),
            hdr: false,
        });
        begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
        assert!(
            loop_state.draw_native_text(&created, &layout, &glyphs, &[], 50.0, 50.0, &mut |_| Some(
                vec![255u8; 8]
            ),),
            "glyph submission after mipmaps={mipmaps}"
        );
        assert!(unlock_frame(&created, &mut loop_state, false));
        let row = read_64px_row(&created, &target);
        assert!(row[2 * 4] > 200, "glyph disappeared after mipmaps={mipmaps}");
        assert_eq!(row[60 * 4], 0, "background must remain clear");
    }
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn native_text_rasterize_failure_queues_nothing() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    let glyphs = [native_text_test_glyph(0.0)];
    let layout = native_text_test_layout(false, 100.0);

    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
    let mut rasterize = |_index: usize| None;
    assert!(!loop_state.draw_native_text(&created, &layout, &glyphs, &[], 50.0, 50.0, &mut rasterize,));
    assert!(unlock_frame(&created, &mut loop_state, false));
    let row = read_64px_row(&created, &target);
    assert!(
        row.chunks(4).all(|pixel| pixel == [0, 0, 0, 255]),
        "a failed draw must leave the clear color: {row:?}"
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn native_text_clipped_glyph_queues_no_tile() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let mut loop_state = RenderLoop::new();
    let target = new_64px_target(&created);
    // Glyph starts at x=10, entirely right of clip_x=4: fully clipped.
    let glyphs = [native_text_test_glyph(10.0)];
    let layout = native_text_test_layout(true, 4.0);

    begin_identity_frame(&created, &mut loop_state, &target, wgpu::Color::BLACK);
    let mut rasterize = |_index: usize| Some(vec![255u8; 8]);
    assert!(loop_state.draw_native_text(&created, &layout, &glyphs, &[], 50.0, 50.0, &mut rasterize,));
    assert!(loop_state.batches.is_empty(), "a fully clipped glyph must queue no tile");
}
