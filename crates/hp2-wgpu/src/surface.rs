//! Surface configuration, present-mode and vsync selection, HDR and colour-format
//! choice, and logical-image aspect fitting.

use super::*;

/// Configure a real surface for the current viewport size without acquiring a
/// frame. This is also used by the engine's explicit `SetRes` operation so the
/// resize is applied before the next `Lock`.
pub fn configure_surface(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    present_mode: wgpu::PresentMode,
) -> Result<(), SurfaceConfigureError> {
    let Some(surface) = created.surface.as_ref() else {
        return Err(SurfaceConfigureError::NoSurface);
    };
    let capabilities = surface.get_capabilities(&created.adapter);
    let present_mode = resolve_present_mode(present_mode, &capabilities.present_modes);
    if loop_state.configured_size == Some((width, height))
        && loop_state.configured_present_mode == Some(present_mode)
    {
        return Ok(());
    }
    let Some(mut config) = surface.get_default_config(&created.adapter, width, height) else {
        return Err(SurfaceConfigureError::NoDefaultConfig);
    };
    config.present_mode = present_mode;
    loop_state.ensure_capture_initialized();
    if let Some((format, color_space)) =
        hdr_surface(&capabilities, loop_state.hdr, loop_state.srgb_framebuffer)
    {
        config.format = format;
        config.color_space = color_space;
    } else if let Some(format) = surface_color_format(&capabilities.formats, loop_state.srgb_framebuffer) {
        config.format = format;
    }
    // Capture reads the presented surface texture back, which needs COPY_SRC
    // on swapchain textures, requested only when capture is active and the
    // surface supports it.
    if loop_state.capture.as_ref().is_some_and(capture::FrameCapture::is_enabled)
        && capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC)
    {
        config.usage |= wgpu::TextureUsages::COPY_SRC;
    }
    surface.configure(&created.device, &config);
    loop_state.configured_size = Some((width, height));
    loop_state.configured_present_mode = Some(present_mode);
    Ok(())
}
pub(crate) fn configure_surface_checked(
    created: &CreatedDevice,
    renderer: &mut RenderLoop,
    width: u32,
    height: u32,
    mode: wgpu::PresentMode,
) -> Result<(), String> {
    let device = &created.device;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let result = configure_surface(created, renderer, width, height, mode);
    let poll = device.poll(wgpu::PollType::wait_indefinitely());
    let memory_error = pollster::block_on(memory.pop());
    let internal_error = pollster::block_on(internal.pop());
    let validation_error = pollster::block_on(validation.pop());
    poll.map_err(|e| format!("surface device poll failed: {e}"))?;
    result.map_err(|e| format!("surface configuration failed: {e:?}"))?;
    if let Some(e) = memory_error.or(internal_error).or(validation_error) {
        return Err(format!("surface configuration failed: {e}"));
    }
    Ok(())
}

/// Configure a startup surface without silently falling back to another mode.
pub fn configure_surface_for_vsync_strict(
    created: &CreatedDevice,
    renderer: &mut RenderLoop,
    width: u32,
    height: u32,
    value: u8,
) -> Result<(), String> {
    let mode = match value {
        0 => wgpu::PresentMode::Immediate,
        1 => wgpu::PresentMode::Fifo,
        2 => wgpu::PresentMode::FifoRelaxed,
        _ => return Err("invalid VSync mode".into()),
    };
    if renderer.in_progress.is_some() {
        return Err("surface configuration requires a frame boundary".into());
    }
    let surface = created.surface.as_ref().ok_or("WGPU surface unavailable")?;
    if !surface.get_capabilities(&created.adapter).present_modes.contains(&mode) {
        return Err("requested VSync mode is unsupported by the surface".into());
    }
    configure_surface_checked(created, renderer, width, height, mode)
}

/// Configures the surface using the renderer's reflected UseVSync value.
pub fn configure_surface_for_vsync(
    created: &CreatedDevice,
    loop_state: &mut RenderLoop,
    width: u32,
    height: u32,
    vsync: u8,
) -> Result<(), SurfaceConfigureError> {
    let present_mode = match vsync {
        0 => wgpu::PresentMode::Immediate,
        2 => wgpu::PresentMode::FifoRelaxed,
        _ => wgpu::PresentMode::Fifo,
    };
    configure_surface(created, loop_state, width, height, present_mode)
}

/// Center a logical image in a drawable without changing its aspect ratio.
/// All dimensions must be positive.
pub fn aspect_fit(width: u32, height: u32, logical_width: u32, logical_height: u32) -> (f32, f32, f32, f32) {
    assert!(width > 0 && height > 0 && logical_width > 0 && logical_height > 0);
    let scale = (width as f64 / logical_width as f64).min(height as f64 / logical_height as f64);
    let w = (logical_width as f64 * scale) as f32;
    let h = (logical_height as f64 * scale) as f32;
    ((width as f32 - w) * 0.5, (height as f32 - h) * 0.5, w, h)
}

/// Real `UseVSync` ini key support (`lock_frame`'s own real caller).
/// `wgpu::PresentMode::Fifo` is the only mode wgpu itself guarantees
/// is supported on every surface/adapter (its own doc: "Supported
/// on: All platforms") -- `Immediate`/`FifoRelaxed`/`Mailbox` are
/// not, so blindly requesting a caller's chosen mode would be a real
/// `wgpu::Surface::configure` validation error on a surface whose own
/// real capabilities do not list it. Falls back to `Fifo` (VSync On)
/// when `requested` is not in `supported` -- an unsupported present
/// mode is a real, reachable hardware/driver condition, not a caller
/// bug, so this never panics. A separate, pure function (not inlined
/// into `lock_frame` itself) specifically so this real decision is
/// unit-testable without a live `wgpu::Surface` -- `lock_frame`
/// itself needs a real OS window, unavailable to a Rust `#[test]` on
/// macOS (this session's own established constraint), but this
/// function's own `supported` parameter can be any real or
/// deliberately-constructed slice.
pub fn resolve_present_mode(
    requested: wgpu::PresentMode,
    supported: &[wgpu::PresentMode],
) -> wgpu::PresentMode {
    if supported.contains(&requested) { requested } else { wgpu::PresentMode::Fifo }
}

/// Swapchain color format: the surface's preferred format (`formats[0]`,
/// what `get_default_config` picks) in its sRGB-encoding variant only
/// when `srgb` is set. XOpenGL writes a linear framebuffer unless
/// `UseSRGBTextures` enables `GL_FRAMEBUFFER_SRGB` (XOpenGL.cpp:
/// 1175-1176); an sRGB swapchain would encode the already gamma-space
/// shader output a second time and wash the image out. Falls back to
/// `formats[0]` when the wanted variant is not supported. `None` only
/// for an empty `formats`.
/// Optional image-quality features (Sound/Video "Advanced", `[WgpuDrv.WgpuRenderDevice]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub mipmaps: bool,
    pub alpha_to_coverage: bool,
    pub smooth_lightmaps: bool,
    pub post: draw::WorldPost,
    pub hdr: bool,
}

/// The extended-range surface used for HDR output: half-float with an extended
/// sRGB color space, linear when the game writes linear (sRGB framebuffer)
/// values. `None` when not requested or unsupported; the SDR choice applies.
/// Values up to 1.0 look exactly as in SDR; brighter highlights use the headroom.
pub fn hdr_surface(
    caps: &wgpu::SurfaceCapabilities,
    requested: bool,
    srgb: bool,
) -> Option<(wgpu::TextureFormat, wgpu::SurfaceColorSpace)> {
    if !requested {
        return None;
    }
    let format = wgpu::TextureFormat::Rgba16Float;
    let (space, flag) = if srgb {
        (wgpu::SurfaceColorSpace::ExtendedSrgbLinear, wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)
    } else {
        (wgpu::SurfaceColorSpace::ExtendedSrgb, wgpu::SurfaceColorSpaces::EXTENDED_SRGB)
    };
    caps.color_spaces(format).contains(flag).then_some((format, space))
}

pub fn surface_color_format(formats: &[wgpu::TextureFormat], srgb: bool) -> Option<wgpu::TextureFormat> {
    let preferred = *formats.first()?;
    let wanted = if srgb { preferred.add_srgb_suffix() } else { preferred.remove_srgb_suffix() };
    Some(if formats.contains(&wanted) { wanted } else { preferred })
}
