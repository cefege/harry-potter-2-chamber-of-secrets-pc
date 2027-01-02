//! `tile.wgsl` vertex and draw-parameter layouts and the tile pipeline.

use super::*;

/// Byte-for-byte mirror of `tile.wgsl`'s real `VertexInput`
/// (`@location(0) coords: vec3<f32>, @location(1) draw_id: u32,
/// @location(2) tex_coords: vec2<f32>`), matching the already-proven
/// vertex layout from this crate's own `tile_wgsl_builds_a_render_
/// pipeline_on_a_real_adapter` test (`array_stride: 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TileVertex {
    pub coords: [f32; 3],
    pub draw_id: u32,
    pub tex_coords: [f32; 2],
}

/// Byte-for-byte mirror of `tile.wgsl`'s real `DrawParameters`
/// (`draw_color: vec4<f32>, draw_flags: u32`). Unlike `simple.wgsl`'s
/// `DrawParams` (a bare `vec4<f32>`, already 16-byte aligned with
/// nothing trailing it), this struct's raw size (16 + 4 = 20 bytes)
/// is *not* a multiple of 16 -- WGSL's uniform-address-space layout
/// rules round a struct's own size up to its own alignment (16, from
/// the `vec4<f32>` field) before using it as this array's real
/// per-element stride, giving a real stride of 32 bytes, not 20.
/// `_padding` makes this struct's own `size_of` match that exactly;
/// without it, writing `[TileDrawParams; N]` as a flat byte buffer
/// would silently misalign every entry after the first against the
/// real shader's own expected layout. `bytemuck::Pod`/`Zeroable`,
/// same reasoning as `LineVertex`/`DrawParams` above -- `_padding`
/// stays `pub` (not a private field defeating `Pod`'s own
/// requirements) and is always zeroed by `Zeroable`/by construction
/// in this module's own code, never read.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TileDrawParams {
    pub draw_color: [f32; 4],
    pub draw_flags: u32,
    pub _padding: [u32; 3],
}

/// Groups `TilePipeline::record`/`::render`'s "what to draw"
/// arguments, same reasoning as `LineDrawCall` (clippy's
/// `too_many_arguments`, now with two more real fields this pipeline
/// needs that `SimpleLinePipeline` does not: the bound texture and
/// its sampler, `tile.wgsl`'s real `@group(2)`).
pub struct TileDrawCall<'a> {
    pub frame_uniforms_buffer: &'a wgpu::Buffer,
    pub vertices: &'a [TileVertex],
    pub draw_params: &'a [TileDrawParams],
    pub texture_view: &'a wgpu::TextureView,
    pub sampler: &'a wgpu::Sampler,
    pub target: &'a wgpu::TextureView,
    /// Depth target; see `LineDrawCall::depth_target`.
    pub depth_target: &'a wgpu::TextureView,
    /// Same real correctness contract as `LineDrawCall::load` --
    /// `Load` plus recording into the live frame's own still-
    /// unsubmitted `CommandEncoder` (via `record`, never `render`)
    /// for any draw composited into a real `RenderLoop` frame.
    pub load: wgpu::LoadOp<wgpu::Color>,
}

impl TilePipeline {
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
            label: Some("tile.wgsl (draw.rs production)"),
            source: draw_shader(TILE_WGSL_SOURCE),
        });
        let vertex_attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: std::mem::size_of::<[f32; 3]>() as u64,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: std::mem::size_of::<[f32; 3]>() as u64 + std::mem::size_of::<u32>() as u64,
                shader_location: 2,
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tile.wgsl pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TileVertex>() as u64,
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

    /// Same real contract as `SimpleLinePipeline::record` (its own
    /// doc has the full correctness reasoning for `encoder`/`call.
    /// load`): uploads `call`'s buffers and records (does **not**
    /// submit) a real render pass drawing `call.vertices` (a flat
    /// `TriangleList`: matching `DrawTileESProgram`'s own real
    /// `GL_TRIANGLES` `DrawMode` -- every consecutive 3 vertices is
    /// one triangle, two triangles per quad, matching `SubmitTileBatch`'s
    /// own real 6-vertices-per-tile layout) into `call.target`.
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        call: TileDrawCall<'_>,
    ) {
        let TileDrawCall {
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
            "draw_params.len() ({}) exceeds tile.wgsl's real MAX_DRAWS ({MAX_DRAWS})",
            draw_params.len()
        );
        assert!(
            vertices.len().is_multiple_of(3),
            "TriangleList topology needs a vertex count that is a multiple of 3, got {}",
            vertices.len()
        );

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs tile vertex buffer"),
            size: (std::mem::size_of_val(vertices)) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(vertices));

        let mut padded_params =
            vec![TileDrawParams { draw_color: [0.0; 4], draw_flags: 0, _padding: [0; 3] }; MAX_DRAWS];
        padded_params[..draw_params.len()].copy_from_slice(draw_params);
        let draw_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs tile draw-params buffer"),
            size: (MAX_DRAWS * std::mem::size_of::<TileDrawParams>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&draw_params_buffer, 0, bytemuck::cast_slice(&padded_params));

        let frame_uniforms_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs tile frame uniforms bind group"),
            layout: &self.frame_uniforms_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_uniforms_buffer.as_entire_binding(),
            }],
        });
        let draw_params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs tile draw params bind group"),
            layout: &self.draw_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: draw_params_buffer.as_entire_binding() }],
        });
        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs tile texture bind group"),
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
            label: Some("draw.rs tile render pass"),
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

    /// Standalone wrapper around `record`, same reasoning and same
    /// correctness scope as `SimpleLinePipeline::render`.
    pub fn render(&self, device: &wgpu::Device, queue: &wgpu::Queue, call: TileDrawCall<'_>) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("draw.rs tile render encoder"),
        });
        self.record(device, queue, &mut encoder, call);
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after a real tile render");
    }
}
