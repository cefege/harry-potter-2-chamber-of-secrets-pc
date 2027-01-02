//! Frame lifetime: `lock_frame` and its capture/offscreen variants, batch dispatch,
//! `unlock_frame` presentation and presented-frame capture.

use super::*;

/// Replaces the per-frame-begin half of `UWgpuRenderDevice::Lock`
/// (plan's still-open "real draw-call forwarding" item's first piece:
/// nothing is drawn by this function itself, but it is the real
/// per-tick entry point any future draw-call forwarding will record
/// into). Reconfigures the surface only when `width`/`height` differ
/// from the last configured size (`loop_state.configured_size`) --
/// cheap on every other call, including every call at a steady
/// resolution, which is the common case. Begins a render pass that
/// clears to `clear_color` and records nothing else; the pass is
/// ended (not `unlock_frame`'s concern -- `begin_render_pass` returning
/// a pass borrowing `encoder` would make storing both in
/// `InProgressFrame` a self-referential-struct problem) before this
/// function returns, so a draw-call forwarder landing later will need
/// its own render pass, not this clear pass still open.
///
/// `Outdated` additionally clears `loop_state.configured_size`, so the
/// *next* `lock_frame` call reconfigures rather than repeating the
/// same stale configuration -- `Surface::get_current_texture`'s own
/// doc says exactly that ("Call Surface::configure() and try again")
/// for this code.
///
/// Fails (and leaves `loop_state.in_progress` untouched, i.e. `None`
/// or whatever a previous successful `lock_frame` left it as) on a
/// non-`None` surface whose format/present-mode list is empty, or on
/// `get_current_texture` returning anything other than `Success`/
/// `Suboptimal` -- see `FrameOutcome`'s own doc for what each code
/// means. Every outcome is tallied into `loop_state.counts()`.
pub fn lock_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    clear_color: wgpu::Color,
    present_mode: wgpu::PresentMode,
) -> FrameOutcome {
    loop_state.discard_in_progress_frame();
    // Cleared here, regardless of this call's own outcome below --
    // segments/queued draws are strictly per-frame (RenderLoop::
    // frame_uniforms_segments's own doc has the full real reasoning),
    // so a stale leftover from a frame whose own unlock_frame was
    // never reached (e.g. a skipped Unlock) must never leak into the
    // next one.
    loop_state.frame_uniforms_segments.clear();
    loop_state.batches.clear();
    // XOpenGL reuses the last SetSceneNode projection for 2D draws in frames
    // that never call it (modelviewprojMat, XOpenGL.cpp:1832/1879). Seed the
    // frame's segment from last_scene so those draws are not dropped.
    if let Some(scene) = loop_state.last_scene {
        loop_state.set_scene_node(&created.device, &created.queue, &scene);
    }
    loop_state.present_viewport = None;
    let Some(surface) = created.surface.as_ref() else {
        loop_state.counts.other_failure += 1;
        return FrameOutcome::NoSurface;
    };
    if let Err(error) = configure_surface(created, loop_state, width, height, present_mode) {
        loop_state.counts.other_failure += 1;
        return match error {
            SurfaceConfigureError::NoSurface => FrameOutcome::NoSurface,
            SurfaceConfigureError::NoDefaultConfig => FrameOutcome::NoDefaultConfig,
        };
    }
    let pacing = native_pacing_enabled();
    #[cfg(target_os = "macos")]
    let display_sync = if pacing { macos::display_sync_enabled(surface) } else { None };
    #[cfg(not(target_os = "macos"))]
    let display_sync = None;
    let flush_start = if pacing { native_pacing_now_ns() } else { 0 };
    #[cfg(target_os = "macos")]
    macos::flush_pending_layer_changes();
    let flush_end = if pacing { native_pacing_now_ns() } else { 0 };
    let acquired = surface.get_current_texture();
    if pacing {
        let acquire_end = native_pacing_now_ns();
        let outcome = match &acquired {
            wgpu::CurrentSurfaceTexture::Success(_) => "success",
            wgpu::CurrentSurfaceTexture::Suboptimal(_) => "suboptimal",
            wgpu::CurrentSurfaceTexture::Timeout => "timeout",
            wgpu::CurrentSurfaceTexture::Occluded => "occluded",
            wgpu::CurrentSurfaceTexture::Outdated => "outdated",
            wgpu::CurrentSurfaceTexture::Lost => "lost",
            wgpu::CurrentSurfaceTexture::Validation => "validation",
        };
        NATIVE_PACING_RECORDS.with(|records| {
            records.borrow_mut().push(NativePacingRecord::Acquire {
                flush_start,
                flush_end,
                acquire_end,
                requested: present_mode,
                configured: loop_state.configured_present_mode,
                display_sync,
                outcome,
            })
        });
    }
    let (texture, is_suboptimal) = match acquired {
        wgpu::CurrentSurfaceTexture::Success(texture) => (texture, false),
        wgpu::CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
        wgpu::CurrentSurfaceTexture::Timeout => {
            loop_state.counts.other_failure += 1;
            return FrameOutcome::Timeout;
        }
        wgpu::CurrentSurfaceTexture::Occluded => {
            loop_state.counts.occluded += 1;
            // ReadPixels is also used by ordinary cutscene screenshot
            // commands. Keep its completed scene independent of window
            // visibility and of optional capture/report configuration.
            if let Some(format) = surface_color_format(
                &surface.get_capabilities(&created.adapter).formats,
                loop_state.srgb_framebuffer,
            ) {
                begin_capture_only_frame(created, loop_state, width, height, format, clear_color);
            }
            return FrameOutcome::Occluded;
        }
        wgpu::CurrentSurfaceTexture::Outdated => {
            loop_state.configured_size = None;
            loop_state.counts.outdated += 1;
            return FrameOutcome::Outdated;
        }
        wgpu::CurrentSurfaceTexture::Lost => {
            // Same reconfigure-on-next-call treatment as Outdated:
            // without this, a later Lock at the same (width, height)
            // would skip surface.configure (since the cached size
            // still matches) and keep getting Lost forever instead of
            // ever recovering -- e.g. after a display or Space change,
            // or a fullscreen toggle. Missing here was a real bug, not
            // just an inconsistency with Outdated's own handling
            // (caught on review).
            loop_state.configured_size = None;
            loop_state.counts.other_failure += 1;
            return FrameOutcome::Lost;
        }
        wgpu::CurrentSurfaceTexture::Validation => {
            loop_state.counts.other_failure += 1;
            return FrameOutcome::Validation;
        }
    };
    // XOpenGL renders every frame into its FBO and only blits it to the
    // window in Unlock (XOpenGL.cpp:2771-2825); the surface texture is
    // the post-process output, not the draw target.
    let output_view = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
    let output_width = texture.texture.width();
    let output_height = texture.texture.height();
    let (scene_width, scene_height) = loop_state.logical_scene_size.unwrap_or((output_width, output_height));
    loop_state.present_viewport = loop_state
        .logical_scene_size
        .map(|_| aspect_fit(output_width, output_height, scene_width, scene_height));
    let scene =
        loop_state.ensure_scene_target(&created.device, scene_width, scene_height, texture.texture.format());
    begin_offscreen_frame(created, loop_state, &scene, clear_color);
    if let Some(frame) = loop_state.in_progress.as_mut() {
        frame.presentable = FramePresentable::Surface(texture);
        frame.output = Some(output_view);
        frame.suboptimal = is_suboptimal;
    }
    // Not counted as `presented` here: a successful lock_frame only
    // means a frame was *acquired*, not that it will actually reach
    // the screen -- unlock_frame(present: false) (Blit=0, e.g. a
    // hit-testing pass) never presents it at all. The real `presented`
    // tally belongs in unlock_frame, counting only calls that actually
    // present (caught on review: counting here would have
    // over-counted relative to what Build/run_wgpu_smoke.py's
    // presented>0 check is meant to mean).
    FrameOutcome::Presented
}
/// Engine-owner adapter that keeps WGPU SDK types behind this crate's feature boundary.
pub fn lock_frame_rgba(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    clear_color: [f32; 4],
    vsync: u8,
) -> FrameOutcome {
    let present_mode = match vsync {
        0 => wgpu::PresentMode::Immediate,
        2 => wgpu::PresentMode::FifoRelaxed,
        _ => wgpu::PresentMode::Fifo,
    };
    lock_frame(
        created,
        loop_state,
        width,
        height,
        wgpu::Color {
            r: f64::from(clear_color[0]),
            g: f64::from(clear_color[1]),
            b: f64::from(clear_color[2]),
            a: f64::from(clear_color[3]),
        },
        present_mode,
    )
}

/// Begin a capture/readback frame on a headless device, without creating or
/// pretending to present a window surface.
pub fn lock_capture_only_frame_rgba(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    clear_color: [f32; 4],
) -> FrameOutcome {
    loop_state.ensure_capture_initialized();
    // Share the non-presented-frame counter with occluded surface frames.
    loop_state.counts.occluded += 1;
    let format = if loop_state.srgb_framebuffer {
        wgpu::TextureFormat::Bgra8UnormSrgb
    } else {
        wgpu::TextureFormat::Bgra8Unorm
    };
    begin_capture_only_frame(
        created,
        loop_state,
        width,
        height,
        format,
        wgpu::Color {
            r: f64::from(clear_color[0]),
            g: f64::from(clear_color[1]),
            b: f64::from(clear_color[2]),
            a: f64::from(clear_color[3]),
        },
    );
    FrameOutcome::CaptureOnly
}

/// Real `lock_frame`/`unlock_frame` encoder-and-draw-queue machinery,
/// exercised against a caller-owned offscreen `&wgpu::Texture`
/// instead of acquiring one from a real surface -- the real
/// production entry point for every actual `WgpuDrv.cpp` call site is
/// still `lock_frame` alone; this exists only so this crate's own
/// tests can drive the *real* `RenderLoop` code (not a hand-written
/// replica of its reasoning) while no real OS window is available
/// (this session's own established constraint: a Rust `#[test]`
/// cannot create one on macOS). Always succeeds (no `Occluded`/
/// `Timeout`/etc. to report -- those are real `Surface::
/// get_current_texture` outcomes an offscreen `wgpu::Texture` has no
/// equivalent of) and always marks the frame non-suboptimal (no
/// surface to reconfigure). Panics (`debug_assert!`-free, a real
/// `assert!`, since a caller passing a non-`RENDER_ATTACHMENT`
/// texture is a real programming error, not a runtime condition) if
/// `target` was not created with `TextureUsages::RENDER_ATTACHMENT`.
pub fn begin_offscreen_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    target: &wgpu::Texture,
    clear_color: wgpu::Color,
) {
    assert!(
        target.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT),
        "begin_offscreen_frame's target must be created with TextureUsages::RENDER_ATTACHMENT"
    );
    loop_state.discard_in_progress_frame();
    cold_trace::begin_frame();
    // Same real per-frame reset lock_frame itself does -- see its own
    // comment at the equivalent point for the full reasoning.
    loop_state.world_scale_state.begin_frame();
    loop_state.frame_uniforms_segments.clear();
    loop_state.batches.clear();
    // XOpenGL reuses the last SetSceneNode projection for 2D draws in frames
    // that never call it (modelviewprojMat, XOpenGL.cpp:1832/1879). Seed the
    // frame's segment from last_scene so those draws are not dropped.
    if let Some(scene) = loop_state.last_scene {
        loop_state.set_scene_node(&created.device, &created.queue, &scene);
    }
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = created.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("hp2-wgpu offscreen frame encoder"),
    });
    if loop_state.gpu_timing.is_none() && created.device.features().contains(wgpu::Features::TIMESTAMP_QUERY)
    {
        loop_state.gpu_timing = Some(gpu_timing::GpuTiming::new(&created.device, &created.queue));
    }
    let gpu_sample = loop_state.gpu_timing.as_mut().and_then(|timing| timing.begin(&created.device));
    let depth_view = loop_state.ensure_depth_target(&created.device, target.width(), target.height()).clone();
    {
        let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hp2-wgpu offscreen clear pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear_color), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(depth_clear_attachment(&depth_view)),
            timestamp_writes: loop_state
                .gpu_timing
                .as_ref()
                .zip(gpu_sample.as_ref())
                .map(|(timing, sample)| timing.start_writes(sample)),
            ..Default::default()
        });
    }
    if let Some(trace) = loop_state.texture_trace.as_mut() {
        trace.frame += 1;
        trace.updates = 0;
    }
    loop_state.in_progress = Some(InProgressFrame {
        size: (target.width(), target.height()),
        color_drawn: false,
        presentable: FramePresentable::Offscreen,
        view,
        output: None,
        encoder,
        gpu_sample,
        color_format: target.format(),
        color_sampleable: target.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING),
        samples: 1,
        suboptimal: false,
    });
}

/// Depth attachment that clears to 1.0 (`glClearDepth(1.0)` +
/// `glClear(GL_DEPTH_BUFFER_BIT)`, XOpenGL.cpp:2528-2546/3039).
pub(crate) fn depth_clear_attachment(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
        stencil_ops: None,
    }
}

/// `FramePresentable::CaptureOnly`'s frame start: (re)uses
/// `loop_state.capture_target` at `width`x`height`/`format`, then
/// begins the frame into it exactly like `begin_offscreen_frame`.
pub(crate) fn begin_capture_only_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    clear_color: wgpu::Color,
) {
    let target = match loop_state.capture_target.take() {
        Some(texture)
            if texture.width() == width && texture.height() == height && texture.format() == format =>
        {
            texture
        }
        _ => created.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hp2-wgpu occluded capture target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        }),
    };
    let (scene_width, scene_height) = loop_state.logical_scene_size.unwrap_or((width, height));
    loop_state.present_viewport =
        loop_state.logical_scene_size.map(|_| aspect_fit(width, height, scene_width, scene_height));
    let scene = loop_state.ensure_scene_target(&created.device, scene_width, scene_height, format);
    begin_offscreen_frame(created, loop_state, &scene, clear_color);
    if let Some(frame) = loop_state.in_progress.as_mut() {
        frame.presentable = FramePresentable::CaptureOnly(target.clone());
        frame.output = Some(target.create_view(&wgpu::TextureViewDescriptor::default()));
    }
    loop_state.capture_target = Some(target);
}

/// Dispatches `batches` into `frame.encoder`, lazily building
/// whatever pipelines/sampler/`dummy_texture` they need, in real push
/// order (`Batch`'s own doc has the full real citation for why real
/// call order, not a per-primitive-kind fixed order, is required).
/// Does not submit `frame.encoder` or touch `loop_state.in_progress`
/// at all -- shared by two real callers with two different real
/// submit/frame-lifetime needs of their own: `unlock_frame` (frame-
/// end, submits once itself afterward) and `RenderLoop::
/// flush_pending_batches` (mid-frame, submits and replaces `frame.
/// encoder` with a fresh one itself afterward, keeping the frame
/// open for more draws). A `Tiles`/`Triangles`/`Complex` batch
/// referencing a `cache_id` that was never (or not yet) uploaded into
/// `loop_state.texture_cache` is skipped cleanly (not a panic) -- a
/// real, reachable transient condition, matching `queue_tile`'s own
/// doc. Each chunk's own real `DrawID`s are re-indexed to start at
/// `0`, chunked at `draw::MAX_DRAWS` (matching the real GLSL
/// batcher's own `Flush(true)`-when-full behavior, `DrawSimple.cpp:
/// 68-69`/`DrawTile.cpp:188-197`, no line or tile is ever lost).
pub(crate) fn dispatch_batches(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    frame: &mut InProgressFrame,
    batches: Vec<Batch>,
    retain_reads: bool,
) {
    // Only retain readers if this encoder will remain open after dispatch.
    if retain_reads {
        for batch in &batches {
            for (id, role) in batch.payload.texture_reads() {
                if let Some(id) = id {
                    *loop_state.encoded_texture_reads.entry(id).or_insert(0) |= role;
                }
            }
        }
    }
    frame.color_drawn |= batches.iter().any(|batch| batch.state.color_write);
    // Every (kind, format, RenderState) a batch uses needs its own
    // pipeline (RenderLoop::line_pipelines' own doc).
    let format = frame.color_format;
    let device = &created.device;
    // All draws of this flush replay in one render pass (`draw::DrawArena`).
    let mut arena = draw::DrawArena::default();
    let pipeline_started = cold_trace::start();
    let pipeline_count = |state: &RenderLoop| {
        state.line_pipelines.len()
            + state.tile_pipelines.len()
            + state.point_pipelines.len()
            + state.gouraud_pipelines.len()
            + state.complex_pipelines.len()
    };
    let before = pipeline_started.map(|_| pipeline_count(loop_state)).unwrap_or(0);
    for batch in &batches {
        let key = (format, batch.state, frame.samples);
        match &batch.payload {
            BatchPayload::Lines(_) => {
                loop_state.line_pipelines.entry(key).or_insert_with(|| {
                    draw::SimpleLinePipeline::new_with_samples(device, format, batch.state, frame.samples)
                });
            }
            BatchPayload::Tiles { .. } => {
                loop_state.tile_pipelines.entry(key).or_insert_with(|| {
                    draw::TilePipeline::new_with_samples(device, format, batch.state, frame.samples)
                });
            }
            BatchPayload::Points(_) => {
                loop_state.point_pipelines.entry(key).or_insert_with(|| {
                    draw::SimpleTrianglePipeline::new_with_samples(device, format, batch.state, frame.samples)
                });
            }
            BatchPayload::Triangles { .. } => {
                loop_state.gouraud_pipelines.entry(key).or_insert_with(|| {
                    draw::GouraudPipeline::new_with_samples(device, format, batch.state, frame.samples)
                });
            }
            BatchPayload::Complex { .. } => {
                loop_state.complex_pipelines.entry(key).or_insert_with(|| {
                    draw::ComplexPipeline::new_with_samples(device, format, batch.state, frame.samples)
                });
            }
        }
    }
    if pipeline_started.is_some() {
        cold_trace::pipelines(pipeline_started, pipeline_count(loop_state) - before);
    }
    // Every resident texture a batch will bind needs its own key's
    // sampler (RenderLoop::samplers' own doc).
    for batch in &batches {
        match &batch.payload {
            BatchPayload::Tiles { cache_id, .. } | BatchPayload::Triangles { cache_id, .. } => {
                loop_state.ensure_sampler(&created.device, *cache_id);
            }
            BatchPayload::Complex { diffuse_cache_id, light_map_cache_id, fog_map_cache_id, .. } => {
                loop_state.ensure_sampler(&created.device, *diffuse_cache_id);
                for id in [light_map_cache_id, fog_map_cache_id].into_iter().flatten() {
                    loop_state.ensure_sampler(&created.device, *id);
                }
            }
            BatchPayload::Lines(_) | BatchPayload::Points(_) => {}
        }
    }
    // Real 1x1 opaque white dummy texture (RenderLoop::dummy_texture's
    // own doc has the full real reasoning) -- only actually needed
    // when some real Complex batch is missing a real light-map or
    // fog-map binding (light_map_cache_id/fog_map_cache_id is None
    // for whichever of the two is absent -- a batch can have either,
    // both, or neither None).
    if loop_state.dummy_texture.is_none()
        && batches.iter().any(|b| {
            matches!(
                &b.payload,
                BatchPayload::Complex { light_map_cache_id: None, .. }
                    | BatchPayload::Complex { fog_map_cache_id: None, .. }
            )
        })
    {
        loop_state.dummy_texture =
            Some(texture::create_gpu_texture(created, 1, 1, &[255, 255, 255, 255], false));
    }

    // lock_frame/begin_offscreen_frame always create it before any
    // frame can be in progress.
    let depth_target =
        &loop_state.depth_target.as_ref().expect("the frame-begin functions create the depth target").1;
    for batch in &batches {
        let key = (format, batch.state, frame.samples);
        let buffer = &loop_state.frame_uniforms_segments[batch.segment];
        match &batch.payload {
            BatchPayload::Lines(lines) => {
                let pipeline = &loop_state.line_pipelines[&key];
                let mut vertices = Vec::new();
                let mut draw_params: Vec<draw::DrawParams> = Vec::new();
                for line in lines {
                    // Real GLSL batcher's own Flush(true)-when-full
                    // behavior (DrawSimple.cpp:68-69) -- chunk, never
                    // drop; queue_line's own doc has the full
                    // reasoning.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_line(pipeline, buffer, &vertices, &draw_params);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    vertices.push(draw::LineVertex { coords: line.p1, draw_id });
                    vertices.push(draw::LineVertex { coords: line.p2, draw_id });
                    draw_params.push(draw::DrawParams { draw_color: line.color });
                }
                if !draw_params.is_empty() {
                    arena.push_line(pipeline, buffer, &vertices, &draw_params);
                }
            }
            BatchPayload::Tiles { cache_id, entries } => {
                // A cache_id never (or not yet) uploaded is a real,
                // reachable transient condition -- queue_tile's own
                // doc has the full reasoning -- dropped cleanly, not
                // a panic.
                let Some(cached) = loop_state.texture_cache.get(*cache_id) else {
                    continue;
                };
                let pipeline = &loop_state.tile_pipelines[&key];
                let sampler = loop_state.sampler_for(cached);
                let mut vertices: Vec<draw::TileVertex> = Vec::new();
                let mut draw_params: Vec<draw::TileDrawParams> = Vec::new();
                for tile in entries {
                    // Same real chunk-not-drop reasoning as the
                    // Lines arm above, this time matching DrawTile.
                    // cpp:188-197's own CanBuffer/Flush check.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_tile(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    let draw::TileQuadCorners { top_left, top_right, bottom_right, bottom_left } =
                        tile.corners;
                    // Real DrawTile.cpp:219-241's own two-triangle,
                    // shared-diagonal layout: top_left/bottom_right
                    // each appear in both triangles.
                    vertices.push(draw::TileVertex { coords: top_left.0, draw_id, tex_coords: top_left.1 });
                    vertices.push(draw::TileVertex { coords: top_right.0, draw_id, tex_coords: top_right.1 });
                    vertices.push(draw::TileVertex {
                        coords: bottom_right.0,
                        draw_id,
                        tex_coords: bottom_right.1,
                    });
                    vertices.push(draw::TileVertex { coords: top_left.0, draw_id, tex_coords: top_left.1 });
                    vertices.push(draw::TileVertex {
                        coords: bottom_right.0,
                        draw_id,
                        tex_coords: bottom_right.1,
                    });
                    vertices.push(draw::TileVertex {
                        coords: bottom_left.0,
                        draw_id,
                        tex_coords: bottom_left.1,
                    });
                    draw_params.push(draw::TileDrawParams {
                        draw_color: tile.draw_color,
                        draw_flags: tile.draw_flags,
                        _padding: [0; 3],
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_tile(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                }
            }
            BatchPayload::Points(points) => {
                let pipeline = &loop_state.point_pipelines[&key];
                let mut vertices: Vec<draw::LineVertex> = Vec::new();
                let mut draw_params: Vec<draw::DrawParams> = Vec::new();
                for point in points {
                    // Same real chunk-not-drop reasoning as the
                    // Lines/Tiles arms above.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_point(pipeline, buffer, &vertices, &draw_params);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    let draw::PointQuadCorners { top_left, top_right, bottom_right, bottom_left } =
                        point.corners;
                    // Same real two-triangle, shared-diagonal layout
                    // as the Tiles arm's own TileQuadCorners (no
                    // tex_coords here -- LineVertex has none).
                    vertices.push(draw::LineVertex { coords: top_left, draw_id });
                    vertices.push(draw::LineVertex { coords: top_right, draw_id });
                    vertices.push(draw::LineVertex { coords: bottom_right, draw_id });
                    vertices.push(draw::LineVertex { coords: top_left, draw_id });
                    vertices.push(draw::LineVertex { coords: bottom_right, draw_id });
                    vertices.push(draw::LineVertex { coords: bottom_left, draw_id });
                    draw_params.push(draw::DrawParams { draw_color: point.color });
                }
                if !draw_params.is_empty() {
                    arena.push_point(pipeline, buffer, &vertices, &draw_params);
                }
            }
            BatchPayload::Triangles { cache_id, meshes } => {
                // Same real reachable-transient-condition reasoning
                // as the Tiles arm above.
                let Some(cached) = loop_state.texture_cache.get(*cache_id) else {
                    continue;
                };
                let pipeline = &loop_state.gouraud_pipelines[&key];
                let sampler = loop_state.sampler_for(cached);
                let mut vertices: Vec<draw::GouraudVertex> = Vec::new();
                let mut draw_params: Vec<draw::GouraudDrawParams> = Vec::new();
                for mesh in meshes {
                    // Same real chunk-not-drop reasoning as the
                    // Lines/Tiles/Points arms above -- one real mesh
                    // is one draw_id/one draw_params entry here (like
                    // one tile is one draw_id), regardless of how
                    // many actual GPU vertices that one mesh itself
                    // contributes (variable, unlike Tile's fixed 6).
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_gouraud(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    vertices.extend(mesh.vertices.iter().map(|v| draw::GouraudVertex {
                        coords: v.coords,
                        draw_id,
                        tex_coords: v.tex_coords,
                        light_color: v.light_color,
                        fog_color: v.fog_color,
                    }));
                    draw_params.push(draw::GouraudDrawParams {
                        diffuse_info: mesh.diffuse_info,
                        draw_color: mesh.draw_color,
                        draw_flags: mesh.draw_flags,
                        _padding: [0; 3],
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_gouraud(pipeline, buffer, &vertices, &draw_params, &cached.view, sampler);
                }
            }
            BatchPayload::Complex { diffuse_cache_id, light_map_cache_id, fog_map_cache_id, surfaces } => {
                // Same real reachable-transient-condition reasoning
                // as the Tiles/Triangles arms above -- the real
                // diffuse texture specifically, not degradable the
                // way light-map/fog-map are (queue_complex_surface's
                // own doc has the full real reasoning for both).
                let Some(diffuse_cached) = loop_state.texture_cache.get(*diffuse_cache_id) else {
                    continue;
                };
                let pipeline = &loop_state.complex_pipelines[&key];
                let sampler = loop_state.sampler_for(diffuse_cached);
                // A real light-map/fog-map cache_id here is always
                // already resident (queue_complex_surface only ever
                // records Some(cache_id) after a successful real
                // texture_cache.get) -- the dummy texture (RenderLoop::
                // dummy_texture's own doc) covers the real None case,
                // just ensured above whenever any batch needs it. It only
                // fills the bind group layout (its DF_LightMap/DF_FogMap
                // flag is off), so the diffuse sampler serves it.
                let layer = |cache_id: &Option<u64>| match cache_id {
                    Some(id) => {
                        let cached = loop_state
                            .texture_cache
                            .get(*id)
                            .expect("queue_complex_surface only records an already-cached id");
                        (&cached.view, loop_state.sampler_for(cached))
                    }
                    None => (
                        &loop_state
                            .dummy_texture
                            .as_ref()
                            .expect("dummy_texture was just ensured above")
                            .view,
                        sampler,
                    ),
                };
                let (light_map_view, light_map_sampler) = layer(light_map_cache_id);
                let (fog_map_view, fog_map_sampler) = layer(fog_map_cache_id);
                let mut vertices: Vec<draw::ComplexVertex> = Vec::new();
                let mut draw_params: Vec<draw::ComplexDrawParams> = Vec::new();
                for surface in surfaces {
                    // Same real chunk-not-drop reasoning as the
                    // Tiles/Triangles arms above -- one real surface
                    // is one draw_id/one draw_params entry, regardless
                    // of its own variable vertex count.
                    if draw_params.len() >= draw::MAX_DRAWS {
                        arena.push_complex(
                            pipeline,
                            buffer,
                            &vertices,
                            &draw_params,
                            [
                                (&diffuse_cached.view, sampler),
                                (light_map_view, light_map_sampler),
                                (fog_map_view, fog_map_sampler),
                            ],
                        );
                        vertices.clear();
                        draw_params.clear();
                    }
                    let draw_id = draw_params.len() as u32;
                    vertices.extend(
                        surface.vertices.iter().map(|v| draw::ComplexVertex { coords: v.coords, draw_id }),
                    );
                    draw_params.push(draw::ComplexDrawParams {
                        diffuse_uv: surface.diffuse_uv,
                        light_map_uv: surface.light_map_uv,
                        fog_map_uv: surface.fog_map_uv,
                        diffuse_info: surface.diffuse_info,
                        x_axis: surface.x_axis,
                        y_axis: surface.y_axis,
                        draw_flags: surface.draw_flags,
                        _padding: [0; 3],
                    });
                }
                if !draw_params.is_empty() {
                    arena.push_complex(
                        pipeline,
                        buffer,
                        &vertices,
                        &draw_params,
                        [
                            (&diffuse_cached.view, sampler),
                            (light_map_view, light_map_sampler),
                            (fog_map_view, fog_map_sampler),
                        ],
                    );
                }
            }
        }
    }
    arena.submit(&created.device, &created.queue, &mut frame.encoder, &frame.view, depth_target);
}

/// Replaces the per-frame-end half of `UWgpuRenderDevice::Unlock`.
/// `present`, matching the real `Unlock(UBOOL Blit)`'s own parameter
/// (`ThirdParty/XOpenGLDrv/Src/XOpenGL.cpp`'s own `Unlock` only blits
/// when `Blit` is set -- used for render passes that should not
/// actually reach the screen, e.g. hit-testing passes): `true` submits
/// and presents the frame `lock_frame` began; `false` submits without
/// presenting and invalidates the surface configuration. Vulkan does not
/// release discarded swapchain images, so the next lock must recreate the
/// swapchain. Never calls
/// `queue.present` at all for a `FramePresentable::Offscreen` frame
/// (`begin_offscreen_frame`'s own doc), regardless of `present` --
/// there is no real surface to present to.
///
/// Before submitting, flushes `loop_state.batches` (`RenderLoop::
/// queue_line`/`queue_tile`) into the frame's own `CommandEncoder`,
/// *after* the clear pass already recorded into it, in real push
/// order (`Batch`'s own doc has the full real citation for why real
/// call order, not a per-primitive-kind fixed order, is required):
/// one combined `Load`-mode `record()` call per batch (or per
/// `draw::MAX_DRAWS`-sized chunk of a batch, for any batch larger
/// than that -- matching the real GLSL batcher's own `Flush(true)`-
/// when-full behavior, `DrawSimple.cpp:68-69`/`DrawTile.cpp:188-197`,
/// no line or tile is ever lost), each bound to its own batch's real
/// segment (`RenderLoop::frame_uniforms_segments`'s own doc has the
/// full real bug this fixes) rather than one pass for the whole frame
/// sharing a single `FrameUniforms` buffer, and not one GPU operation
/// per engine draw call either (matching this crate's own real GLSL-
/// batching precedent: one real GPU draw call batches many logical
/// ones via `DrawID`). Each chunk's own real `DrawID`s are re-indexed
/// to start at `0`. A `Tiles` batch referencing a `cache_id` that was
/// never (or not yet) uploaded into `loop_state.texture_cache` is
/// skipped cleanly (not a panic) -- a real, reachable transient
/// condition, matching `queue_tile`'s own doc. Skipped entirely
/// (queue cleared either way) if nothing was queued.
///
/// `loop_state.counts.presented` is incremented here, not in
/// `lock_frame`, and only when `present` is `true` -- a successful
/// `lock_frame` only acquired a frame; `unlock_frame(present: false)`
/// never actually presents it, and counting it as `presented` would
/// have over-counted relative to what callers like
/// `Build/run_wgpu_smoke.py`'s `presented > 0` check mean by the name
/// (caught on review, not self-caught). A `Suboptimal` frame
/// (`lock_frame`'s own `InProgressFrame::suboptimal`) clears
/// `loop_state.configured_size` regardless of `present` -- it is a
/// property of the surface itself (`Surface::get_current_texture`'s
/// own doc: "usable now, but reconfigure soon"), not of what this one
/// call chose to do with the frame it got, so the next `lock_frame`
/// reconfigures either way.
///
/// Returns `false` if no render frame was acquired (for example, an occluded
/// surface). Pending queue writes still need a submission: uploads and scene
/// uniforms are produced even on skipped frames, and otherwise their staging
/// resources accumulate until a later successful render submission.
pub fn unlock_frame(created: &CreatedDevice, loop_state: &mut RenderLoop, present: bool) -> bool {
    let Some(mut frame) = loop_state.in_progress.take() else {
        created.queue.submit([]);
        return false;
    };
    loop_state.world_scale_state.finish_frame();
    // Owned locally (not borrowed from loop_state) specifically so
    // the loop below can freely take immutable borrows of loop_
    // state's other fields (frame_uniforms_segments, texture_cache,
    // line_pipeline, tile_pipeline, sampler) without fighting the
    // borrow checker over two different fields of the same struct --
    // already empty in loop_state.batches after this, equivalent to
    // the explicit clear() a lone-queue design would still need.
    let batches = std::mem::take(&mut loop_state.batches);
    dispatch_batches(created, loop_state, &mut frame, batches, false);
    // Blit only, like XOpenGL's `if (Blit)` around PostProcess_Prog
    // (XOpenGL.cpp:2802-2825): a Blit=0 frame never reaches the output.
    let timed = present && frame.output.is_some();
    if present && let Some(output) = frame.output.take() {
        loop_state.record_post_process(created, &mut frame, &output);
    }
    if timed && let (Some(timing), Some(sample)) = (loop_state.gpu_timing.as_ref(), frame.gpu_sample.as_ref())
    {
        timing.finish(&mut frame.encoder, sample);
    }
    let pacing = native_pacing_enabled();
    let submit_start = if pacing { native_pacing_now_ns() } else { 0 };
    created.queue.submit(std::iter::once(frame.encoder.finish()));
    loop_state.encoded_texture_reads.clear();
    if pacing {
        let end = native_pacing_now_ns();
        NATIVE_PACING_RECORDS.with(|records| {
            records.borrow_mut().push(NativePacingRecord::Submit { start: submit_start, end })
        });
    }
    if timed && let (Some(timing), Some(sample)) = (loop_state.gpu_timing.as_mut(), frame.gpu_sample.as_ref())
    {
        timing.submitted(sample);
    }
    match frame.presentable {
        FramePresentable::Surface(texture) if present => {
            // XOpenGL.cpp:2829-2831: capture runs after the frame is fully
            // rendered and immediately before the swap -- here, after the
            // submit above and before present.
            capture_presented_frame(created, loop_state, &texture.texture);
            let start = if pacing { native_pacing_now_ns() } else { 0 };
            created.queue.present(texture);
            if pacing {
                let end = native_pacing_now_ns();
                NATIVE_PACING_RECORDS
                    .with(|records| records.borrow_mut().push(NativePacingRecord::Present { start, end }));
            }
            loop_state.counts.presented += 1;
        }
        FramePresentable::Surface(_) => {
            // Emscripten EGL discards the acquired texture without consuming a
            // swapchain slot. Reconfiguring here would wait on browser GPU work.
            if !cfg!(target_os = "emscripten") || created.backend != wgpu::Backend::Gl {
                loop_state.configured_size = None;
            }
        }
        // Same Blit-only capture point, minus the present (`CaptureOnly`'s
        // own doc); not counted as presented.
        FramePresentable::CaptureOnly(texture) if present => {
            capture_presented_frame(created, loop_state, &texture);
        }
        _ => {}
    }
    if frame.suboptimal {
        loop_state.configured_size = None;
    }
    true
}

/// Real `HPCapturePresentedFrame` (XOpenGL.cpp:2707-2767) for a wgpu
/// surface texture: no-op unless `HP2_CAPTURE_FRAMES` is on. Reads the
/// finished frame back (`capture::read_texture_rgba8`, top row first --
/// wgpu needs no bottom-up flip, unlike `glReadPixels`) and appends it via
/// `capture::FrameCapture::write_frame`, recording the real adapter name
/// as `renderer` (XOpenGL's `GL_RENDERER` equivalent). A swapchain that
/// could not get `COPY_SRC` (`lock_frame`'s own capability check), or an
/// unsupported surface format, disables capture with one warning instead
/// of failing every frame -- same as XOpenGL's own write-failure path.
pub(crate) fn capture_presented_frame(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    texture: &wgpu::Texture,
) {
    let Some(frame_capture) = loop_state.capture.as_mut() else {
        return;
    };
    if !frame_capture.is_enabled() || !frame_capture.wants_presented_frame() {
        return;
    }
    if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        log::warn!("WgpuDrv: surface does not support COPY_SRC; disabling frame capture");
        loop_state.capture = None;
        return;
    }
    let Some(rgba) = capture::read_texture_rgba8(created, texture) else {
        log::warn!(
            "WgpuDrv: surface format {:?} unsupported for frame capture; disabling it",
            texture.format()
        );
        loop_state.capture = None;
        return;
    };
    if let Err(error) = frame_capture.write_frame(
        &rgba,
        texture.width(),
        texture.height(),
        loop_state.backing_scale,
        &created.adapter_name,
    ) {
        log::warn!("WgpuDrv: frame capture write failed ({error}); disabling capture");
    }
}
