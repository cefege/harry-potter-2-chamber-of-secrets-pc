//! `simple.wgsl` line and flat-triangle pipelines.

use super::*;

impl SimpleLinePipeline {
    /// Builds the pipeline for `color_format`, the real target this
    /// pipeline renders into. `state` supplies the blend, color-mask and
    /// depth state; each distinct `RenderState` needs its own pipeline.
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat, state: RenderState) -> Self {
        Self::new_with_samples(device, color_format, state, 1)
    }

    pub fn new_with_samples(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        state: RenderState,
        samples: u32,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("simple.wgsl (draw.rs production)"),
            source: draw_shader(SIMPLE_WGSL_SOURCE),
        });
        // Matches VertexInput: @location(0) coords: vec3<f32>,
        // @location(1) draw_id: u32 -- same shape already proven
        // against a real pipeline in this crate's own
        // simple_wgsl_builds_a_render_pipeline_on_a_real_adapter test.
        let vertex_attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: std::mem::size_of::<[f32; 3]>() as u64,
                shader_location: 1,
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("simple.wgsl line pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LineVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: Some(state.depth_stencil()),
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(state.color_target(color_format))],
            }),
            multiview_mask: None,
            cache: None,
        });
        let frame_uniforms_layout = pipeline.get_bind_group_layout(0);
        let draw_params_layout = pipeline.get_bind_group_layout(1);
        Self { pipeline, frame_uniforms_layout, draw_params_layout }
    }

    /// Uploads `call`'s buffers and records (does **not** submit) a
    /// real render pass drawing `call.vertices` (a flat `LineList`:
    /// every consecutive pair is one line, matching `Draw2DLine`'s
    /// own real `GL_LINES` `DrawMode`) into `call.target`, using
    /// `call.frame_uniforms_buffer` (this crate's own `RenderLoop::
    /// set_scene_node` produces one of the right size/layout) and
    /// `call.draw_params` (one entry per real `DrawID`, indexed by
    /// each vertex's own `draw_id` field) -- into `encoder`, whichever
    /// one the caller passes. This is the real integration point for
    /// drawing into a live `RenderLoop` frame: `call.load` must be
    /// `wgpu::LoadOp::Load` and `encoder` must be the *same*,
    /// still-open `CommandEncoder` `lock_frame`'s own clear pass was
    /// recorded into (not a fresh one) -- `LineDrawCall`'s own `load`
    /// field doc has the full correctness reasoning for why a fresh
    /// encoder plus a separate `queue.submit` would silently lose the
    /// draw. `device`/`queue` are still needed here (buffer creation/
    /// upload), even though this does not submit anything itself.
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        call: LineDrawCall<'_>,
    ) {
        let LineDrawCall { frame_uniforms_buffer, vertices, draw_params, target, depth_target, load } = call;
        assert!(
            draw_params.len() <= MAX_DRAWS,
            "draw_params.len() ({}) exceeds simple.wgsl's real MAX_DRAWS ({MAX_DRAWS})",
            draw_params.len()
        );
        assert!(
            vertices.len().is_multiple_of(2),
            "LineList topology needs an even number of vertices, got {}",
            vertices.len()
        );

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs line vertex buffer"),
            size: (std::mem::size_of_val(vertices)) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(vertices));

        // draw_params is a fixed-size MAX_DRAWS array in the real
        // shader (WGSL uniform arrays need a const-expression length,
        // this crate's own module doc already has the full reasoning
        // for why), so the uniform buffer backing it is always the
        // full MAX_DRAWS size regardless of how many entries the
        // caller actually supplied -- padded with zeroed entries
        // rather than a buffer sized to just `draw_params.len()`.
        let mut padded_params = vec![DrawParams { draw_color: [0.0; 4] }; MAX_DRAWS];
        padded_params[..draw_params.len()].copy_from_slice(draw_params);
        let draw_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs line draw-params buffer"),
            size: (MAX_DRAWS * std::mem::size_of::<DrawParams>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&draw_params_buffer, 0, bytemuck::cast_slice(&padded_params));

        let frame_uniforms_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs frame uniforms bind group"),
            layout: &self.frame_uniforms_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_uniforms_buffer.as_entire_binding(),
            }],
        });
        let draw_params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs draw params bind group"),
            layout: &self.draw_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: draw_params_buffer.as_entire_binding() }],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draw.rs line render pass"),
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
        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        pass.draw(0..vertices.len() as u32, 0..1);
    }

    /// Standalone wrapper around `record`: creates its own fresh
    /// `CommandEncoder`, records into it, submits, and blocks until
    /// GPU work completes before returning, so a caller can safely
    /// read `call.target` back immediately afterward. Correct only
    /// for a caller that owns the whole encoder lifecycle itself and
    /// is not drawing into a live `RenderLoop` frame -- this crate's
    /// own offscreen tests, or any other fully self-contained render.
    /// Drawing into a real in-progress `RenderLoop` frame must use
    /// `record` directly against that frame's own `CommandEncoder`
    /// instead (`LineDrawCall::load`'s own doc has the full
    /// correctness reasoning for why this standalone version cannot
    /// be used for that).
    pub fn render(&self, device: &wgpu::Device, queue: &wgpu::Queue, call: LineDrawCall<'_>) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("draw.rs line render encoder"),
        });
        self.record(device, queue, &mut encoder, call);
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after a real line render");
    }
}

impl SimpleTrianglePipeline {
    /// Same contract as `SimpleLinePipeline::new`: `state` supplies the
    /// blend, color-mask and depth state. `primitive.topology` is
    /// `TriangleList`, matching `DrawSimpleTriangleProgram`'s
    /// `GL_TRIANGLES` `DrawMode`.
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat, state: RenderState) -> Self {
        Self::new_with_samples(device, color_format, state, 1)
    }

    pub fn new_with_samples(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        state: RenderState,
        samples: u32,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("simple.wgsl (draw.rs triangle production)"),
            source: draw_shader(SIMPLE_WGSL_SOURCE),
        });
        let vertex_attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: std::mem::size_of::<[f32; 3]>() as u64,
                shader_location: 1,
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("simple.wgsl triangle pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<LineVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: Some(state.depth_stencil()),
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(state.color_target(color_format))],
            }),
            multiview_mask: None,
            cache: None,
        });
        let frame_uniforms_layout = pipeline.get_bind_group_layout(0);
        let draw_params_layout = pipeline.get_bind_group_layout(1);
        Self { pipeline, frame_uniforms_layout, draw_params_layout }
    }

    /// Same real contract as `SimpleLinePipeline::record` (that
    /// method's own doc has the full correctness reasoning for
    /// `encoder`/`call.load`) -- `vertices.len().is_multiple_of(3)`
    /// (`TriangleList`, not `LineList`'s own `is_multiple_of(2)`) is
    /// the one real difference.
    pub fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        call: LineDrawCall<'_>,
    ) {
        let LineDrawCall { frame_uniforms_buffer, vertices, draw_params, target, depth_target, load } = call;
        assert!(
            draw_params.len() <= MAX_DRAWS,
            "draw_params.len() ({}) exceeds simple.wgsl's real MAX_DRAWS ({MAX_DRAWS})",
            draw_params.len()
        );
        assert!(
            vertices.len().is_multiple_of(3),
            "TriangleList topology needs a vertex count that is a multiple of 3, got {}",
            vertices.len()
        );

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs triangle vertex buffer"),
            size: (std::mem::size_of_val(vertices)) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(vertices));

        let mut padded_params = vec![DrawParams { draw_color: [0.0; 4] }; MAX_DRAWS];
        padded_params[..draw_params.len()].copy_from_slice(draw_params);
        let draw_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw.rs triangle draw-params buffer"),
            size: (MAX_DRAWS * std::mem::size_of::<DrawParams>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&draw_params_buffer, 0, bytemuck::cast_slice(&padded_params));

        let frame_uniforms_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs triangle frame uniforms bind group"),
            layout: &self.frame_uniforms_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_uniforms_buffer.as_entire_binding(),
            }],
        });
        let draw_params_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draw.rs triangle draw params bind group"),
            layout: &self.draw_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: draw_params_buffer.as_entire_binding() }],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draw.rs triangle render pass"),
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
        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        pass.draw(0..vertices.len() as u32, 0..1);
    }

    /// Same real contract as `SimpleLinePipeline::render`.
    pub fn render(&self, device: &wgpu::Device, queue: &wgpu::Queue, call: LineDrawCall<'_>) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("draw.rs triangle render encoder"),
        });
        self.record(device, queue, &mut encoder, call);
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll should succeed after a real triangle render");
    }
}
