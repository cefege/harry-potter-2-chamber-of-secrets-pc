//! `RenderLoop` construction, render targets, quality settings, live vsync and
//! anisotropy, sampler and post-process state, and pixel readback.

use super::*;

impl RenderLoop {
    pub fn new() -> Self {
        Self {
            configured_size: None,
            configured_present_mode: None,
            in_progress: None,
            encoded_texture_reads: std::collections::HashMap::new(),
            gpu_timing: None,
            texture_trace: std::env::var_os("HP2_TEXTURE_TRACE").map(|_| TextureTrace {
                frame: 0,
                start_frame: std::env::var("HP2_TEXTURE_TRACE_START")
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(120),
                input_frame: std::env::var("HP2_TEXTURE_TRACE_INPUT_FRAME")
                    .ok()
                    .and_then(|value| value.parse().ok()),
                updates: 0,
                emitted: 0,
            }),
            counts: FrameCounts::default(),
            frame_uniforms_segments: Vec::new(),
            batches: Vec::new(),
            line_pipelines: PipelineCache::new(),
            tile_pipelines: PipelineCache::new(),
            point_pipelines: PipelineCache::new(),
            gouraud_pipelines: PipelineCache::new(),
            complex_pipelines: PipelineCache::new(),
            depth_target: None,
            texture_cache: texture::TextureCache::new(),
            samplers: std::collections::HashMap::new(),
            anisotropy_clamp: 1,
            srgb_framebuffer: false,
            hdr: false,
            dummy_texture: None,
            last_scene: None,
            capture: None,
            capture_initialized: false,
            backing_scale: 1.0,
            logical_scene_size: None,
            present_viewport: None,
            text_atlas: text_atlas::TextAtlas::new(),
            capture_target: None,
            scene_target: None,
            postprocess_pipeline: None,
            postprocess_uniforms: None,
            world_scale_state: world_scale::WorldScaleState::default(),
        }
    }

    /// Lazily reads PNG capture configuration.
    pub(crate) fn ensure_capture_initialized(&mut self) {
        if self.capture_initialized {
            return;
        }
        self.capture_initialized = true;
        self.capture = capture::FrameCapture::from_env();
        if self.capture.is_some() {
            log::info!("WgpuDrv: frame capture enabled");
        }
    }

    /// Prepare a logical color and depth target before a display setting commits.
    /// Existing targets remain intact if allocation or validation fails.
    pub fn prepare_logical_targets(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Result<PreparedLogicalTargets, String> {
        let limit = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err("logical target dimensions exceed device limits".into());
        }
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hp2-wgpu prepared scene color target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = draw::create_depth_target(device, width, height);
        let poll_result = device.poll(wgpu::PollType::wait_indefinitely());
        let memory_error = pollster::block_on(memory.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Err(error) = poll_result {
            return Err(format!("device poll failed: {error}"));
        }
        if let Some(error) = memory_error.or(internal_error).or(validation_error) {
            return Err(format!("logical target allocation failed: {error}"));
        }
        Ok(PreparedLogicalTargets { color: (texture, view), depth })
    }

    /// Atomically publish a prepared pair after the display transaction commits.
    pub fn commit_logical_targets(&mut self, staged: PreparedLogicalTargets) {
        self.scene_target = Some(staged.color);
        self.depth_target = Some(staged.depth);
    }

    /// Prepare targets for the actual surface format before a resolution change.
    pub fn prepare_fullscreen_targets(
        &self,
        created: &CreatedDevice,
        width: u32,
        height: u32,
    ) -> Result<PreparedLogicalTargets, String> {
        let surface = created.surface.as_ref().ok_or("WGPU surface unavailable")?;
        let caps = surface.get_capabilities(&created.adapter);
        let format = match hdr_surface(&caps, self.hdr, self.srgb_framebuffer) {
            Some((format, _)) => format,
            None => surface_color_format(&caps.formats, self.srgb_framebuffer)
                .ok_or("WGPU surface has no compatible color format")?,
        };
        self.prepare_logical_targets(&created.device, format, width, height)
    }

    /// Set a fullscreen logical scene size, or None for drawable-sized rendering.
    pub fn set_logical_scene_size(&mut self, size: Option<(u32, u32)>) {
        self.logical_scene_size = size.filter(|&(w, h)| w > 0 && h > 0);
    }

    pub fn set_backing_scale(&mut self, scale: f64) {
        self.backing_scale = scale;
    }

    /// Real `UseSRGBTextures` framebuffer half (`srgb_framebuffer`).
    /// A change forces the next `lock_frame` to reconfigure the surface.
    /// Optional image-quality features (Sound/Video "Advanced", `[WgpuDrv.WgpuRenderDevice]`).
    /// Textures and pipelines built afterwards use them; the caches are dropped so everything is
    /// rebuilt on demand. Call between frames.
    pub fn set_quality(&mut self, quality: Quality) {
        if self.texture_cache.generate_mips != quality.mipmaps {
            self.texture_cache.generate_mips = quality.mipmaps;
            self.texture_cache.clear();
            // Atlas hits skip uploads: invalidate their slots along with the GPU pages.
            self.text_atlas.reset();
        }
        if self.hdr != quality.hdr {
            self.hdr = quality.hdr;
            self.configured_size = None;
        }
        self.set_world_post(quality.post);
        draw::set_quality_flags(quality.alpha_to_coverage, quality.smooth_lightmaps);
        self.line_pipelines = PipelineCache::new();
        self.tile_pipelines = PipelineCache::new();
        self.point_pipelines = PipelineCache::new();
        self.gouraud_pipelines = PipelineCache::new();
        self.complex_pipelines = PipelineCache::new();
    }

    pub fn set_srgb_framebuffer(&mut self, srgb: bool) {
        if srgb != self.srgb_framebuffer {
            self.srgb_framebuffer = srgb;
            self.configured_size = None;
        }
    }

    /// Real `MaxAnisotropy` ini value (`texture::anisotropy_clamp`).
    /// A changed value drops every cached sampler so the next frame
    /// rebuilds them with it.
    pub fn set_max_anisotropy(&mut self, max_anisotropy: f32) {
        let clamp = texture::anisotropy_clamp(max_anisotropy);
        if clamp != self.anisotropy_clamp {
            self.anisotropy_clamp = clamp;
            self.samplers.clear();
        }
    }

    /// Stage every sampler variant before publishing a live graphics setting.
    /// The UI values are 0 (off), 4, 8 and 16. Previously queued draws
    /// are flushed with the old samplers before the new set is committed.
    pub fn set_anisotropy_live(&mut self, created: &CreatedDevice, value: u16) -> Result<(), String> {
        if ![0, 4, 8, 16].contains(&value) {
            return Err("anisotropy must be off, 4x, 8x or 16x".into());
        }
        self.restore_anisotropy_live(created, value)
    }

    /// Restore an earlier clamp, including legacy values not offered by the UI.
    pub fn restore_anisotropy_live(&mut self, created: &CreatedDevice, value: u16) -> Result<(), String> {
        if value > 16 {
            return Err("anisotropy exceeds the WGPU limit".into());
        }
        if value > 1
            && !created
                .adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING)
        {
            return Err("anisotropic filtering is unsupported by this adapter".into());
        }
        if self.world_scale_state.is_active() {
            return Err("world render scope is active".into());
        }
        let clamp = value.max(1);
        if self.anisotropy_clamp == clamp {
            return Ok(());
        }
        let device = &created.device;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let mut staged = std::collections::HashMap::new();
        for bits in 0..8 {
            let key = texture::SamplerKey::from_bits(bits);
            staged.insert(key, device.create_sampler(&key.descriptor(clamp)));
        }
        let poll = device.poll(wgpu::PollType::wait_indefinitely());
        let memory_error = pollster::block_on(memory.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        poll.map_err(|e| format!("anisotropy device poll failed: {e}"))?;
        if let Some(e) = memory_error.or(internal_error).or(validation_error) {
            return Err(format!("anisotropy sampler preparation failed: {e}"));
        }
        if let Some(mut frame) = self.in_progress.take() {
            let batches = std::mem::take(&mut self.batches);
            dispatch_batches(created, self, &mut frame, batches, true);
            self.in_progress = Some(frame);
        }
        self.samplers = staged;
        self.anisotropy_clamp = clamp;
        Ok(())
    }

    pub fn anisotropy_live(&self) -> u16 {
        if self.anisotropy_clamp == 1 { 0 } else { self.anisotropy_clamp }
    }

    pub fn vsync_mode_live(&self) -> Option<u8> {
        match self.configured_present_mode {
            Some(wgpu::PresentMode::Immediate) => Some(0),
            Some(wgpu::PresentMode::Fifo) => Some(1),
            Some(wgpu::PresentMode::FifoRelaxed) => Some(2),
            _ => None,
        }
    }

    /// Switch a configured surface between FIFO and Immediate. Call only
    /// between frames. Unsupported modes are rejected rather than silently
    /// persisting a value that the surface did not apply.
    pub fn set_vsync_live(&mut self, created: &CreatedDevice, enabled: bool) -> Result<(), String> {
        self.set_vsync_mode_live(created, u8::from(enabled))
    }

    /// Uses the reflected renderer enum: Off=0, On=1, Adaptive=2. Adaptive
    /// permits exact rollback of an existing setting after persistence fails.
    pub fn set_vsync_mode_live(&mut self, created: &CreatedDevice, value: u8) -> Result<(), String> {
        let mode = match value {
            0 => wgpu::PresentMode::Immediate,
            1 => wgpu::PresentMode::Fifo,
            2 => wgpu::PresentMode::FifoRelaxed,
            _ => return Err("invalid VSync mode".into()),
        };
        if self.in_progress.is_some() {
            return Err("VSync change requires a frame boundary".into());
        }
        let surface = created.surface.as_ref().ok_or("WGPU surface unavailable")?;
        if !surface.get_capabilities(&created.adapter).present_modes.contains(&mode) {
            return Err("requested VSync mode is unsupported by the surface".into());
        }
        let (width, height) = self.configured_size.ok_or("surface is not configured")?;
        let previous = self.configured_present_mode.ok_or("surface present mode is unknown")?;
        if previous == mode {
            return Ok(());
        }
        if let Err(error) = configure_surface_checked(created, self, width, height, mode) {
            // A configure failure can leave the surface unconfigured. Restore
            // the previous mode and do not report a successful setting change.
            self.configured_size = None;
            if let Err(rollback) = configure_surface_checked(created, self, width, height, previous) {
                self.configured_size = None;
                self.configured_present_mode = None;
                return Err(format!("VSync change failed: {error}; rollback failed: {rollback}"));
            }
            return Err(format!("VSync change failed: {error}"));
        }
        Ok(())
    }

    /// Creates the sampler for `cache_id`'s `SamplerKey` if it does not
    /// exist yet. No-op for a non-resident `cache_id`.
    pub(crate) fn ensure_sampler(&mut self, device: &wgpu::Device, cache_id: u64) {
        let Some(key) = self.texture_cache.get(cache_id).map(|t| t.sampler_key) else {
            return;
        };
        let anisotropy_clamp = self.anisotropy_clamp;
        self.samplers.entry(key).or_insert_with(|| device.create_sampler(&key.descriptor(anisotropy_clamp)));
    }

    /// The sampler `ensure_sampler` created for `cached`.
    pub(crate) fn sampler_for(&self, cached: &texture::CachedTexture) -> &wgpu::Sampler {
        self.samplers
            .get(&cached.sampler_key)
            .expect("dispatch_batches ensures every bound texture's sampler first")
    }

    /// `depth_target`'s view, (re)created when the frame's color target
    /// size changed.
    pub(crate) fn ensure_depth_target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> &wgpu::TextureView {
        let stale = self
            .depth_target
            .as_ref()
            .is_none_or(|(texture, _)| texture.width() != width || texture.height() != height);
        if stale {
            self.depth_target = Some(draw::create_depth_target(device, width, height));
        }
        &self.depth_target.as_ref().expect("just ensured above").1
    }

    /// `scene_target`'s texture (a cheap handle clone), (re)created
    /// when the frame size or color format changed. Same format as the
    /// output so the post-process pass is a straight gamma blit.
    pub(crate) fn ensure_scene_target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        let stale = self.scene_target.as_ref().is_none_or(|(texture, _)| {
            texture.width() != width || texture.height() != height || texture.format() != format
        });
        if stale {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("hp2-wgpu scene color target"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.scene_target = Some((texture, view));
        }
        self.scene_target.as_ref().expect("just ensured above").0.clone()
    }

    /// Real `PostProcess_Prog` blit (XOpenGL.cpp:2802-2825): draws
    /// `frame.view` (the scene target) gamma-corrected into `output`.
    /// Gamma and `y_scale` come from the last `set_scene_node` scene,
    /// or 1.0 (no correction) before the first one.
    pub(crate) fn record_post_process(
        &mut self,
        created: &CreatedDevice,
        frame: &mut InProgressFrame,
        output: &wgpu::TextureView,
    ) {
        let uniforms = match self.last_scene.as_ref() {
            Some(scene) => compute_frame_uniforms(scene),
            None => FrameUniforms { gamma: 1.0, y_scale: 1.0, ..bytemuck::Zeroable::zeroed() },
        };
        if self.postprocess_uniforms.is_none() {
            self.postprocess_uniforms = Some(created.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hp2-wgpu post-process frame uniforms"),
                size: std::mem::size_of::<FrameUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let format = frame.color_format;
        if !matches!(&self.postprocess_pipeline, Some((f, _)) if *f == format) {
            self.postprocess_pipeline =
                Some((format, draw::PostProcessPipeline::new(&created.device, format)));
        }
        let buffer = self.postprocess_uniforms.as_ref().expect("just ensured above");
        created.queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniforms));
        let (_, pipeline) = self.postprocess_pipeline.as_ref().expect("just ensured above");
        pipeline.record_with_viewport(
            &created.device,
            &mut frame.encoder,
            buffer,
            &frame.view,
            output,
            self.present_viewport,
            self.gpu_timing
                .as_ref()
                .zip(frame.gpu_sample.as_ref())
                .map(|(timing, sample)| timing.end_writes(sample)),
        );
    }

    /// Real `UXOpenGLRenderDevice::ClearZ` (XOpenGL.cpp:3030-3042):
    /// everything queued so far is drawn against the current depth
    /// buffer first (`Shaders[ActiveProgram]->Flush(false)`), then the
    /// depth buffer is cleared to 1.0. Both are recorded into the
    /// frame's own encoder, so call order is preserved without a
    /// submit. No-op without a frame in progress.
    pub fn clear_z(&mut self, created: &CreatedDevice) {
        let Some(mut frame) = self.in_progress.take() else {
            return;
        };
        let batches = std::mem::take(&mut self.batches);
        dispatch_batches(created, self, &mut frame, batches, true);
        if let Some((_, depth_view)) = &self.depth_target {
            let _clear_z_pass = frame.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hp2-wgpu ClearZ pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(depth_clear_attachment(depth_view)),
                ..Default::default()
            });
        }
        self.in_progress = Some(frame);
    }

    pub fn counts(&self) -> FrameCounts {
        self.counts
    }

    pub(crate) fn discard_in_progress_frame(&mut self) {
        if let Some(frame) = self.in_progress.take()
            && matches!(&frame.presentable, FramePresentable::Surface(_))
        {
            self.configured_size = None;
        }
        self.encoded_texture_reads.clear();
    }
    /// Reads the last completed scene target as tightly packed top-to-bottom RGBA8.
    /// The target is renderer-owned and has COPY_SRC usage; absent output or an
    /// unsupported target format is reported as `None`.
    pub fn read_pixels_rgba8(&self, created: &CreatedDevice) -> Option<(u32, u32, Vec<u8>)> {
        if self.in_progress.is_some() {
            return None;
        }
        let (texture, _) = self.scene_target.as_ref()?;
        let (width, height) = (texture.width(), texture.height());
        capture::read_texture_rgba8(created, texture).map(|pixels| (width, height, pixels))
    }
}
