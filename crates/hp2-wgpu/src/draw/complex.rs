//! `complex.wgsl` vertex and draw-parameter layouts and the complex-surface pipeline.

use super::*;

/// Byte-for-byte mirror of `complex.wgsl`'s own real `VertexInput`
/// (`@location(0) coords: vec3<f32>, @location(1) draw_id: u32`),
/// matching the already-proven layout from this crate's own `complex_
/// wgsl_builds_a_render_pipeline_on_a_real_adapter` test (`array_
/// stride: 16`). No `tex_coords`/`light_color`/`fog_color` the way
/// `GouraudVertex` has: real BSP surfaces have no per-vertex UVs at
/// all -- every texture layer's UV is computed in the vertex shader
/// from the surface's own shared planar `XAxis`/`YAxis` mapping axes
/// (`complex.wgsl`'s own module doc has the full real citation), so
/// per-vertex data here really is just `Coords`/`DrawID`, matching
/// the real source's own comment on why `Normal` is kept in the real
/// struct but never read (32-byte alignment padding, not a real input
/// this base path uses -- already excluded here, same reasoning
/// `GouraudVertex`'s own doc already has for its own unused `Normal`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ComplexVertex {
    pub coords: [f32; 3],
    pub draw_id: u32,
}

/// `ComplexVertex` minus `draw_id` -- the real per-vertex shape a
/// caller (a future `RenderLoop::queue_complex_surface`/`hp2_rs_wgpu_
/// queue_complex_surface` FFI array parameter) provides, same real
/// reasoning as `GouraudVertexInput`'s own doc (no `draw_id` until a
/// real `unlock_frame` flush assigns a chunk-local one). Real BSP
/// surfaces have no other real per-vertex fields at all in this base
/// path (`ComplexVertex`'s own doc has the full real citation for
/// why) -- just the triangulated `Coords` a future `WgpuDrv.cpp`
/// override builds from the real `FSavedPoly`/`FTransform` linked
/// list (`DrawComplex.cpp:206-248`'s own real fan-triangulation,
/// mirroring `queue_triangles`' own already-established non-indexed
/// fan-expansion shape).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ComplexVertexInput {
    pub coords: [f32; 3],
}

/// Byte-for-byte mirror of `complex.wgsl`'s own real `DrawParameters`
/// (`diffuse_uv`/`light_map_uv`/`fog_map_uv`: vec4<f32>, `diffuse_
/// info`: vec4<f32>, `x_axis`/`y_axis`: vec4<f32>, `draw_flags`: u32)
/// -- six real `vec4<f32>` fields (already 16-byte aligned) plus one
/// trailing `u32`, same `_padding`-to-the-next-16-byte-boundary
/// reasoning as `TileDrawParams`/`GouraudDrawParams`. Each `*_uv`
/// field is `(UMult, VMult, UPan, VPan)` for that real texture layer
/// (`texture_uv_mult`/`texture_uv_pan`'s own real per-bind formulas,
/// confirmed against `SetTextureHelper`'s own real `vec4(UMult, VMult,
/// UPan, VPan)` construction, `DrawComplex.cpp:37`) -- `.xy`=mult,
/// `.zw`=pan, matching `complex.wgsl`'s own vertex shader reads
/// exactly (`(map_dot - params.diffuse_uv.zw) * params.diffuse_uv.xy`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ComplexDrawParams {
    pub diffuse_uv: [f32; 4],
    pub light_map_uv: [f32; 4],
    pub fog_map_uv: [f32; 4],
    pub diffuse_info: [f32; 4],
    pub x_axis: [f32; 4],
    pub y_axis: [f32; 4],
    pub draw_flags: u32,
    pub _padding: [u32; 3],
}

/// Groups `ComplexPipeline::record`/`::render`'s "what to draw"
/// arguments, same reasoning as `TileDrawCall`/`GouraudDrawCall` --
/// now with *three* real texture/sampler pairs (diffuse/light map/fog
/// map, `complex.wgsl`'s own `@group(2)` bindings 0-5) instead of one,
/// matching the real source's own multi-layer `DrawComplexSurface`.
/// Real surfaces without a lightmap/fogmap still need *some* valid
/// bound texture here (WGSL cannot conditionally declare a binding
/// the way the real GLSL's own `#if OPT_HasLightMap` can) --
/// `complex.wgsl`'s own module doc already has the full real
/// reasoning for why the sampled value is simply discarded via
/// `select()` in that case, not read from this struct's own fields at
/// all; this crate's own future `queue_complex_surface` wiring is
/// responsible for choosing *which* real or dummy texture view to
/// pass here, not this struct.
pub struct ComplexDrawCall<'a> {
    pub frame_uniforms_buffer: &'a wgpu::Buffer,
    pub vertices: &'a [ComplexVertex],
    pub draw_params: &'a [ComplexDrawParams],
    pub diffuse_texture_view: &'a wgpu::TextureView,
    pub diffuse_sampler: &'a wgpu::Sampler,
    pub light_map_texture_view: &'a wgpu::TextureView,
    pub light_map_sampler: &'a wgpu::Sampler,
    pub fog_map_texture_view: &'a wgpu::TextureView,
    pub fog_map_sampler: &'a wgpu::Sampler,
    pub target: &'a wgpu::TextureView,
    /// Depth target. The caller clears it to 1.0 before the first draw
    /// of a frame; this pass only loads and stores it.
    pub depth_target: &'a wgpu::TextureView,
    pub load: wgpu::LoadOp<wgpu::Color>,
}

impl ComplexPipeline {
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
            label: Some("complex.wgsl (draw.rs production)"),
            source: draw_shader(COMPLEX_WGSL_SOURCE),
        });
        let vertex_attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 12, shader_location: 1 },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("complex.wgsl pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ComplexVertex>() as u64,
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

    /// Same real contract as `TilePipeline::record`/`GouraudPipeline::
    /// record` (`TilePipeline::record`'s own doc has the full
    /// correctness reasoning for `encoder`/`call.load`) --
    /// `TriangleList` topology, matching real `DrawComplexSurface`'s
    /// own flat fan-triangulated vertex list (`DrawComplex.cpp:
    /// 234-244`).
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        call: ComplexDrawCall<'_>,
    ) {
        let ComplexDrawCall {
            frame_uniforms_buffer,
            vertices,
            draw_params,
            diffuse_texture_view,
            diffuse_sampler,
            light_map_texture_view,
            light_map_sampler,
            fog_map_texture_view,
            fog_map_sampler,
            target,
            depth_target,
            load,
        } = call;
        assert!(
            draw_params.len() <= MAX_DRAWS,
            "draw_params.len() ({}) exceeds complex.wgsl's real MAX_DRAWS ({MAX_DRAWS})",
            draw_params.len()
        );
        assert!(
            vertices.len().is_multiple_of(3),
            "TriangleList topology needs a vertex count that is a multiple of 3, got {}",
            vertices.len()
        );

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs complex vertex buffer"),
            size: (std::mem::size_of_val(vertices)) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(vertices));

        let mut padded_params = vec![
            ComplexDrawParams {
                diffuse_uv: [0.0; 4],
                light_map_uv: [0.0; 4],
                fog_map_uv: [0.0; 4],
                diffuse_info: [0.0; 4],
                x_axis: [0.0; 4],
                y_axis: [0.0; 4],
                draw_flags: 0,
                _padding: [0; 3],
            };
            MAX_DRAWS
        ];
        padded_params[..draw_params.len()].copy_from_slice(draw_params);
        let draw_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs complex draw-params buffer"),
            size: (MAX_DRAWS * std::mem::size_of::<ComplexDrawParams>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&draw_params_buffer, 0, bytemuck::cast_slice(&padded_params));

        let frame_uniforms_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs complex frame uniforms bind group"),
            layout: &self.frame_uniforms_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_uniforms_buffer.as_entire_binding(),
            }],
        });
        let draw_params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs complex draw params bind group"),
            layout: &self.draw_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: draw_params_buffer.as_entire_binding() }],
        });
        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs complex texture bind group"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(diffuse_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(diffuse_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(light_map_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(light_map_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(fog_map_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(fog_map_sampler),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draw.rs complex render pass"),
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
    pub fn render(&self, device: &wgpu::Device, queue: &wgpu::Queue, call: ComplexDrawCall<'_>) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("draw.rs complex render encoder"),
        });
        self.record(device, queue, &mut encoder, call);
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after a real complex render");
    }
}
