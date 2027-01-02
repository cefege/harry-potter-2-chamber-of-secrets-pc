#[test]
#[ignore = "requires a real GPU adapter"]
fn quality_pipelines_compile_with_alpha_to_coverage_and_smooth_lightmaps() {
    let created =
        crate::create_device_sync(crate::BackendChoice::Auto, None::<crate::HeadlessSurfaceCreator>).unwrap();
    let device = &created.device;
    set_quality_flags(true, true);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let state = RenderState::for_poly_flags(0x0000_0002, false);
    assert!(alpha_to_coverage(4, state));
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _tile = TilePipeline::new_with_samples(device, format, state, 4);
    let _gouraud = GouraudPipeline::new_with_samples(device, format, state, 4);
    let _complex = ComplexPipeline::new_with_samples(device, format, state, 4);
    let _complex_single = ComplexPipeline::new_with_samples(device, format, state, 1);
    let error = pollster::block_on(scope.pop());
    set_quality_flags(false, false);
    assert!(error.is_none(), "quality pipelines failed validation: {error:?}");
}

use super::*;
use crate::{BackendChoice, HeadlessSurfaceCreator, backend_name, create_device_sync};

#[test]
fn unorm_modulation_cannot_be_reconstructed_from_black_and_white() {
    // PF_Modulated is Dst*Src + Src*Dst. An unorm render target
    // clamps after every draw, not just after the last draw. These two
    // legal sequences agree on black and white but not on intermediate
    // backgrounds. A two-sample affine compositor therefore cannot
    // preserve the result for arbitrary full-resolution PreRender UI.
    let amplify_then_dim = |background: f32| (background * 1.6).min(1.0) * 0.5;
    let dim = |background: f32| background * 0.5;
    assert_eq!(amplify_then_dim(0.0), dim(0.0));
    assert_eq!(amplify_then_dim(1.0), dim(1.0));
    assert!((amplify_then_dim(0.25) - dim(0.25)).abs() > 0.07);
}

/// Depth view sized like `color_target`, cleared to 1.0 in its own
/// submitted encoder. The pipeline pass under test only loads it.
fn cleared_depth_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    color_target: &wgpu::Texture,
) -> wgpu::TextureView {
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("draw.rs test depth target"),
        size: color_target.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draw.rs test depth clear"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    queue.submit([encoder.finish()]);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the depth clear");
    view
}

#[test]
fn render_state_for_poly_flags_follows_set_blend_precedence() {
    // Plain surface: no blend bits, so PF_Occlude is forced on.
    let plain = RenderState::for_poly_flags(0, false);
    assert_eq!(plain.blend, None);
    assert!(plain.color_write);
    assert!(plain.depth_write);
    assert_eq!(plain.depth_compare, wgpu::CompareFunction::LessEqual);

    // Translucent surfaces leave PF_Occlude off unless it is set.
    let translucent = RenderState::for_poly_flags(PF_TRANSLUCENT, false);
    let blend = translucent.blend.expect("translucent blends");
    assert_eq!(blend.color.src_factor, wgpu::BlendFactor::One);
    assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::OneMinusSrc);
    assert_eq!(blend.alpha.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
    assert!(!translucent.depth_write);

    // Tile draws (remove=true) clear PF_Occlude on a blended surface.
    let occluding = PF_TRANSLUCENT | PF_OCCLUDE;
    assert!(RenderState::for_poly_flags(occluding, false).depth_write);
    assert!(!RenderState::for_poly_flags(occluding, true).depth_write);

    // Highlighted + translucent: SrcAlpha / OneMinusSrcAlpha.
    let highlighted = RenderState::for_poly_flags(PF_HIGHLIGHTED | PF_TRANSLUCENT, false);
    let blend = highlighted.blend.expect("highlighted blends");
    assert_eq!(blend.color.src_factor, wgpu::BlendFactor::SrcAlpha);
    assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);

    // Modulated: Dst / Src, alpha as DstAlpha / SrcAlpha.
    let modulated = RenderState::for_poly_flags(PF_MODULATED, false);
    let blend = modulated.blend.expect("modulated blends");
    assert_eq!(blend.color.src_factor, wgpu::BlendFactor::Dst);
    assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::Src);
    assert_eq!(blend.alpha.src_factor, wgpu::BlendFactor::DstAlpha);
    assert_eq!(blend.alpha.dst_factor, wgpu::BlendFactor::SrcAlpha);

    // Invisible: no color writes, Zero/One blend.
    let invisible = RenderState::for_poly_flags(PF_INVISIBLE, false);
    assert!(!invisible.color_write);
    let blend = invisible.blend.expect("invisible blends");
    assert_eq!(blend.color.src_factor, wgpu::BlendFactor::Zero);
    assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::One);

    // LumosAffected wins over the other blend bits.
    let lumos = RenderState::for_poly_flags(PF_LUMOS_AFFECTED, false);
    let blend = lumos.blend.expect("lumos blends");
    assert_eq!(blend.color.src_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
    assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::SrcAlpha);
}

#[test]
fn render_state_for_line_flags_depth_cues_only_when_asked() {
    let plain = RenderState::for_line_flags(0);
    assert_eq!(plain.depth_compare, wgpu::CompareFunction::Always);
    assert!(!plain.depth_write);
    assert!(plain.color_write);
    let blend = plain.blend.expect("lines blend as PF_Highlighted");
    assert_eq!(blend.color.src_factor, wgpu::BlendFactor::One);
    assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);

    let depth_cued = RenderState::for_line_flags(LINE_DEPTH_CUED);
    assert_eq!(depth_cued.depth_compare, wgpu::CompareFunction::LessEqual);
    assert!(depth_cued.depth_write);
}

#[test]
fn render_state_maps_to_wgpu_target_and_depth_state() {
    let state = RenderState {
        blend: None,
        color_write: false,
        depth_write: true,
        depth_compare: wgpu::CompareFunction::Less,
    };
    let target = state.color_target(wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(target.format, wgpu::TextureFormat::Rgba8Unorm);
    assert!(target.write_mask.is_empty());
    let opaque = RenderState::OPAQUE.color_target(wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(opaque.write_mask, wgpu::ColorWrites::ALL);

    let depth = state.depth_stencil();
    assert_eq!(depth.format, DEPTH_FORMAT);
    assert_eq!(depth.depth_write_enabled, Some(true));
    assert_eq!(depth.depth_compare, Some(wgpu::CompareFunction::Less));
}

// Needs a real GPU adapter. CI runners have none. Run with
// `cargo test -p hp2-wgpu -- --ignored`. Not confounded by this
// session's real screen-lock finding (see this module's own
// header doc): offscreen render-to-texture-plus-readback needs
// no live window surface.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn simple_line_pipeline_renders_a_real_line_into_an_offscreen_texture() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    // FrameUniforms with modelviewproj_mat = IDENTITY, so the
    // vertex buffer's own NDC-space coords pass straight through
    // to clip space unmodified -- isolates this test from the
    // real matrix math compute_frame_uniforms already has its own
    // dedicated, separately-verified tests for. 8 mat4x4<f32> (64
    // bytes each) + 4 f32 = 528 bytes, matching common.wgsl's
    // real FrameUniforms layout. modelviewproj_mat is the 5th
    // matrix (byte offset 4*64=256): identity is already an
    // all-zero buffer with 1.0 on the diagonal at offsets
    // 256+0, 256+20, 256+40, 256+60.
    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("line render test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = SimpleLinePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);

    // One line, NDC (-1, 0) to (0, 0): covers only the left half
    // of the render target's width. DrawColor is bright green,
    // distinct from the clear color (blue) -- a genuinely
    // partial-width line is the real negative control here: a
    // shader/pipeline bug that filled the whole target regardless
    // of actual vertex geometry (e.g. a hardcoded fragment-shader
    // output, or a vertex shader that collapsed every vertex to
    // the same clip position) would make the right half green
    // too, not blue.
    let vertices = [
        LineVertex { coords: [-1.0, 0.0, 0.0], draw_id: 0 },
        LineVertex { coords: [0.0, 0.0, 0.0], draw_id: 0 },
    ];
    let draw_params = [DrawParams { draw_color: [0.0, 1.0, 0.0, 1.0] }];

    // 64x1 Rgba8Unorm: real row bytes (64*4=256) are already a
    // multiple of 256, wgpu's own copy_texture_to_buffer
    // requirement (unlike write_texture), so no row padding is
    // needed in the readback below.
    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("line render test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    pipeline.render(
        device,
        queue,
        LineDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
        },
    );

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("line render test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("line render test readback encoder"),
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
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    // Pixel 8 (well inside the drawn line's left-half span) must
    // be the real draw_color, green.
    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[0u8, 255, 0, 255],
        "expected a pixel inside the drawn line's span to read back green (the real \
             DrawParameters.draw_color), got {left_pixel:?}"
    );
    // Pixel 56 (well inside the right half, outside the line's
    // span) must still be the real clear color, blue -- proves
    // the line's actual vertex-buffer geometry was respected, not
    // a degenerate "whole target is green" result.
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected a pixel outside the drawn line's span to still read back the real clear \
             color, blue -- got {right_pixel:?} (a non-blue value here would mean the line's \
             own vertex geometry was not actually respected)"
    );
    println!(
        "SimpleLinePipeline::render confirmed empirically: a real Draw2DLine-shaped vertex \
             buffer, uploaded through real buffers and bind groups, produced the right pixels \
             at the right positions in a real offscreen texture on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// The real test the review that caught the clear-vs-draw-ordering
// bug asked for: lock_frame records its clear pass into
// InProgressFrame's own CommandEncoder without submitting it;
// only unlock_frame submits, later. A literal lock_frame ->
// record -> unlock_frame test needs a real OS window (wgpu
// surfaces are always backed by one, there is no "offscreen
// surface" concept) -- not available to a Rust #[test] on macOS
// (this session's own established constraint: SDL_Init(VIDEO)
// needs the real process main thread, which cargo test's harness
// never runs on). This test instead manually reproduces the exact
// mechanism lock_frame/unlock_frame rely on -- one CommandEncoder,
// a clear pass recorded into it without submitting, then a second
// pass recorded into that *same* still-open encoder (via
// SimpleLinePipeline::record, Load mode, not ::render's own
// separate-encoder-and-submit path), submitted exactly once at
// the end -- against a real offscreen texture instead of a real
// surface. This is the actual bug class being guarded against,
// proven end to end even though it does not literally call
// lock_frame/unlock_frame themselves.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn record_composites_correctly_into_a_shared_unsubmitted_encoder() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shared encoder test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = SimpleLinePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);
    let vertices = [
        LineVertex { coords: [-1.0, 0.0, 0.0], draw_id: 0 },
        LineVertex { coords: [0.0, 0.0, 0.0], draw_id: 0 },
    ];
    let draw_params = [DrawParams { draw_color: [0.0, 1.0, 0.0, 1.0] }];

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shared encoder test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    // Step 1, matching lock_frame exactly: record a clear pass
    // into a fresh encoder, do NOT submit it yet.
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("shared encoder test encoder"),
    });
    {
        let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shared encoder test clear pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &render_target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    // Step 2, matching a real Draw2DLine call between Lock and
    // Unlock: record the line into the SAME still-unsubmitted
    // encoder, Load mode (not Clear -- must not erase step 1).
    // Negative control actually run (caught on review): swapped
    // this `record` call for `pipeline.render(...)` (its own
    // encoder, submits immediately) with the clear recorded and
    // submitted *afterwards* -- the real historical bug shape,
    // not just a missing-draw check. Result: the real printed
    // failure was `left: [0, 0, 255, 255]` (blue) where `[0, 255,
    // 0, 255]` (green) was expected -- the late clear wiped the
    // already-submitted draw out entirely, exactly reproducing
    // what a same-frame Draw2DLine with its own separate submit
    // would have done to every real frame. Reverted to the real
    // `record`-based version below before committing either state.
    pipeline.record(
        device,
        queue,
        &mut encoder,
        LineDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Load,
        },
    );
    // Step 3, matching unlock_frame exactly: submit the whole
    // accumulated encoder exactly once, now that both passes are
    // recorded.
    queue.submit(std::iter::once(encoder.finish()));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed after the real shared-encoder submit");

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shared encoder test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut readback_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("shared encoder test readback encoder"),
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
    queue.submit(std::iter::once(readback_encoder.finish()));
    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    // Left half (inside the drawn line's span): must be green --
    // proves the Load-mode draw, recorded into the clear pass's
    // own still-unsubmitted encoder, actually reached the GPU at
    // all once the single combined submit ran.
    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[0u8, 255, 0, 255],
        "expected the line drawn via record() into the shared encoder to actually render, \
             got {left_pixel:?}"
    );
    // Right half (outside the line's span): must still be blue,
    // the real clear color -- proves the clear pass, recorded
    // first into the same encoder but submitted together with the
    // draw, was not wiped out or reordered incorrectly relative
    // to the draw. This is the exact real bug an earlier version
    // of this crate's own design (a separate queue.submit inside
    // what is now record()) would have risked: if the draw had
    // run in its own earlier submit, the clear's own later submit
    // (matching unlock_frame's real timing) would have wiped it,
    // and this assertion would catch that by seeing blue only
    // where the draw itself did not touch, never by this pixel
    // going the wrong color -- the structural fix (record() now
    // only takes a shared `&mut CommandEncoder`, with no way to
    // create or submit its own) already prevents that class of
    // regression by construction, and this test proves the
    // resulting single-submit composite is actually correct.
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected the clear pass recorded into the shared encoder to survive the combined \
             submit outside the drawn line's span, got {right_pixel:?}"
    );
    println!(
        "record() confirmed empirically to composite correctly with lock_frame's own real \
             clear-recorded-not-submitted pattern: a clear pass and a Load-mode line draw, both \
             recorded into one shared CommandEncoder and submitted together exactly once, \
             produced the right pixels in both the clear-only and drawn regions on adapter \
             {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
fn compute_tile_draw_flags_matches_the_real_source_translation() {
    const PF_MASKED: u32 = 0x0000_0002;
    const PF_TRANSLUCENT: u32 = 0x0000_0004;
    const PF_MODULATED: u32 = 0x0000_0040;
    const PF_HIGHLIGHTED: u32 = 0x1000_0000;
    const PF_RENDER_FOG: u32 = 0x4000_0000;
    const DF_MASKED: u32 = 0x0100;
    const DF_MODULATED: u32 = 0x0400;
    const DF_TRANSLUCENT: u32 = 0x0800;
    const DF_RENDER_FOG: u32 = 0x2000;
    const DF_ALPHA_BLENDED: u32 = 0x4000;

    assert_eq!(compute_tile_draw_flags(0), 0, "no flags in, no flags out");
    assert_eq!(compute_tile_draw_flags(PF_MASKED), DF_MASKED);
    assert_eq!(compute_tile_draw_flags(PF_MODULATED), DF_MODULATED);
    assert_eq!(compute_tile_draw_flags(PF_TRANSLUCENT), DF_TRANSLUCENT);
    // PF_Highlighted maps to DF_AlphaBlended, not a same-named bit
    // -- a real, confirmed (not assumed-symmetric) mapping.
    assert_eq!(compute_tile_draw_flags(PF_HIGHLIGHTED), DF_ALPHA_BLENDED);
    // PF_RenderFog alone (without PF_Translucent) must produce
    // DF_RenderFog -- the condition that clears it,
    // `(PolyFlags & (PF_RenderFog|PF_Translucent)) != PF_RenderFog`,
    // is false in exactly this one case (verified by hand truth
    // table on compute_tile_draw_flags's own doc, not re-derived
    // here -- an earlier version of this test got this backwards
    // by misreading the condition's own English-sounding shape).
    assert_eq!(
        compute_tile_draw_flags(PF_RENDER_FOG),
        DF_RENDER_FOG,
        "PF_RenderFog alone must survive translation into DF_RenderFog, matching the real \
             source"
    );
    // PF_RenderFog together with PF_Translucent clears PF_RenderFog
    // again (the least obvious case) -- so DF_RenderFog must NOT
    // be set here, only DF_Translucent.
    assert_eq!(
        compute_tile_draw_flags(PF_RENDER_FOG | PF_TRANSLUCENT),
        DF_TRANSLUCENT,
        "PF_RenderFog + PF_Translucent together must clear PF_RenderFog before \
             translation, leaving only DF_Translucent set, matching the real source"
    );
}

#[test]
fn compute_tile_draw_color_uses_texture_alpha_when_positive() {
    let out = compute_tile_draw_color([0.5, 0.5, 0.5, 0.5], 0, Some(0.3));
    assert_eq!(
        out,
        [0.5, 0.5, 0.5, 0.3],
        "RGB must pass through unchanged, alpha must come from texture_alpha"
    );
}

#[test]
fn compute_tile_draw_color_defaults_alpha_to_one_when_absent_or_non_positive() {
    // real condition is `Info.Texture->Alpha > 0.f`, strictly
    // greater than, not `>=` -- 0.0 itself does not count,
    // hand-verified against DrawTile.cpp:40-43's own text before
    // relying on it, not assumed from the flag's mere presence.
    assert_eq!(
        compute_tile_draw_color([0.1, 0.2, 0.3, 0.4], 0, None),
        [0.1, 0.2, 0.3, 1.0],
        "no real Texture object (None) must default alpha to 1.0"
    );
    assert_eq!(
        compute_tile_draw_color([0.1, 0.2, 0.3, 0.4], 0, Some(0.0)),
        [0.1, 0.2, 0.3, 1.0],
        "texture_alpha of exactly 0.0 is not > 0.0, must still default to 1.0"
    );
}

#[test]
fn compute_tile_draw_color_pf_modulated_forces_white_but_texture_alpha_still_overrides() {
    const PF_MODULATED: u32 = 0x0000_0040;
    // The subtle real case (DrawTile.cpp:33-43 read in full, not
    // just the PF_Modulated branch alone): PF_Modulated forces
    // RGBA to (1,1,1,1) first, but the texture-alpha check right
    // after is unconditional, not an `else` -- it overrides alpha
    // again. An earlier, wrong reading of this function (before
    // the real source was re-read in full) would treat PF_
    // Modulated's own W=1.0 as final, producing [1,1,1,1.0] here
    // instead of the real [1,1,1,0.7].
    let out = compute_tile_draw_color([0.1, 0.2, 0.3, 0.4], PF_MODULATED, Some(0.7));
    assert_eq!(
        out,
        [1.0, 1.0, 1.0, 0.7],
        "PF_Modulated forces RGB (and alpha, provisionally) to 1.0, but the texture's own \
             positive Alpha must still override alpha again afterward, got {out:?}"
    );
}

#[test]
fn compute_complex_diffuse_info_uses_real_values_when_texture_present_and_positive() {
    let out = compute_complex_diffuse_info(Some((0.5, 0.3, 0.7)), 255);
    let close = |a: [f32; 4], b: [f32; 4]| (0..4).all(|i| (a[i] - b[i]).abs() < 1e-4);
    assert!(
        close(out, [0.5, 0.3, 0.7, 1.0]),
        "expected [diffuse, specular, alpha, c_alpha/255] unchanged when all real values \
             are positive, got {out:?}"
    );
}

#[test]
fn compute_complex_diffuse_info_defaults_diffuse_and_alpha_to_one_when_non_positive() {
    // Specular has no real >0.f check at all (unlike diffuse/
    // alpha) -- 0.3 must pass through unchanged even though
    // diffuse/alpha (0.0/-1.0, both non-positive) get defaulted.
    let out = compute_complex_diffuse_info(Some((0.0, 0.3, -1.0)), 128);
    let close = |a: [f32; 4], b: [f32; 4]| (0..4).all(|i| (a[i] - b[i]).abs() < 1e-4);
    assert!(
        close(out, [1.0, 0.3, 1.0, 128.0 / 255.0]),
        "expected diffuse/alpha each defaulted to 1.0 independently (non-positive value \
             check, same real formula as resolve_texture_alpha), specular passed through \
             unchanged (no real >0.f check on it at all), got {out:?}"
    );
}

#[test]
fn compute_complex_diffuse_info_null_texture_fallback_is_asymmetric() {
    // The real null-texture fallback (DrawComplex.cpp:170) is
    // (1.0, 0.0, 0.0, cAlpha/255.0) -- diffuse defaults to 1.0 but
    // alpha(.z) defaults to 0.0, not a uniform 1.0 the way
    // compute_tile_draw_color's own Option<f32> shape might
    // suggest by surface analogy alone. This is the real case
    // most likely to be gotten wrong by assuming symmetry with
    // Gouraud's own different null-fallback shape instead of
    // reading DrawComplex.cpp's own real line directly.
    let out = compute_complex_diffuse_info(None, 64);
    let close = |a: [f32; 4], b: [f32; 4]| (0..4).all(|i| (a[i] - b[i]).abs() < 1e-4);
    assert!(
        close(out, [1.0, 0.0, 0.0, 64.0 / 255.0]),
        "expected the real asymmetric null fallback (1.0, 0.0, 0.0, c_alpha/255.0), got \
             {out:?} -- a uniform (1,1,1,_) or (0,0,0,_) fallback here would be wrong"
    );
}

#[test]
fn tile_quad_corners_matches_the_real_submit_tile_batch_formula() {
    // rfx2=rfy2=0.02, fx2=fy2=50.0: same real values reference_
    // perspective_scene() + draw_2d_line_screen_to_coords's own
    // test above derives (fx=fy=100, effective_fov_angle=90).
    // x=10,y=20,xl=30,yl=40 (tile rect left=10,top=20,right=40,
    // bottom=60); u=0.1,v=0.2,ul=0.3,vl=0.4; z=1.0; u_mult=2.0,
    // v_mult=0.5 (deliberately distinct from each other, so a
    // mixed-up U/V multiplier bug would be caught). Hand-computed
    // independently (scratch Python, not read off the
    // implementation) before relying on it:
    //   top_left:     coords=(-0.8,-0.6,1), tex=(0.2,0.1)
    //   top_right:    coords=(-0.2,-0.6,1), tex=(0.8,0.1)
    //   bottom_right: coords=(-0.2, 0.2,1), tex=(0.8,0.3)
    //   bottom_left:  coords=(-0.8, 0.2,1), tex=(0.2,0.3)
    let out = tile_quad_corners(TileQuadRequest {
        rfx2: 0.02,
        rfy2: 0.02,
        fx2: 50.0,
        fy2: 50.0,
        x: 10.0,
        y: 20.0,
        xl: 30.0,
        yl: 40.0,
        u: 0.1,
        v: 0.2,
        ul: 0.3,
        vl: 0.4,
        z: 1.0,
        u_mult: 2.0,
        v_mult: 0.5,
    });
    let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
    let close2 = |a: [f32; 2], b: [f32; 2]| (0..2).all(|i| (a[i] - b[i]).abs() < 1e-5);
    assert!(
        close(out.top_left.0, [-0.8, -0.6, 1.0]) && close2(out.top_left.1, [0.2, 0.1]),
        "top_left mismatch: {out:?}"
    );
    assert!(
        close(out.top_right.0, [-0.2, -0.6, 1.0]) && close2(out.top_right.1, [0.8, 0.1]),
        "top_right mismatch: {out:?}"
    );
    assert!(
        close(out.bottom_right.0, [-0.2, 0.2, 1.0]) && close2(out.bottom_right.1, [0.8, 0.3]),
        "bottom_right mismatch: {out:?}"
    );
    assert!(
        close(out.bottom_left.0, [-0.8, 0.2, 1.0]) && close2(out.bottom_left.1, [0.2, 0.3]),
        "bottom_left mismatch: {out:?}"
    );
}

#[test]
fn point_quad_corners_matches_the_real_draw_2d_point_formula() {
    // Same real rfx2=rfy2=0.02/fx2=fy2=50.0 derivation as tile_
    // quad_corners's own test above. x1=10,y1=20,x2=15,y2=25
    // (a small, non-degenerate point rect, so all four corners
    // are distinguishable), z=1.0. Hand-computed independently
    // (scratch Python) before relying on it:
    //   top_left:     (-0.81, -0.61, 1.0)   [coord(x1-0.5,y1-0.5)]
    //   top_right:    (-0.69, -0.61, 1.0)   [coord(x2+0.5,y1-0.5)]
    //   bottom_right: (-0.69, -0.49, 1.0)   [coord(x2+0.5,y2+0.5)]
    //   bottom_left:  (-0.81, -0.49, 1.0)   [coord(x1-0.5,y2+0.5)]
    // The real +-0.5 inset/expansion (DrawSimple.cpp:187-198) is
    // the one thing distinguishing this from tile_quad_corners's
    // own formula -- without it, top_left would be (-0.8,-0.6,1)
    // instead (coord(x1,y1), no offset), a real, hand-verified
    // different value this test's own negative control confirms
    // it actually discriminates (see commit message).
    let out = point_quad_corners(PointQuadRequest {
        rfx2: 0.02,
        rfy2: 0.02,
        fx2: 50.0,
        fy2: 50.0,
        x1: 10.0,
        y1: 20.0,
        x2: 15.0,
        y2: 25.0,
        z: 1.0,
    });
    let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
    assert!(close(out.top_left, [-0.81, -0.61, 1.0]), "top_left mismatch: {out:?}");
    assert!(close(out.top_right, [-0.69, -0.61, 1.0]), "top_right mismatch: {out:?}");
    assert!(close(out.bottom_right, [-0.69, -0.49, 1.0]), "bottom_right mismatch: {out:?}");
    assert!(close(out.bottom_left, [-0.81, -0.49, 1.0]), "bottom_left mismatch: {out:?}");
}

// Needs a real GPU adapter. CI runners have none. Run with
// `cargo test -p hp2-wgpu -- --ignored`. Not confounded by this
// session's real screen-lock finding (see this module's own
// header doc): offscreen render-to-texture-plus-readback needs
// no live window surface.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn tile_pipeline_renders_a_real_textured_quad_into_an_offscreen_texture() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    // Identity modelviewproj_mat, same real technique and byte
    // layout as simple_line_pipeline_renders_a_real_line_into_an_
    // offscreen_texture above.
    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("tile render test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = TilePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);

    // A real 1x1 solid-red texture via TextureCache::upload_rgba8
    // (the real crate this pipeline is meant to be fed by, not a
    // bespoke texture built only for this test) -- a solid color
    // makes the result independent of UV/V-flip orientation,
    // which is not what this test exists to check (the real
    // vertex geometry/NDC placement is).
    let mut texture_cache = crate::texture::TextureCache::new();
    let cached = texture_cache.upload_rgba8(
        &created,
        1,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

    // One quad (2 triangles, 6 vertices, matching SubmitTileBatch's
    // own real ES-path layout), covering only NDC x in [-1.0, 0.0]
    // (the left half of the 64px-wide target) -- a genuinely
    // partial-width quad is the real negative control here, same
    // reasoning as the line test above: a bug that filled the
    // whole target regardless of actual vertex geometry would
    // make the right half red too, not the clear color.
    let vertices = [
        TileVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0, tex_coords: [0.0, 1.0] },
        TileVertex { coords: [0.0, -1.0, 0.0], draw_id: 0, tex_coords: [1.0, 1.0] },
        TileVertex { coords: [0.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0] },
        TileVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0, tex_coords: [0.0, 1.0] },
        TileVertex { coords: [0.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0] },
        TileVertex { coords: [-1.0, 1.0, 0.0], draw_id: 0, tex_coords: [0.0, 0.0] },
    ];
    // White draw_color (multiplies with the sampled red texel
    // unchanged) and draw_flags=0 (no masking/alpha-blend discard
    // -- compute_tile_draw_flags's own tests cover that
    // translation separately, in isolation).
    let draw_params = [TileDrawParams { draw_color: [1.0, 1.0, 1.0, 1.0], draw_flags: 0, _padding: [0; 3] }];

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tile render test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    pipeline.render(
        device,
        queue,
        TileDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            texture_view: &cached.view,
            sampler: &sampler,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
        },
    );

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("tile render test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tile render test readback encoder"),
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
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected a pixel inside the drawn quad's span to read back red (the real sampled \
             texel times the real white draw_color), got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected a pixel outside the drawn quad's span to still read back the real clear \
             color, blue -- got {right_pixel:?} (a non-blue value here would mean the quad's own \
             vertex geometry was not actually respected)"
    );
    println!(
        "TilePipeline::render confirmed empirically: a real DrawTile-shaped textured quad, \
             uploaded through a real TextureCache entry and real buffers/bind groups, produced \
             the right pixels at the right positions in a real offscreen texture on adapter \
             {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn tile_pipeline_renders_a_real_dxt1_compressed_texture_into_an_offscreen_texture() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("tile dxt1 render test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = TilePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);

    // A real, hand-built single-block BC1/DXT1 4x4 texture, solid
    // opaque red -- color0 == color1 == pure red in RGB565
    // (0xF800: R=11111,G=000000,B=00000 from the MSB), little-
    // endian u16 each, then 4 bytes of 2-bit-per-texel index data
    // all zero (every one of the 16 texels selects color0). BC1's
    // own real decode rule when color0 <= color1 (true here, they
    // are equal) produces color2 = lerp(color0,color1,0.5) = the
    // same red (not a 4-color ramp) and reserves index 3 for
    // transparent black -- irrelevant here since every index is 0,
    // selecting color0/red directly, not derived from the ramp at
    // all. A real BC1 hardware/driver decoder is what proves this
    // byte layout right, not an assumption re-derived from the
    // format's own written spec alone.
    let dxt1_block: [u8; 8] = [0x00, 0xF8, 0x00, 0xF8, 0x00, 0x00, 0x00, 0x00];
    let mut texture_cache = crate::texture::TextureCache::new();
    let Some(cached) = texture_cache.upload_compressed(
        &created,
        1,
        4,
        4,
        &[crate::texture::CompressedMipLevel { width: 4, height: 4, data: &dxt1_block }],
        crate::texture::TextureOptions::default(),
    ) else {
        println!(
            "SKIPPED: adapter {:?} backend {} does not actually grant \
                 Features::TEXTURE_COMPRESSION_BC -- the real engine's own SupportsS3TC-gated \
                 graceful degradation (compute_tile_draw_flags's doc / create_compressed_gpu_\
                 texture's own doc both already cover why this is a real, not a bug), nothing \
                 to assert here on this adapter",
            created.adapter_name,
            backend_name(created.backend)
        );
        return;
    };
    let cached_view = cached.view.clone();
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

    let vertices = [
        TileVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0, tex_coords: [0.0, 1.0] },
        TileVertex { coords: [0.0, -1.0, 0.0], draw_id: 0, tex_coords: [1.0, 1.0] },
        TileVertex { coords: [0.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0] },
        TileVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0, tex_coords: [0.0, 1.0] },
        TileVertex { coords: [0.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0] },
        TileVertex { coords: [-1.0, 1.0, 0.0], draw_id: 0, tex_coords: [0.0, 0.0] },
    ];
    let draw_params = [TileDrawParams { draw_color: [1.0, 1.0, 1.0, 1.0], draw_flags: 0, _padding: [0; 3] }];

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tile dxt1 render test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    pipeline.render(
        device,
        queue,
        TileDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            texture_view: &cached_view,
            sampler: &sampler,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
        },
    );

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("tile dxt1 render test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tile dxt1 render test readback encoder"),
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
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected a real GPU BC1 hardware decoder to decode this hand-built block as solid \
             opaque red, got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected a pixel outside the drawn quad's span to still read back the real clear \
             color, blue -- got {right_pixel:?}"
    );
    println!(
        "TextureCache::upload_compressed + TilePipeline::render confirmed empirically: a \
             real hand-built DXT1/BC1 block, uploaded through create_compressed_gpu_texture and \
             sampled through a real GPU hardware decoder, produced the right decoded color at \
             the right position in a real offscreen texture on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn gouraud_pipeline_renders_a_real_textured_triangle_mesh_into_an_offscreen_texture() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    // Identity modelviewproj_mat (bytes [256..320)), same real
    // technique as the other pipeline tests above. light_color_
    // intensity at byte 520 (FrameUniforms' own real field order,
    // re-read directly from its own struct definition rather than
    // assumed from a truncated earlier view of it, which would
    // have given the wrong offset -- light_space_mat/frame_coords/
    // frame_uncoords are three more real Mat4 fields between
    // modelviewproj_mat and the trailing scalars, not adjacent to
    // them) set to 1.0 (neutral): gouraud.wgsl's own vs_main
    // computes `out.light_color = in.light_color *
    // light_color_intensity`, so a non-1.0 value here would scale
    // this test's own light_color input unexpectedly.
    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    frame_bytes[520..524].copy_from_slice(&1.0f32.to_le_bytes());
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gouraud render test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = GouraudPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);

    // Same real solid-red 1x1 texture technique as the tile
    // pipeline test above.
    let mut texture_cache = crate::texture::TextureCache::new();
    let cached = texture_cache.upload_rgba8(
        &created,
        1,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

    // Same real six-vertex, two-triangle quad shape as the tile
    // pipeline test above (left half of the 64px-wide target) --
    // light_color=[1,1,1,1] (neutral: the real non-modulated,
    // non-fog fragment branch computes `color * vec4(light_color.
    // rgb, 1.0)`, so white keeps the sampled red texel unchanged),
    // fog_color=[0,0,0,0] (draw_flags=0 means DF_RenderFog is
    // unset, so this is never read in that branch -- zeroed for
    // cleanliness only, not because its value matters here).
    let light_color = [1.0, 1.0, 1.0, 1.0];
    let fog_color = [0.0, 0.0, 0.0, 0.0];
    let vertices = [
        GouraudVertex {
            coords: [-1.0, -1.0, 0.0],
            draw_id: 0,
            tex_coords: [0.0, 1.0],
            light_color,
            fog_color,
        },
        GouraudVertex {
            coords: [0.0, -1.0, 0.0],
            draw_id: 0,
            tex_coords: [1.0, 1.0],
            light_color,
            fog_color,
        },
        GouraudVertex { coords: [0.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0], light_color, fog_color },
        GouraudVertex {
            coords: [-1.0, -1.0, 0.0],
            draw_id: 0,
            tex_coords: [0.0, 1.0],
            light_color,
            fog_color,
        },
        GouraudVertex { coords: [0.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0], light_color, fog_color },
        GouraudVertex {
            coords: [-1.0, 1.0, 0.0],
            draw_id: 0,
            tex_coords: [0.0, 0.0],
            light_color,
            fog_color,
        },
    ];
    // diffuse_info=[u_mult=1,v_mult=1,diffuse=1,texture_alpha=1]
    // (all neutral -- this test is not exercising texture_uv_mult
    // or the real diffuse/alpha scaling, which have their own
    // separate, dedicated unit tests), draw_flags=0 (no masking/
    // alpha-blend/fog/modulated -- compute_tile_draw_flags's own
    // tests cover that translation separately).
    let draw_params = [GouraudDrawParams {
        diffuse_info: [1.0, 1.0, 1.0, 1.0],
        draw_color: [0.0, 0.0, 0.0, 1.0],
        draw_flags: 0,
        _padding: [0; 3],
    }];

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gouraud render test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    pipeline.render(
        device,
        queue,
        GouraudDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            texture_view: &cached.view,
            sampler: &sampler,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
        },
    );

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gouraud render test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gouraud render test readback encoder"),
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
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected a pixel inside the drawn mesh's span to read back red (the real sampled \
             texel times the real neutral light_color/diffuse), got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected a pixel outside the drawn mesh's span to still read back the real clear \
             color, blue -- got {right_pixel:?}"
    );
    println!(
        "GouraudPipeline::render confirmed empirically: a real DrawTriangles-shaped \
             textured mesh, uploaded through a real TextureCache entry and real buffers/bind \
             groups, produced the right pixels at the right positions in a real offscreen \
             texture on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn complex_pipeline_renders_a_real_textured_surface_into_an_offscreen_texture() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    // Same real identity-modelviewproj_mat/light_color_intensity=1.0
    // technique as the gouraud pipeline test above.
    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    frame_bytes[520..524].copy_from_slice(&1.0f32.to_le_bytes());
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("complex render test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = ComplexPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);

    // Same real solid-red 1x1 texture technique as the tile/
    // gouraud pipeline tests -- bound for all three real layers
    // (diffuse/light map/fog map): draw_flags=0 below means
    // neither DF_LightMap nor DF_FogMap is set, so complex.wgsl's
    // own real select() calls discard whatever is sampled from
    // the light-map/fog-map slots entirely (that shader's own
    // module doc: "any valid texture works, its color is never
    // read") -- reusing the diffuse texture there is simplest,
    // not a claim this is what a real two-layer surface would do.
    let mut texture_cache = crate::texture::TextureCache::new();
    let cached = texture_cache.upload_rgba8(
        &created,
        1,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

    // x_axis=(1,0,0,0), y_axis=(0,1,0,0): the real per-vertex UV
    // mapping (`map_dot = (dot(x_axis.xyz,coords)-x_axis.w, dot(
    // y_axis.xyz,coords)-y_axis.w)`) collapses to `(coords.x,
    // coords.y)` directly -- a deliberately trivial real mapping,
    // not a claim this is what any actual real BSP surface uses.
    // With a 1x1 texture the exact UV value sampled never matters
    // (there is only one texel regardless of address mode or
    // exact coordinate, including negative ones) -- this test
    // exists to prove the pipeline/bind-group/compositing
    // machinery works, not to exercise a specific real UV-mapping
    // scenario (texture_uv_mult/texture_uv_pan's own tests already
    // cover the real formula in isolation).
    let diffuse_uv = [1.0, 1.0, 0.0, 0.0];
    let x_axis = [1.0, 0.0, 0.0, 0.0];
    let y_axis = [0.0, 1.0, 0.0, 0.0];
    // Same real six-vertex, two-triangle quad shape as the tile/
    // gouraud pipeline tests (left half of the 64px-wide target).
    let vertices = [
        ComplexVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0 },
        ComplexVertex { coords: [0.0, -1.0, 0.0], draw_id: 0 },
        ComplexVertex { coords: [0.0, 1.0, 0.0], draw_id: 0 },
        ComplexVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0 },
        ComplexVertex { coords: [0.0, 1.0, 0.0], draw_id: 0 },
        ComplexVertex { coords: [-1.0, 1.0, 0.0], draw_id: 0 },
    ];
    // diffuse_info=[1,0,1,1] (compute_complex_diffuse_info(Some((
    // 1.0,0.0,1.0)), 255), hand-computed: diffuse/alpha both
    // already positive so pass through, c_alpha=255 -> w=1.0),
    // draw_flags=0 (no masking/alpha-blend/modulated/lightmap/
    // fogmap -- compute_tile_draw_flags's own tests cover the
    // real PolyFlags->DrawFlags translation separately).
    let draw_params = [ComplexDrawParams {
        diffuse_uv,
        light_map_uv: [0.0; 4],
        fog_map_uv: [0.0; 4],
        diffuse_info: [1.0, 0.0, 1.0, 1.0],
        x_axis,
        y_axis,
        draw_flags: 0,
        _padding: [0; 3],
    }];

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("complex render test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    pipeline.render(
        device,
        queue,
        ComplexDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            diffuse_texture_view: &cached.view,
            diffuse_sampler: &sampler,
            light_map_texture_view: &cached.view,
            light_map_sampler: &sampler,
            fog_map_texture_view: &cached.view,
            fog_map_sampler: &sampler,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
        },
    );

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("complex render test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("complex render test readback encoder"),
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
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    let left_pixel = &mapped[8 * 4..8 * 4 + 4];
    assert_eq!(
        left_pixel,
        &[255u8, 0, 0, 255],
        "expected a pixel inside the drawn surface's span to read back red (the real \
             sampled diffuse texel times the real neutral diffuse_info, with no lightmap/fogmap \
             flags set), got {left_pixel:?}"
    );
    let right_pixel = &mapped[56 * 4..56 * 4 + 4];
    assert_eq!(
        right_pixel,
        &[0u8, 0, 255, 255],
        "expected a pixel outside the drawn surface's span to still read back the real \
             clear color, blue -- got {right_pixel:?}"
    );
    println!(
        "ComplexPipeline::render confirmed empirically: a real DrawComplexSurface-shaped \
             textured surface, uploaded through a real TextureCache entry and real buffers/bind \
             groups (three texture/sampler pairs in one bind group), produced the right pixels \
             at the right positions in a real offscreen texture on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

// The real test the blend-state review finding asked for: proves
// blend: None (not the earlier, wrong ALPHA_BLENDING default)
// actually matters for the common case. draw_color.W = 0.0 here
// -- a real, reachable value (DrawTile.cpp's own real Color.W
// comes from Info.Texture->Alpha when that is > 0.f, with no
// guarantee it is ever 1.0, this struct's own doc has the full
// real-source citation) -- must still render fully opaque red,
// not blend away to the clear color the way a fixed alpha-blend
// pipeline would (texel.a * 0.0 blended over blue stays blue,
// never red).
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn tile_pipeline_stays_opaque_with_a_zero_alpha_draw_color() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zero-alpha tile test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);

    let pipeline = TilePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);
    let mut texture_cache = crate::texture::TextureCache::new();
    let cached = texture_cache.upload_rgba8(
        &created,
        1,
        1,
        1,
        &[255, 0, 0, 255],
        crate::texture::TextureOptions::default(),
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

    // Full-width quad this time (simpler: only the blend result
    // matters here, not vertex geometry, which the other tile
    // test already covers).
    let vertices = [
        TileVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0, tex_coords: [0.0, 1.0] },
        TileVertex { coords: [1.0, -1.0, 0.0], draw_id: 0, tex_coords: [1.0, 1.0] },
        TileVertex { coords: [1.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0] },
        TileVertex { coords: [-1.0, -1.0, 0.0], draw_id: 0, tex_coords: [0.0, 1.0] },
        TileVertex { coords: [1.0, 1.0, 0.0], draw_id: 0, tex_coords: [1.0, 0.0] },
        TileVertex { coords: [-1.0, 1.0, 0.0], draw_id: 0, tex_coords: [0.0, 0.0] },
    ];
    // The one real variable under test: draw_color.W = 0.0.
    let draw_params = [TileDrawParams { draw_color: [1.0, 1.0, 1.0, 0.0], draw_flags: 0, _padding: [0; 3] }];

    let render_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("zero-alpha tile test target"),
        size: wgpu::Extent3d { width: 4, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let render_target_view = render_target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &render_target);

    pipeline.render(
        device,
        queue,
        TileDrawCall {
            frame_uniforms_buffer: &frame_buffer,
            vertices: &vertices,
            draw_params: &draw_params,
            texture_view: &cached.view,
            sampler: &sampler,
            target: &render_target_view,
            depth_target: &depth_view,
            load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
        },
    );

    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zero-alpha tile test readback buffer"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("zero-alpha tile test readback encoder"),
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
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 4, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback_buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("readback buffer map_async should succeed on a working device");
    });
    device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll should succeed on a working device");
    let mapped =
        slice.get_mapped_range().expect("buffer should be mapped after a successful map_async + device.poll");

    // RGB only, not the full RGBA: write_mask::ALL means the
    // fragment shader's own output alpha (texel.a * draw_color.W
    // = 1.0 * 0.0 = 0.0) is still written straight to the
    // texture's alpha channel -- blend: None disables blending
    // math, not which channels get written. That stored 0 alpha
    // is an expected, real consequence of this test's own W=0.0
    // input, not itself evidence of (or against) the real bug
    // this test exists to catch, which is specifically about
    // whether the *color* channels replaced the clear color
    // outright or blended with it.
    let pixel_rgb = &mapped[0..3];
    assert_eq!(
        pixel_rgb,
        &[255u8, 0, 0],
        "expected the tile to render fully opaque red (RGB) despite draw_color.W = 0.0 \
             (blend: None must replace, not blend, the clear color), got {pixel_rgb:?} -- a \
             blue-leaning result here would mean the pipeline is still alpha-blending"
    );
    println!(
        "TilePipeline::render confirmed empirically to stay fully opaque with a zero-alpha \
             draw_color (blend: None, not the earlier wrong ALPHA_BLENDING default) on adapter \
             {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
}

#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn post_process_applies_gamma_and_keeps_orientation() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;

    // 1x2 source: top row (64,64,64), bottom row (255,0,0).
    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("post_process test source"),
        size: wgpu::Extent3d { width: 1, height: 2, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &source,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[64, 64, 64, 255, 255, 0, 0, 255],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(2) },
        wgpu::Extent3d { width: 1, height: 2, depth_or_array_layers: 1 },
    );
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("post_process test target"),
        size: wgpu::Extent3d { width: 1, height: 2, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let mut uniforms: crate::FrameUniforms = bytemuck::Zeroable::zeroed();
    uniforms.gamma = 2.0;
    uniforms.y_scale = 1.0;
    let frame_uniforms_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("post_process test frame uniforms"),
        size: std::mem::size_of::<crate::FrameUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_uniforms_buffer, 0, bytemuck::bytes_of(&uniforms));

    let pipeline = PostProcessPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let mut encoder = device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("post_process test encoder") });
    pipeline.record(device, &mut encoder, &frame_uniforms_buffer, &source_view, &target_view);
    queue.submit(std::iter::once(encoder.finish()));

    let pixels = crate::capture::read_texture_rgba8(&created, &target)
        .expect("Rgba8Unorm with COPY_SRC should read back");
    let top = &pixels[0..4];
    let bottom = &pixels[4..8];
    println!(
        "post_process top pixel {top:?}, bottom pixel {bottom:?} on adapter {:?} backend {}",
        created.adapter_name,
        backend_name(created.backend)
    );
    // Top: gamma_correct(64/255, 2.0) = sqrt(0.251) = 0.501 -> 128.
    for (channel, (got, want)) in top.iter().zip([128u8, 128, 128, 255]).enumerate() {
        assert!(
            got.abs_diff(want) <= 1,
            "channel {channel}: expected {want} +-1, got {got}; top row must be gamma-corrected"
        );
    }
    // Bottom stays (255,0,0): gamma does not move 0 or 1, and the top/bottom orientation holds.
    assert_eq!(
        bottom,
        &[255u8, 0, 0, 255],
        "expected the bottom row to stay red (orientation preserved), got {bottom:?}"
    );
}

/// `DrawArena` replays several draws (different textures, overlapping parameter
/// windows) in one pass, and back-to-back flushes stay correct while earlier
/// work may still be executing.
#[test]
#[ignore = "needs a real GPU adapter; run explicitly with `cargo test -p hp2-wgpu -- --ignored`"]
fn draw_arena_replays_several_tile_draws_in_one_pass_and_back_to_back_flushes() {
    let created = create_device_sync(BackendChoice::Auto, None::<HeadlessSurfaceCreator>)
        .expect("expected a real device to be created");
    let device = &created.device;
    let queue = &created.queue;
    let mut frame_bytes = [0u8; 528];
    for i in 0..4 {
        let offset = 256 + i * 20;
        frame_bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("arena test frame uniforms"),
        size: 528,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);
    let pipeline = TilePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm, RenderState::OPAQUE);
    let mut texture_cache = crate::texture::TextureCache::new();
    let red = texture_cache
        .upload_rgba8(&created, 1, 1, 1, &[255, 0, 0, 255], crate::texture::TextureOptions::default())
        .view
        .clone();
    let green = texture_cache
        .upload_rgba8(&created, 2, 1, 1, &[0, 255, 0, 255], crate::texture::TextureOptions::default())
        .view
        .clone();
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let quad = |x0: f32, x1: f32| {
        let v = |x: f32, y: f32| TileVertex { coords: [x, y, 0.0], draw_id: 0, tex_coords: [0.0, 0.0] };
        [v(x0, -1.0), v(x1, -1.0), v(x1, 1.0), v(x0, -1.0), v(x1, 1.0), v(x0, 1.0)]
    };
    let params = [TileDrawParams { draw_color: [1.0; 4], draw_flags: 0, _padding: [0; 3] }];
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("arena test target"),
        size: wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = cleared_depth_view(device, queue, &target);
    let readback = |expect: [[u8; 4]; 3]| {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arena test readback"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d { width: 64, height: 1, depth_or_array_layers: 1 },
        );
        queue.submit(std::iter::once(encoder.finish()));
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let mapped = slice.get_mapped_range().expect("mapped");
        for (x, want) in [(8usize, expect[0]), (32, expect[1]), (56, expect[2])] {
            assert_eq!(&mapped[x * 4..x * 4 + 4], &want, "pixel {x}");
        }
    };
    // Submission 1: clear to blue, then red on the left quarter and green on the
    // right quarter in one arena (two draws, two textures, overlapping windows).
    {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        }));
        let mut arena = DrawArena::default();
        arena.push_tile(&pipeline, &frame_buffer, &quad(-1.0, -0.5), &params, &red, &sampler);
        arena.push_tile(&pipeline, &frame_buffer, &quad(0.5, 1.0), &params, &green, &sampler);
        arena.submit(device, queue, &mut encoder, &target_view, &depth_view);
        queue.submit(std::iter::once(encoder.finish()));
    }
    // (No readback here: submission 2 must reuse the buffers while submission 1
    // may still be executing, exactly like two flushes in one frame.)
    // Submission 2 follows immediately with different geometry.
    {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let mut arena = DrawArena::default();
        arena.push_tile(&pipeline, &frame_buffer, &quad(-0.25, 0.25), &params, &green, &sampler);
        arena.submit(device, queue, &mut encoder, &target_view, &depth_view);
        queue.submit(std::iter::once(encoder.finish()));
    }
    readback([[255, 0, 0, 255], [0, 255, 0, 255], [0, 255, 0, 255]]);
}
