//! Post-process and world post-effect (bloom, ambient occlusion) pipelines.

use super::*;

pub struct PostProcessPipeline {
    pipeline: wgpu::RenderPipeline,
    frame_uniforms_layout: wgpu::BindGroupLayout,
    source_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl PostProcessPipeline {
    /// Builds the pipeline for `color_format`, the real output format.
    /// A nearest-filtered, clamped sampler also supports scaling a logical
    /// fullscreen scene into the desktop drawable.
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        Self::new_with_samples(device, color_format, 1)
    }

    pub fn new_with_samples(device: &wgpu::Device, color_format: wgpu::TextureFormat, samples: u32) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("postprocess.wgsl (draw.rs production)"),
            source: wgpu::ShaderSource::Wgsl(POST_PROCESS_WGSL_SOURCE.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("postprocess.wgsl present pipeline"),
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
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let frame_uniforms_layout = pipeline.get_bind_group_layout(0);
        let source_layout = pipeline.get_bind_group_layout(1);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("postprocess.wgsl source sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..wgpu::SamplerDescriptor::default()
        });
        Self { pipeline, frame_uniforms_layout, source_layout, sampler }
    }

    /// Records (does **not** submit) one pass that clears `target` to
    /// black and draws `source` over all of it. `frame_uniforms_buffer`
    /// supplies `gamma` and `y_scale`.
    pub fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_uniforms_buffer: &wgpu::Buffer,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        self.record_with_viewport(device, encoder, frame_uniforms_buffer, source, target, None, None);
    }

    /// Draw into a centered subrectangle after clearing the whole output to black.
    pub fn record_with_viewport(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_uniforms_buffer: &wgpu::Buffer,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        viewport: Option<(f32, f32, f32, f32)>,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let frame_uniforms_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("postprocess.wgsl frame uniforms bind group"),
            layout: &self.frame_uniforms_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_uniforms_buffer.as_entire_binding(),
            }],
        });
        let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("postprocess.wgsl source bind group"),
            layout: &self.source_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(source) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("postprocess.wgsl present pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &frame_uniforms_bind_group, &[]);
        pass.set_bind_group(1, &source_bind_group, &[]);
        if let Some((x, y, width, height)) = viewport {
            pass.set_viewport(x, y, width, height, 0.0, 1.0);
        }
        pass.draw(0..4, 0..1);
    }
}

/// Optional world-only post effects (`[WgpuDrv.WgpuRenderDevice]` Bloom, AmbientOcclusion,
/// ColorGrading, Sharpen, FXAA). Applied when the world is composited; UI is unaffected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldPost {
    pub bloom: bool,
    /// Bloom contribution as an integer percentage from 0 to 100.
    pub bloom_strength: u8,
    pub ambient_occlusion: bool,
    pub color_grading: bool,
    pub sharpen: bool,
    pub fxaa: bool,
}

impl Default for WorldPost {
    fn default() -> Self {
        Self {
            bloom: false,
            bloom_strength: 100,
            ambient_occlusion: false,
            color_grading: false,
            sharpen: false,
            fxaa: false,
        }
    }
}

impl WorldPost {
    pub fn any(self) -> bool {
        (self.bloom && self.bloom_strength != 0)
            || self.ambient_occlusion
            || self.color_grading
            || self.sharpen
            || self.fxaa
    }

    pub(crate) fn canonical(self) -> Self {
        let mut post = self;
        post.bloom_strength = post.bloom_strength.min(100);
        if !post.bloom || post.bloom_strength == 0 {
            post.bloom = false;
            post.bloom_strength = 0;
        }
        post
    }
}

/// World post-effect composite. The source and destination must not alias.
pub(crate) struct WorldPostPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    depth_planes: Option<[wgpu::Buffer; 4]>,
}

impl WorldPostPipeline {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        post: WorldPost,
        depth_samples: u32,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world post shader"),
            source: wgpu::ShaderSource::Wgsl(world_post_source(post, depth_samples).into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("world post pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("world post sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        use wgpu::util::DeviceExt;
        // Four immutable projection choices are reused, so changing draw distance
        // does not allocate or upload a new uniform every frame.
        let depth_planes = post.ambient_occlusion.then(|| {
            [
                crate::Z_FAR_NORMAL,
                crate::Z_FAR_NORMAL * 2.0,
                crate::Z_FAR_NORMAL * 4.0,
                crate::Z_FAR_WIREFRAME,
            ]
            .map(|far| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("world post depth plane"),
                    contents: bytemuck::bytes_of(&[far, 0.0, 0.0, 0.0]),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
            })
        });
        Self { pipeline, layout, sampler, depth_planes }
    }

    /// `depth` is required exactly when the pipeline was built with ambient occlusion.
    pub(crate) fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        depth: Option<&wgpu::TextureView>,
        target: &wgpu::TextureView,
        depth_plane: usize,
    ) -> Result<(), String> {
        let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(source) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
        ];
        if let Some(planes) = &self.depth_planes {
            let depth = depth.ok_or("ambient occlusion needs the world depth")?;
            entries.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(depth),
            });
            entries
                .push(wgpu::BindGroupEntry { binding: 3, resource: planes[depth_plane].as_entire_binding() });
        }
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world post source"),
            layout: &self.layout,
            entries: &entries,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("world post composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        pass.draw(0..4, 0..1);
        Ok(())
    }
}
