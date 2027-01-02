//! `gouraud.wgsl` vertex and draw-parameter layouts and the gouraud pipeline.

use super::*;

/// Byte-for-byte mirror of `gouraud.wgsl`'s own real `VertexInput`
/// (`@location(0) coords: vec3<f32>, @location(1) draw_id: u32,
/// @location(2) tex_coords: vec2<f32>, @location(3) light_color:
/// vec4<f32>, @location(4) fog_color: vec4<f32>`), matching the
/// already-proven vertex layout from this crate's own `gouraud_wgsl_
/// builds_a_render_pipeline_on_a_real_adapter` test (`array_stride:
/// 56`, offsets `0/12/16/24/40`) -- no `#[repr(C)]` padding needed:
/// each field's own natural `f32`/`u32` alignment (4 bytes) already
/// divides every one of those offsets evenly. `coords` are *not*
/// screen-to-clip-transformed the way `LineVertex`/`TileVertex`'s own
/// coords are -- real `BufferVert` (`DrawGouraud.cpp:35-43`) copies
/// `FTransTexture::Point` straight through (`glm::vec3(P->Point.X,
/// P->Point.Y, P->Point.Z)`), and `gouraud.wgsl`'s own `vs_main`
/// feeds that directly into `modelviewproj_mat` with no other
/// transform -- confirmed by direct re-read of both, not assumed
/// from `TileVertex`'s superficially similar shape. No `normals`
/// field: `gouraud.wgsl`'s own `VertexInput` already deliberately
/// omits it (bump-mapping only, not read anywhere in this crate's
/// own ported fragment shader scope, that shader's own module doc
/// has the full citation).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GouraudVertex {
    pub coords: [f32; 3],
    pub draw_id: u32,
    pub tex_coords: [f32; 2],
    pub light_color: [f32; 4],
    pub fog_color: [f32; 4],
}

/// `GouraudVertex` minus `draw_id` -- the real per-vertex shape a
/// caller (a future `RenderLoop::queue_triangles`/`hp2_rs_wgpu_
/// queue_triangles` FFI array parameter) provides, matching real
/// `BufferVert`'s own four real `FTransTexture` fields exactly
/// (`Point`/`TexCoords`/`Light`/`Fog` -- `Normal` excluded, same
/// reasoning `GouraudVertex`'s own doc already has). `draw_id` is
/// not known until a real `unlock_frame` flush actually assigns a
/// chunk-local one (same established pattern `QueuedLine`/
/// `QueuedTile`'s own corner structs already use -- geometry carries
/// no `draw_id` of its own until flush time), so this is a distinct,
/// smaller type rather than `GouraudVertex` itself with a throwaway
/// placeholder value a caller would have to remember never matters.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GouraudVertexInput {
    pub coords: [f32; 3],
    pub tex_coords: [f32; 2],
    pub light_color: [f32; 4],
    pub fog_color: [f32; 4],
}

/// Byte-for-byte mirror of `gouraud.wgsl`'s own real `DrawParameters`
/// (`diffuse_info: vec4<f32>, draw_color: vec4<f32>, draw_flags:
/// u32`) -- same `_padding`-to-32-bytes reasoning as `TileDrawParams`
/// (two `vec4<f32>` fields, already 16-byte aligned with nothing
/// trailing them, plus one `u32` that needs rounding the whole
/// struct's own stride up to the next 16-byte boundary). `draw_color`
/// is written here (`[0.0, 0.0, 0.0, texture_alpha]`, matching the
/// real non-hit-testing branch of `PrepareGouraudCall:168`) even
/// though `gouraud.wgsl`'s own `fs_main` never actually reads it in
/// this crate's current ported scope (`TextureAlpha` already reaches
/// the shader via `diffuse_info.w` too, confirmed real and not a
/// double-write bug: outside hit-testing, the real `DrawColor.w` is
/// genuinely redundant with `DiffuseInfo.w`) -- keeping the real GPU
/// buffer layout honest/forward-compatible with a future real hit-
/// testing wiring that *would* need `DrawColor`, not silently
/// dropping a real struct field this port happens not to read yet.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GouraudDrawParams {
    pub diffuse_info: [f32; 4],
    pub draw_color: [f32; 4],
    pub draw_flags: u32,
    pub _padding: [u32; 3],
}

/// Groups `GouraudPipeline::record`/`::render`'s "what to draw"
/// arguments, same reasoning as `TileDrawCall`.
pub struct GouraudDrawCall<'a> {
    pub frame_uniforms_buffer: &'a wgpu::Buffer,
    pub vertices: &'a [GouraudVertex],
    pub draw_params: &'a [GouraudDrawParams],
    pub texture_view: &'a wgpu::TextureView,
    pub sampler: &'a wgpu::Sampler,
    pub target: &'a wgpu::TextureView,
    /// Depth target; see `LineDrawCall::depth_target`.
    pub depth_target: &'a wgpu::TextureView,
    pub load: wgpu::LoadOp<wgpu::Color>,
}

impl GouraudPipeline {
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat, state: RenderState) -> Self {
        Self::new_with_samples(device, color_format, state, 1)
    }

    pub fn new_with_samples(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        state: RenderState,
        samples: u32,
    ) -> Self {
        let a2c = alpha_to_coverage(samples, state);
        let constants = quality_constants(a2c);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gouraud.wgsl (draw.rs production)"),
            source: draw_shader(GOURAUD_WGSL_SOURCE),
        });
        let vertex_attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 16, shader_location: 2 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 24, shader_location: 3 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 40, shader_location: 4 },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gouraud.wgsl pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GouraudVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attributes,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(state.depth_stencil()),
            multisample: wgpu::MultisampleState {
                count: samples,
                alpha_to_coverage_enabled: a2c,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &constants,
                    ..Default::default()
                },
                targets: &[Some(state.color_target(color_format))],
            }),
            multiview_mask: None,
            cache: None,
        });
        let frame_uniforms_layout = pipeline.get_bind_group_layout(0);
        let draw_params_layout = pipeline.get_bind_group_layout(1);
        let texture_layout = pipeline.get_bind_group_layout(2);
        Self { pipeline, frame_uniforms_layout, draw_params_layout, texture_layout }
    }

    /// Same real contract as `TilePipeline::record` (that method's
    /// own doc has the full correctness reasoning for `encoder`/
    /// `call.load`) -- `TriangleList` topology, matching real
    /// `DrawTriangles`' own flat (indexed-or-fan-expanded) triangle
    /// list (`DrawGouraud.cpp:337-350`, both the indexed and fan
    /// branches already expand to a flat triangle-list shape before
    /// this point, this crate's own `queue_triangles` orchestration
    /// does the same).
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        call: GouraudDrawCall<'_>,
    ) {
        let GouraudDrawCall {
            frame_uniforms_buffer,
            vertices,
            draw_params,
            texture_view,
            sampler,
            target,
            depth_target,
            load,
        } = call;
        assert!(
            draw_params.len() <= MAX_DRAWS,
            "draw_params.len() ({}) exceeds gouraud.wgsl's real MAX_DRAWS ({MAX_DRAWS})",
            draw_params.len()
        );
        assert!(
            vertices.len().is_multiple_of(3),
            "TriangleList topology needs a vertex count that is a multiple of 3, got {}",
            vertices.len()
        );

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs gouraud vertex buffer"),
            size: (std::mem::size_of_val(vertices)) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(vertices));

        let mut padded_params = vec![
            GouraudDrawParams {
                diffuse_info: [0.0; 4],
                draw_color: [0.0; 4],
                draw_flags: 0,
                _padding: [0; 3],
            };
            MAX_DRAWS
        ];
        padded_params[..draw_params.len()].copy_from_slice(draw_params);
        let draw_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs gouraud draw-params buffer"),
            size: (MAX_DRAWS * std::mem::size_of::<GouraudDrawParams>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&draw_params_buffer, 0, bytemuck::cast_slice(&padded_params));

        let frame_uniforms_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs gouraud frame uniforms bind group"),
            layout: &self.frame_uniforms_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_uniforms_buffer.as_entire_binding(),
            }],
        });
        let draw_params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs gouraud draw params bind group"),
            layout: &self.draw_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: draw_params_buffer.as_entire_binding() }],
        });
        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs gouraud texture bind group"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draw.rs gouraud render pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_target,
                depth_ops: Some(wgpu::Operations { load: depth_load_for(load), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &frame_uniforms_bind_group, &[]);
        pass.set_bind_group(1, &draw_params_bind_group, &[]);
        pass.set_bind_group(2, &texture_bind_group, &[]);
        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        pass.draw(0..vertices.len() as u32, 0..1);
    }

    /// Same real contract as `TilePipeline::render`.
    pub fn render(&self, device: &wgpu::Device, queue: &wgpu::Queue, call: GouraudDrawCall<'_>) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("draw.rs gouraud render encoder"),
        });
        self.record(device, queue, &mut encoder, call);
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after a real gouraud render");
    }
}
